using System.IO;
using System.Reflection;
using System.Text.Json;
using Victory.Launcher;

internal static class FinalSafetyTests
{
    private static readonly MethodInfo Prepare = typeof(LauncherCommands).GetMethod("PreparePlugins", BindingFlags.Instance | BindingFlags.NonPublic)!;
    private static readonly List<string> Checks = [];

    public static async Task RunAsync(string root)
    {
        string install = Path.TrimEndingDirectorySeparator(Path.GetFullPath(AppContext.BaseDirectory));
        if (!install.StartsWith(Path.GetFullPath(Path.GetTempPath()), StringComparison.OrdinalIgnoreCase) ||
            !Path.GetFileName(install).StartsWith("vicio-workflow-install-", StringComparison.Ordinal) ||
            !File.Exists(Path.Combine(install, "workflow-fixture-owner.txt")))
            throw new InvalidOperationException("Final safety tests require an isolated marked workflow fixture installation.");
        Checks.Clear();
        string temporary = Directory.CreateTempSubdirectory("vicio-final-safety-").FullName;
        try
        {
            await EmptyOverridesAsync(new Fixture(Path.Combine(temporary, "empty paths")));
            LinkedPlugins(new Fixture(Path.Combine(temporary, "linked plugins")), install);
            await PartialPluginFailureAsync(new Fixture(Path.Combine(temporary, "partial plugins")), install);
            await LinkedPatchImportsAsync(new Fixture(Path.Combine(temporary, "linked patches")), install);
        }
        finally
        {
            if (!Path.GetDirectoryName(Path.GetFullPath(temporary))!.Equals(Path.TrimEndingDirectorySeparator(Path.GetTempPath()), StringComparison.OrdinalIgnoreCase) ||
                !Path.GetFileName(temporary).StartsWith("vicio-final-safety-", StringComparison.Ordinal)) throw new IOException("Unexpected fixture cleanup path.");
            Directory.Delete(temporary, true);
            Directory.CreateDirectory(root);
            LauncherJson.Write(Path.Combine(root, "final-safety-result.json"), new { checks = Checks, temporary, cleanup = !Directory.Exists(temporary), gameStarted = false });
        }
        Console.WriteLine($"PASS {Checks.Count} final data safety checks");
    }

    private static async Task EmptyOverridesAsync(Fixture f)
    {
        string data = Path.Combine(f.Root, "native data"), saves = Path.Combine(data, "7952987A", "saves");
        Directory.CreateDirectory(saves);
        string payload = Path.Combine(saves, "save.bin");
        File.WriteAllText(payload, "preserve native save");
        string toml = Path.Combine(f.Game, "victory.toml");
        File.WriteAllText(toml, $"[paths]\ndata_dir = '{data}'\ncache_dir = '{saves}'\n");
        var config = f.Read();
        config.Profiles["Default"].Variables["VICTORY_DATA_DIR"] = "";
        config.Profiles["Default"].Variables["VICTORY_CACHE_DIR"] = "";
        f.Save(config);
        var locations = f.Commands.ReadStorageLocations();
        Check(locations.SavesDirectory == saves && locations.CacheDirectory == saves, "Empty environment overrides retain native TOML data/cache paths");
        await RejectAsync<InvalidOperationException>(() => f.Commands.ClearCacheAsync(CancellationToken.None), "Empty override cache clear rejects the actual native saves overlap");
        Check(File.ReadAllText(payload) == "preserve native save", "Rejected overlap preserves native save bytes");
        config.Profiles["Default"].Variables["VICTORY_DATA_DIR"] = Path.Combine(f.Root, "override data");
        config.Profiles["Default"].Variables["VICTORY_CACHE_DIR"] = Path.Combine(f.Root, "override cache");
        f.Save(config);
        locations = f.Commands.ReadStorageLocations();
        Check(locations.CacheDirectory == config.Profiles["Default"].Variables["VICTORY_CACHE_DIR"] &&
            locations.SavesDirectory.StartsWith(config.Profiles["Default"].Variables["VICTORY_DATA_DIR"], StringComparison.Ordinal), "Nonempty environment overrides still take precedence over TOML");
        config.Profiles["Default"].Variables["VICTORY_DATA_DIR"] = "";
        f.Save(config);
        File.WriteAllText(toml, "paths.data_dir = 'unresolved syntax'\n");
        Reject<InvalidDataException>(() => f.Commands.ReadStorageLocations(), "Empty override cannot bypass unsupported TOML path safety rejection");
    }

