using System.Diagnostics;
using System.Text;

namespace Victory.Launcher;

public sealed class BaseManifest
{
    public int Schema { get; set; } = 1;
    public string Identity { get; set; } = "";
    public string RuntimeSha256 { get; set; } = "";
    public string ExecutableSha256 { get; set; } = "";
    public string SourceCommit { get; set; } = "";
    public string Compiler { get; set; } = "";
    public string CompilerSha256 { get; set; } = "";
    public Dictionary<string, string> Files { get; set; } = [];
}

public sealed class PatchManifest
{
    public int Schema { get; set; } = 1;
    public string Version { get; set; } = "1";
    public string Name { get; set; } = "";
    public string Id { get; set; } = "";
    public string Description { get; set; } = "";
    public string Kind { get; set; } = "source";
    public string BaseIdentity { get; set; } = "";
    public string RuntimeSha256 { get; set; } = "";
    public string Image { get; set; } = "";
    public string ImageSha256 { get; set; } = "";
    public string SourceDiff { get; set; } = "";
    public string SourceSha256 { get; set; } = "";
    public string SourceCommit { get; set; } = "";
    public string SourceBranch { get; set; } = "";
    public List<string> Files { get; set; } = [];
    public List<string> Slots { get; set; } = [];
    public List<string> Requires { get; set; } = [];
    public List<string> Conflicts { get; set; } = [];
    public Dictionary<string, string> Variables { get; set; } = [];
    public string CacheEffect { get; set; } = "preserve";
    public string Activation { get; set; } = "live-compatible";
}

public sealed class PatchService(ConfigurationStore store, SessionStore sessions)
{
    private static readonly string[] HotFiles = [
        "crates/victory-gpu/src/queue/hot_submit.rs",
        "crates/victory-gpu/src/descriptor/hot_view.rs",
        "crates/victory-gpu/src/shadow/hot_update.rs",
        "crates/victory-gpu/src/texture/hot_upload.rs"
    ];
    private static readonly string[][] SlotNames = [["go", "forces"], ["buffer_view_ok"], ["update"], ["record_upload"]];
    public static string ManifestPath(string path) => Path.GetFullPath(Directory.Exists(path) ? Path.Combine(path, "manifest.json") : path);
    private static string Member(string manifest, string relative)
    {
        if (string.IsNullOrWhiteSpace(relative) || Path.IsPathRooted(relative)) throw new InvalidDataException("Package members must be relative paths.");
        string root = Path.GetDirectoryName(manifest)! + Path.DirectorySeparatorChar;
        string path = Path.GetFullPath(relative, root);
        if (!path.StartsWith(root, StringComparison.OrdinalIgnoreCase)) throw new InvalidDataException("Package member escapes its folder.");
        return path;
    }
    private static PatchManifest Load(string path)
    {
        string manifest = ManifestPath(path);
        var patch = LauncherJson.Read<PatchManifest>(manifest);
        if (patch.Schema != 1 || string.IsNullOrWhiteSpace(patch.Id) || patch.BaseIdentity.Length != 16 || patch.RuntimeSha256.Length != 64)
            throw new InvalidDataException("Invalid patch identity or schema.");
        if (patch.Activation != "live-compatible" || patch.CacheEffect != "preserve") throw new InvalidDataException("This patch requires a new runtime/cache contract and a restart; it cannot be loaded by stage 3.");
        if (patch.Kind == "source")
        {
            if (LauncherJson.Hash(Member(manifest, patch.SourceDiff)) != patch.SourceSha256) throw new InvalidDataException("Patch source hash differs from its manifest.");
            if (patch.Files.Count == 0 || patch.Files.Any(f => !HotFiles.Contains(f, StringComparer.Ordinal))) throw new InvalidDataException("Patch changes files outside the covered hot modules; rebuild the runtime.");
        }
        else if (patch.Kind is "aggregate" or "image")
        {
            if (LauncherJson.Hash(Member(manifest, patch.Image)) != patch.ImageSha256) throw new InvalidDataException("Patch image hash differs from its manifest.");
        }
        else throw new InvalidDataException("Unknown patch kind.");
        foreach (var pair in patch.Variables) ConfigurationStore.ValidateVariable(pair.Key, pair.Value);
        return patch;
    }
    private static string Segment(string value)
    {
        var invalid = Path.GetInvalidFileNameChars();
        string name = new(value.Select(c => invalid.Contains(c) || char.IsControl(c) ? '_' : c).Take(80).ToArray());
        name = name.Trim().Trim('.');
        if (name.Length == 0) name = "patch";
        string stem = name.Split('.')[0].ToUpperInvariant();
        if (new[] { "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9" }.Contains(stem)) name = "_" + name;
        return name;
    }
    private static string PackageManifestPath(PatchManifest patch) => Path.Combine(AppContext.BaseDirectory, "bin",
        Segment(string.IsNullOrWhiteSpace(patch.Name) ? patch.Id : patch.Name), Segment(patch.Id), "manifest.json");
    private static string ImportPackage(string source)
    {
        PatchManifest patch = Load(source);
        string target = PackageManifestPath(patch);
        LauncherCommands.EnsurePlainPath(target);
        if (source.Equals(target, StringComparison.OrdinalIgnoreCase)) return target;
        if (File.Exists(target))
        {
            if (LauncherJson.Fingerprint(Load(target)) != LauncherJson.Fingerprint(patch)) throw new IOException("A different patch already uses that name and ID.");
            return target;
        }
        string directory = Path.GetDirectoryName(target)!;
        if (Directory.Exists(directory)) throw new IOException("Patch folder already exists without a valid manifest.");
        string parent = Path.GetDirectoryName(directory)!;
        Directory.CreateDirectory(parent);
        string staging = Path.Combine(parent, ".import-" + Guid.NewGuid().ToString("N"));
        try
        {
            Directory.CreateDirectory(staging);
            string member = patch.Kind == "source" ? patch.SourceDiff : patch.Image;
            string destination = Member(Path.Combine(staging, "manifest.json"), member);
            Directory.CreateDirectory(Path.GetDirectoryName(destination)!);
            File.Copy(Member(source, member), destination, false);
            File.Copy(source, Path.Combine(staging, "manifest.json"), false);
            if (LauncherJson.Fingerprint(Load(Path.Combine(staging, "manifest.json"))) != LauncherJson.Fingerprint(patch)) throw new InvalidDataException("Patch changed during import.");
            Directory.Move(staging, directory);
            return target;
        }
        finally { if (Directory.Exists(staging)) Directory.Delete(staging, true); }
    }

    private (string Directory, BaseManifest Manifest) Base(LauncherConfiguration config)
    {
        if (string.IsNullOrWhiteSpace(config.BaseBuild)) throw new InvalidOperationException("Configure baseBuild or use base capture before building patch sets.");
        string directory = store.Resolve(config.BaseBuild);
        var manifest = LauncherJson.Read<BaseManifest>(Path.Combine(directory, "base.json"));
        if (manifest.Schema != 1 || manifest.Identity.Length != 16) throw new InvalidDataException("Invalid base manifest.");
        foreach (var file in manifest.Files)
            if (LauncherJson.Hash(Member(Path.Combine(directory, "base.json"), file.Key)) != file.Value) throw new InvalidDataException("Frozen base changed: " + file.Key);
        return (directory, manifest);
    }
    private static Dictionary<string, string> Requirements(List<(string Path, PatchManifest Manifest)> patches)
    {
        var requirements = new Dictionary<string, string>(StringComparer.Ordinal);
        foreach (var patch in patches)
            foreach (var pair in patch.Manifest.Variables)
            {
                if (requirements.TryGetValue(pair.Key, out string? prior) && prior != pair.Value)
                    throw new InvalidDataException("Selected patches require different values for " + pair.Key);
                requirements[pair.Key] = pair.Value;
            }
        return requirements;
    }
    private static List<(string Path, PatchManifest Manifest)> ValidateSet(List<string> paths, BaseManifest? baseManifest, IDictionary<string, string>? variables)
    {
        var patches = paths.Select(p => (Path: ManifestPath(p), Manifest: Load(p))).ToList();
        if (patches.Select(p => p.Manifest.Id).Distinct(StringComparer.Ordinal).Count() != patches.Count) throw new InvalidDataException("Duplicate patch IDs in the selected set.");
        string? identity = baseManifest?.Identity ?? patches.FirstOrDefault().Manifest?.BaseIdentity;
        string? runtime = baseManifest?.RuntimeSha256 ?? patches.FirstOrDefault().Manifest?.RuntimeSha256;
        var ids = patches.Select(p => p.Manifest.Id).ToHashSet(StringComparer.Ordinal);
        foreach (var patch in patches)
        {
            if (patch.Manifest.BaseIdentity != identity || patch.Manifest.RuntimeSha256 != runtime) throw new InvalidDataException("Selected patches target different runtime bases.");
            if (patch.Manifest.Requires.Any(r => !ids.Contains(r))) throw new InvalidDataException("Missing patch dependency: " + patch.Manifest.Id);
            if (patch.Manifest.Conflicts.Any(ids.Contains)) throw new InvalidDataException("Conflicting patch: " + patch.Manifest.Id);
        }
        foreach (var pair in Requirements(patches))
            if (variables is not null && (!variables.TryGetValue(pair.Key, out string? value) || value != pair.Value))
                throw new InvalidDataException($"Selected patches require {pair.Key}={pair.Value} in the resolved launch settings.");
        if (patches.Count > 1 && patches.Any(p => p.Manifest.Kind != "source")) throw new InvalidDataException("Independent compiled images cannot stack yet. Select one aggregate package or combine source patches.");
        return patches;
    }
    private string AggregateDirectory(List<(string Path, PatchManifest Manifest)> patches) => Path.Combine(AppContext.BaseDirectory, "bin", "patch-set", LauncherJson.Fingerprint(patches.Select(p => p.Manifest).ToArray()));