    private static void LinkedPlugins(Fixture f, string install)
    {
        string local = Path.Combine(install, "plugins"), outside = Path.Combine(f.Root, "outside");
        if (Directory.Exists(local)) throw new IOException("Linked plugin fixture needs a fresh isolated installation without plugins.");
        Directory.CreateDirectory(outside);
        string source = Path.Combine(outside, "external.dll");
        File.WriteAllText(source, "outside plugin bytes");
        string linked = Path.Combine(f.Game, "plugins");
        Directory.CreateSymbolicLink(linked, outside);
        try
        {
            var config = f.Read();
            config.PluginStates[Path.Combine(linked, "external.dll")] = false;
            f.Save(config);
            Reject<IOException>(() => PreparePlugins(f), "Linked game plugin root is rejected before rename and absent-local early return");
            Check(File.ReadAllText(source) == "outside plugin bytes" && !File.Exists(source + ".disabled"), "Linked plugin rejection leaves outside enabled filename and bytes unchanged");
        }
        finally { Directory.Delete(linked); }
        Directory.CreateDirectory(local);
        string externalFile = Path.Combine(outside, "source.dll"), localLink = Path.Combine(local, "final-linked-source.dll");
        File.WriteAllText(externalFile, "linked source bytes");
        File.CreateSymbolicLink(localLink, externalFile);
        try
        {
            var config = f.Read();
            config.PluginStates[localLink] = false;
            f.Save(config);
            Reject<IOException>(() => PreparePlugins(f), "Linked local plugin file is rejected before disabled rename");
            Check(File.Exists(localLink) && !File.Exists(localLink + ".disabled") && File.ReadAllText(externalFile) == "linked source bytes", "Linked local source remains unchanged");
        }
        finally { File.Delete(localLink); Directory.Delete(local); }
    }

    private static async Task PartialPluginFailureAsync(Fixture f, string install)
    {
        string local = Path.Combine(install, "plugins");
        Directory.CreateDirectory(local);
        string a = Path.Combine(local, "final-owned-a.dll"), b = Path.Combine(local, "final-owned-b.dll");
        File.WriteAllText(a, "local A"); File.WriteAllText(b, "local B");
        string[] sources = Directory.EnumerateFiles(local).ToArray();
        if (sources.Length != 2) throw new IOException("Partial plugin fixture needs exclusive fixture plugins.");
        string first = sources[0], second = sources[1], game = Path.Combine(f.Game, "plugins");
        Directory.CreateDirectory(game);
        string copied = Path.Combine(game, Path.GetFileName(first)), conflicting = Path.Combine(game, Path.GetFileName(second));
        File.WriteAllText(conflicting, "unowned game plugin");
        try
        {
            Reject<IOException>(() => PreparePlugins(f), "Later plugin filename conflict interrupts preparation");
            string ownership = Path.Combine(game, ".vicio-managed-plugins.json");
            using (var manifest = JsonDocument.Parse(File.ReadAllText(ownership)))
                Check(File.Exists(copied) && manifest.RootElement.TryGetProperty(Path.GetFileName(first), out _), "Successful earlier plugin copy retains ownership after later conflict");
            await f.Commands.SetPluginEnabledAsync(first, false, CancellationToken.None);
            await f.Commands.SetPluginEnabledAsync(second, false, CancellationToken.None);
            PreparePlugins(f);
            Check(!File.Exists(copied) && File.ReadAllText(conflicting) == "unowned game plugin", "Next preparation removes disabled owned copy and preserves conflicting unowned bytes");
        }
        finally
        {
            foreach (string source in new[] { a, b })
                foreach (string path in new[] { source, source + ".disabled" }) if (File.Exists(path)) File.Delete(path);
            Directory.Delete(local);
        }
    }