    public sealed record Selection(string Image, string Sha256, Dictionary<string, string> Requirements);
    public Selection ResolveLaunch(LauncherConfiguration config, List<string> paths, IDictionary<string, string> variables, string runtimePath)
        => ResolveSelection(config, paths, variables, runtimePath);
    public string ResolveAggregate(LauncherConfiguration config, List<string> paths, IDictionary<string, string> variables, string? runtimePath = null)
        => ResolveSelection(config, paths, variables, runtimePath).Image;
    private Selection ResolveSelection(LauncherConfiguration config, List<string> paths, IDictionary<string, string>? variables, string? runtimePath = null)
    {
        var patches = ValidateSet(paths, null, variables);
        string manifestPath;
        if (patches.Count == 1 && patches[0].Manifest.Kind != "source") manifestPath = patches[0].Path;
        else manifestPath = Path.Combine(AggregateDirectory(patches), "manifest.json");
        var aggregate = patches.Count == 1 && patches[0].Manifest.Kind != "source" ? patches[0].Manifest : Load(manifestPath);
        string runtime = runtimePath ?? store.Resolve(config.Runtime);
        string runtimeDll = Path.Combine(Path.GetDirectoryName(runtime)!, "victory_runtime.dll");
        if (!File.Exists(runtimeDll) || LauncherJson.Hash(runtimeDll) != aggregate.RuntimeSha256) throw new InvalidDataException("Patch targets another runtime DLL. Select its exact patch-capable base and restart.");
        return new(Member(manifestPath, aggregate.Image), aggregate.ImageSha256, Requirements(patches));
    }
    public async Task<int> ExecuteAsync(string command, string sub, CommandOptions options, LauncherConfiguration config, LauncherProfile profile, Action<string> output, CancellationToken token)
    {
        if (command == "base" && sub == "capture")
        {
            string destination = Path.GetFullPath(options.Value("--output") ?? throw new ArgumentException("Use --output DIR for the immutable base."));
            await Tool(config, ["-Action", "capture", "-To", destination], output, token);
            config.BaseBuild = destination; config.Runtime = Path.Combine(destination, "victory.exe"); store.Save(config); output("Pinned base and runtime: " + destination); return 0;
        }
        if (command != "patch") throw new ArgumentException("Unknown base command.");
        if (sub == "list") { output(LauncherJson.Text(profile.Patches.Select(p => new { path = store.Resolve(p), manifest = Load(store.Resolve(p)) }))); return 0; }
        if (sub is "enable" or "disable")
        {
            string path = ManifestPath(Path.GetFullPath(options.Words.ElementAtOrDefault(2) ?? throw new ArgumentException("Name a patch manifest or folder.")));
            string original = path;
            if (sub == "enable")
            {
                path = ImportPackage(path);
                if (!profile.Patches.Any(p => ManifestPath(store.Resolve(p)).Equals(path, StringComparison.OrdinalIgnoreCase))) profile.Patches.Add(path);
            }
            else
            {
                string managed = File.Exists(path) ? PackageManifestPath(Load(path)) : path;
                profile.Patches.RemoveAll(p => ManifestPath(store.Resolve(p)).Equals(original, StringComparison.OrdinalIgnoreCase) || ManifestPath(store.Resolve(p)).Equals(managed, StringComparison.OrdinalIgnoreCase));
            }
            store.Save(config); output("Saved selected patches. They are not active until launch or acknowledged patch apply."); return 0;
        }
        if (sub == "create")
        {
            var (_, baseManifest) = Base(config);
            string worktree = Path.GetFullPath(options.Value("--worktree") ?? throw new ArgumentException("Use --worktree DIR."));
            string revision = await Capture("git", ["-C", worktree, "rev-parse", "HEAD"], token);
            string branch = await Capture("git", ["-C", worktree, "branch", "--show-current"], token);
            string names = await Capture("git", ["-C", worktree, "diff", "--name-only", baseManifest.SourceCommit], token);
            string[] files = names.Split('\n', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries);
            if (files.Length == 0 || files.Any(f => !HotFiles.Contains(f, StringComparer.Ordinal))) throw new InvalidDataException("Source changes must be entirely within existing hot modules. Unsupported files: " + string.Join(", ", files.Where(f => !HotFiles.Contains(f, StringComparer.Ordinal))));
            string diff = await Capture("git", ["-C", worktree, "diff", "--binary", "--no-ext-diff", baseManifest.SourceCommit, "--", .. files], token, false);
            string name = options.Value("--name") ?? (branch.Trim().Length == 0 ? "patch" : branch.Trim());
            string id = LauncherJson.Fingerprint(new { name, source = LauncherJson.Fingerprint(diff), baseManifest.Identity });
            string destination = options.Value("--output") is { } requested ? Path.GetFullPath(requested) : Path.GetDirectoryName(PackageManifestPath(new PatchManifest { Name = name, Id = id }))!;
            if (Directory.Exists(destination)) throw new IOException("Patch output already exists.");
            Directory.CreateDirectory(destination); string source = Path.Combine(destination, "source.diff"); File.WriteAllText(source, diff, new UTF8Encoding(false));
            var patch = new PatchManifest { Id = id, Name = name, Description = "Source patch from " + branch.Trim(), BaseIdentity = baseManifest.Identity, RuntimeSha256 = baseManifest.RuntimeSha256, SourceDiff = "source.diff", SourceSha256 = LauncherJson.Hash(source), SourceCommit = revision.Trim(), SourceBranch = branch.Trim(), Files = [.. files], Slots = files.SelectMany(f => SlotNames[Array.IndexOf(HotFiles, f)]).Distinct().ToList() };
            LauncherJson.Write(Path.Combine(destination, "manifest.json"), patch); output(Path.Combine(destination, "manifest.json")); return 0;
        }
        var paths = options.Values("--patch").Count > 0 ? options.Values("--patch").Select(Path.GetFullPath).ToList() : profile.Patches.Select(store.Resolve).ToList();
        if (sub == "build")
        {
            var (baseDirectory, baseManifest) = Base(config);
            var patches = ValidateSet(paths, baseManifest, profile.Variables);
            if (patches.Count == 0) { output("Empty set uses the retained base image."); return 0; }
            if (patches.Any(p => p.Manifest.Kind != "source")) { output(ResolveAggregate(config, paths, profile.Variables)); return 0; }
            string destination = AggregateDirectory(patches);
            if (File.Exists(Path.Combine(destination, "manifest.json"))) { Load(destination); output("Cached: " + destination); return 0; }
            string staging = Path.Combine(Path.GetDirectoryName(destination)!, ".build-" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(staging);
            string scratch = Path.Combine(staging, "source");
            CopyDirectory(Path.Combine(baseDirectory, "source"), scratch);
            foreach (var patch in patches)
            {
                string diff = Member(patch.Path, patch.Manifest.SourceDiff);
                string names = await Capture("git", ["-C", scratch, "apply", "--numstat", diff], token);
                var actual = names.Split('\n', StringSplitOptions.RemoveEmptyEntries).Select(n => n.Split('\t').Last()).Order().ToArray();
                if (!actual.SequenceEqual(patch.Manifest.Files.Order())) throw new InvalidDataException("Patch manifest does not describe every changed file.");
                var before = patch.Manifest.Files.ToDictionary(f => f, f => LauncherJson.Hash(Path.Combine(scratch, f)));
                await Capture("git", ["-C", scratch, "apply", "--check", diff], token);
                await Capture("git", ["-C", scratch, "apply", diff], token);
                foreach (string file in patch.Manifest.Files)
                    if (LauncherJson.Hash(Path.Combine(scratch, file)) == before[file]) throw new InvalidDataException("Git did not change the declared candidate file: " + file);
            }
            string image = Path.Combine(staging, "image.dll");
            await Tool(config, ["-Action", "compose", "-BaseBuild", baseDirectory, "-SourceRoot", scratch, "-Watch", image], output, token);
            var aggregate = new PatchManifest { Id = Path.GetFileName(destination), Kind = "aggregate", Description = string.Join(" + ", patches.Select(p => p.Manifest.Id)), BaseIdentity = baseManifest.Identity, RuntimeSha256 = baseManifest.RuntimeSha256, Image = "image.dll", ImageSha256 = LauncherJson.Hash(image), Files = patches.SelectMany(p => p.Manifest.Files).Distinct().ToList(), Slots = patches.SelectMany(p => p.Manifest.Slots).Distinct().ToList(), Variables = patches.SelectMany(p => p.Manifest.Variables).Distinct().ToDictionary(p => p.Key, p => p.Value) };
            LauncherJson.Write(Path.Combine(staging, "manifest.json"), aggregate);
            Directory.Move(staging, destination); output("Built: " + Path.Combine(destination, "manifest.json")); return 0;
        }
        if (sub is "apply" or "restore")
        {
            var session = sessions.RequireCurrent();
            string previousPointer = Path.Combine(session.Control, "previous-patch.txt");
            string image, expectedHash;
            Dictionary<string, string> requirements = [];
            if (sub == "restore")
            {
                if (!File.Exists(previousPointer)) throw new InvalidOperationException("No acknowledged previous patch set is recorded.");
                var proof = SessionStore.ReadFields(previousPointer);
                if (!SessionStore.Match(proof, "schema", "1") || !SessionStore.Match(proof, "status", "applied")
                    || !SessionStore.Match(proof, "pid", session.Pid.ToString()) || !SessionStore.Match(proof, "token", session.Token)
                    || !proof.TryGetValue("image", out var images) || images.Length != 1 || !Path.IsPathFullyQualified(images[0])
                    || !proof.TryGetValue("sha256", out var hashes) || hashes.Length != 1 || hashes[0].Length != 64)
                    throw new InvalidDataException("Previous patch proof does not identify this session's acknowledged image.");
                image = images[0]; expectedHash = hashes[0];
                foreach (var pair in proof.Where(p => p.Key.StartsWith("require:", StringComparison.Ordinal)))
                {
                    if (pair.Value.Length != 1) throw new InvalidDataException("Previous patch proof has ambiguous requirements.");
                    string name = pair.Key[8..]; ConfigurationStore.ValidateVariable(name, pair.Value[0]);
                    requirements.Add(name, pair.Value[0]);
                }
                if (!LauncherJson.Hash(image).Equals(expectedHash, StringComparison.OrdinalIgnoreCase))
                    throw new InvalidDataException("Previous acknowledged image changed; nothing restored.");
            }
            else if (options.Value("--manifest") is { } manifest)
            {
                var selected = ResolveSelection(config, [Path.GetFullPath(manifest)], null, session.Specification.Runtime);
                image = selected.Image; expectedHash = selected.Sha256; requirements = selected.Requirements;
            }
            else if (paths.Count == 0)
            {
                var (baseDirectory, baseManifest) = Base(config); image = Path.Combine(baseDirectory, "victory_hot.dll");
                expectedHash = baseManifest.Files.TryGetValue("victory_hot.dll", out string? baseHash) ? baseHash : throw new InvalidDataException("Frozen base has no hot image hash.");
            }
            else
            {
                var selected = ResolveSelection(config, paths, null, session.Specification.Runtime);
                image = selected.Image; expectedHash = selected.Sha256; requirements = selected.Requirements;
            }
            string runtimeDll = Path.Combine(Path.GetDirectoryName(session.Specification.Runtime)!, "victory_runtime.dll");
            if (LauncherJson.Hash(runtimeDll) != LauncherJson.Hash(Path.Combine(Path.GetDirectoryName(store.Resolve(config.Runtime))!, "victory_runtime.dll"))) throw new InvalidOperationException("Selected runtime differs from the running session.");
            var capabilities = SessionStore.ReadFields(Path.Combine(session.Control, "hot-capabilities.txt"));
            if (!SessionStore.Match(capabilities, "token", session.Token) || !SessionStore.Match(capabilities, "pid", session.Pid.ToString())) throw new InvalidOperationException("Running build does not advertise acknowledged hot patching; restart with a current hot base.");
            string id = Guid.NewGuid().ToString("N");
            string request = $"schema=1\nid={id}\ntoken={session.Token}\nimage={image}\nsha256={expectedHash}\n"
                + string.Concat(requirements.OrderBy(p => p.Key, StringComparer.Ordinal).Select(p => $"require:{p.Key}={p.Value}\n"));
            output(await sessions.RequestAsync(session, "patch-request.txt", "patch-receipt.txt", id, request, options.Timeout, token));
            return 0;
        }
        throw new ArgumentException("Unknown patch command.\n" + LauncherCommands.Help);
    }
    private async Task Tool(LauncherConfiguration config, string[] arguments, Action<string> output, CancellationToken token)
    {
        if (string.IsNullOrWhiteSpace(config.Repository)) throw new InvalidOperationException("Configure repository for developer source builds.");
        string script = Path.Combine(store.Resolve(config.Repository), "tools", "hot.ps1");
        if (!File.Exists(script)) throw new FileNotFoundException("Canonical hot build tool not found.", script);
        await Capture("powershell.exe", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", script, .. arguments], token, true, output);
    }
    private static void CopyDirectory(string from, string to)
    {
        Directory.CreateDirectory(to);
        foreach (string file in Directory.EnumerateFiles(from, "*", SearchOption.AllDirectories))
        {
            string target = Path.Combine(to, Path.GetRelativePath(from, file)); Directory.CreateDirectory(Path.GetDirectoryName(target)!); File.Copy(file, target);
        }
    }
    private static async Task<string> Capture(string executable, string[] arguments, CancellationToken token, bool trim = true, Action<string>? output = null)
    {
        var start = new ProcessStartInfo(executable) { UseShellExecute = false, CreateNoWindow = true, RedirectStandardOutput = true, RedirectStandardError = true };
        if (Path.GetFileName(executable).Equals("powershell.exe", StringComparison.OrdinalIgnoreCase)) start.Environment.Remove("PSModulePath");
        if (executable == "git")
        {
            start.ArgumentList.Add("-c"); start.ArgumentList.Add("core.longpaths=true");
            if (arguments.Length > 1 && arguments[0] == "-C")
                start.Environment["GIT_CEILING_DIRECTORIES"] = Path.GetDirectoryName(Path.GetFullPath(arguments[1]))!;
            foreach (string key in new[] { "GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE" }) start.Environment.Remove(key);
        }
        foreach (string word in arguments) start.ArgumentList.Add(word);
        using var process = Process.Start(start) ?? throw new IOException("Could not start " + executable);
        Task<string> stdout = process.StandardOutput.ReadToEndAsync(token), stderr = process.StandardError.ReadToEndAsync(token);
        try { await process.WaitForExitAsync(token); }
        finally { if (!process.HasExited) { process.Kill(true); await process.WaitForExitAsync(CancellationToken.None); } }
        string text = await stdout, error = await stderr;
        if (output is not null) { if (text.Length > 0) output(text); if (error.Length > 0) output(error); }
        if (process.ExitCode != 0) throw new InvalidOperationException($"{executable} exited {process.ExitCode}: {error}\n{text}");
        return trim ? text.Trim() : text;
    }
}