    private static async Task LinkedPatchImportsAsync(Fixture f, string install)
    {
        string source = Path.Combine(f.Root, "package"), image = Path.Combine(source, "image.dll");
        Directory.CreateDirectory(source); File.WriteAllText(image, "verified patch bytes");
        LauncherJson.Write(Path.Combine(source, "manifest.json"), new PatchManifest
        {
            Name = "final-safety", Id = "final-id", Kind = "image", BaseIdentity = new string('1', 16),
            RuntimeSha256 = new string('2', 64), Image = "image.dll", ImageSha256 = LauncherJson.Hash(image)
        });
        string bin = Path.Combine(install, "bin"), name = Path.Combine(bin, "final-safety"), id = Path.Combine(name, "final-id");
        if (Directory.Exists(bin)) throw new IOException("Patch link fixture needs a fresh isolated installation without bin.");
        foreach (string link in new[] { bin, name, id })
        {
            string outside = Path.Combine(f.Root, "outside-" + Path.GetFileName(link));
            Directory.CreateDirectory(outside);
            File.WriteAllText(Path.Combine(outside, "sentinel"), "untouched");
            Directory.CreateDirectory(Path.GetDirectoryName(link)!);
            Directory.CreateSymbolicLink(link, outside);
            try
            {
                var lines = new List<string>();
                int code = await f.Commands.ExecuteAsync(["patch", "enable", source], lines.Add, CancellationToken.None);
                Check(code != 0 && lines.Any(line => line.Contains("Linked filesystem", StringComparison.Ordinal)), "Patch import rejects linked managed destination " + Path.GetFileName(link));
                Check(Directory.EnumerateFileSystemEntries(outside).Select(Path.GetFileName).SequenceEqual(["sentinel"]) &&
                    f.Read().Profiles["Default"].Patches.Count == 0, "Rejected patch destination creates no external payload or profile selection " + Path.GetFileName(link));
            }
            finally { Directory.Delete(link); }
            if (Directory.Exists(name)) Directory.Delete(name);
            if (Directory.Exists(bin)) Directory.Delete(bin);
        }
    }

    private static void PreparePlugins(Fixture f)
    {
        try { Prepare.Invoke(f.Commands, [new LaunchSpecification { Game = Path.Combine(f.Game, "game.exe") }]); }
        catch (TargetInvocationException error) when (error.InnerException is not null) { System.Runtime.ExceptionServices.ExceptionDispatchInfo.Capture(error.InnerException).Throw(); }
    }

    private static void Check(bool condition, string label)
    {
        if (!condition) throw new Exception(label);
        Checks.Add(label); Console.WriteLine("PASS " + label);
    }
    private static void Reject<T>(Action action, string label) where T : Exception
    {
        try { action(); } catch (T) { Check(true, label); return; }
        throw new Exception("Expected " + typeof(T).Name + ": " + label);
    }
    private static async Task RejectAsync<T>(Func<Task> action, string label) where T : Exception
    {
        try { await action(); } catch (T) { Check(true, label); return; }
        throw new Exception("Expected " + typeof(T).Name + ": " + label);
    }

    private sealed class Fixture
    {
        public string Root { get; }
        public string Game { get; }
        private string Config { get; }
        public LauncherCommands Commands { get; }
        public Fixture(string root)
        {
            Root = root; Game = Path.Combine(root, "game"); Directory.CreateDirectory(Game);
            File.WriteAllText(Path.Combine(Game, "game.exe"), "inert title");
            File.WriteAllText(Path.Combine(Game, "MicrosoftGame.config"), "<Game><TitleId>7952987A</TitleId></Game>");
            Config = Path.Combine(root, "victory.launcher.json");
            Save(new LauncherConfiguration { Game = Path.Combine(Game, "game.exe"), Home = Path.Combine(root, "home"), Runtime = Path.Combine(root, "inert-runtime.exe") });
            Commands = new LauncherCommands(Config);
        }
        public LauncherConfiguration Read() => LauncherJson.Read<LauncherConfiguration>(Config);
        public void Save(LauncherConfiguration config) => LauncherJson.Write(Config, config);
    }
}
