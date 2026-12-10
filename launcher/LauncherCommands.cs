using System.Diagnostics;
using System.Globalization;
using System.IO.Pipes;
using System.Text;
using System.Text.Json.Nodes;

namespace Victory.Launcher;

public sealed partial class LauncherCommands
{
    public string InstallDirectory { get; } = AppContext.BaseDirectory;
    public string ConfigPath => store.PathName;
    private readonly ConfigurationStore store;
    private readonly string? homeOverride;
    private readonly SemaphoreSlim mutation = new(1, 1);
    public LauncherCommands(string? config = null, string? home = null)
    {
        store = new(config ?? Path.Combine(InstallDirectory, "victory.launcher.json"));
        homeOverride = home is null ? null : Path.GetFullPath(home);
    }
    public JsonObject ReadConfig() => JsonNode.Parse(LauncherJson.Text(store.Load()))!.AsObject();

    public async Task<int> ExecuteAsync(string[] args, Action<string> output, CancellationToken token,
        Func<StartupPrompt, CancellationToken, Task<StartupPromptChoice>>? prompt = null, Action<LauncherProgress>? progress = null)
    {
        try
        {
            var options = new CommandOptions(args);
            if (options.Value("--config") is { } config && Path.GetFullPath(config) != ConfigPath)
                return await new LauncherCommands(config, homeOverride).ExecuteAsync(options.Without("--config"), output, token, prompt, progress);
            if (options.Value("--home") is { } selectedHome)
                return await new LauncherCommands(ConfigPath, selectedHome).ExecuteAsync(options.Without("--home"), output, token, prompt, progress);
            string command = options.Words.FirstOrDefault() ?? "";
            string sub = options.Words.ElementAtOrDefault(1) ?? "";
            if (command == "help" || options.Has("--help") || options.Has("-h")) { output(Help); return 0; }
            if (command == "version" || options.Has("--version")) { output("Vicio 0.1 (configuration and control schema 1)"); return 0; }
            if (command.Length == 0) { output(Help); return 0; }
            bool editsConfig = command == "profile" && sub != "list"
                || command == "settings" && sub is "set" or "unset"
                || command == "patch" && sub is "enable" or "disable"
                || command == "config" && sub is "init" or "set" || command == "base" && sub == "capture";
            using var editLease = editsConfig ? store.AcquireEdit() : null;
            var configData = store.Load();
            string profileName = options.Value("--profile") ?? configData.DefaultProfile;
            if (!configData.Profiles.TryGetValue(profileName, out var profile)) throw new ArgumentException($"Unknown profile: {profileName}");
            string home = ResolveHome(configData);
            var sessionStore = new SessionStore(Path.Combine(home, "launcher"));
            switch (command)
            {
                case "config":
                    if (sub == "show") { output(LauncherJson.Text(configData)); return 0; }
                    if (sub == "set")
                    {
                        string field = options.Words.ElementAtOrDefault(2) ?? "";
                        string path = Path.GetFullPath(options.Words.ElementAtOrDefault(3) ?? throw new ArgumentException("Name a path."));
                        switch (field)
                        {
                            case "runtime": configData.Runtime = path; break;
                            case "game": configData.Game = path; break;
                            case "home": configData.Home = path; break;
                            case "repository": configData.Repository = path; break;
                            case "baseBuild": configData.BaseBuild = path; break;
                            case "settingsXml": configData.SettingsXml = path; break;
                            case "savesDirectory": configData.SavesDirectory = path; break;
                            default: throw new ArgumentException("Field must be runtime, game, home, repository or baseBuild.");
                        }
                        await SaveAsync(configData, token); output("Saved " + ConfigPath); return 0;
                    }
                    if (sub == "init")
                    {
                        if (File.Exists(ConfigPath)) throw new IOException("Configuration already exists; left unchanged.");
                        store.Save(configData); output(ConfigPath); return 0;
                    }
                    break;
                case "profile":
                    if (sub == "list") { output(LauncherJson.Text(new { defaultProfile = configData.DefaultProfile, profiles = configData.Profiles.Keys })); return 0; }
                    string name = options.Words.ElementAtOrDefault(2) ?? throw new ArgumentException("Name a profile.");
                    if (sub == "save")
                    {
                        if (configData.Profiles.ContainsKey(name)) throw new IOException("Profile already exists; choose another name.");
                        configData.Profiles[name] = System.Text.Json.JsonSerializer.Deserialize<LauncherProfile>(LauncherJson.Text(profile), LauncherJson.Options)!;
                    }
                    else if (sub == "delete")
                    {
                        if (name.Equals(configData.DefaultProfile, StringComparison.OrdinalIgnoreCase)) throw new ArgumentException("Cannot delete the default profile.");
                        if (!configData.Profiles.Remove(name)) throw new ArgumentException("No such profile.");
                    }
                    else if (sub == "precache")
                    {
                        if (!configData.Profiles.TryGetValue(name, out var selected)) throw new ArgumentException("No such profile.");
                        selected.PrecacheBeforeLaunch = options.Words.ElementAtOrDefault(3) switch
                        { "on" => true, "off" => false, _ => throw new ArgumentException("Use on or off.") };
                    }
                    else if (sub == "arguments")
                    {
                        if (!configData.Profiles.TryGetValue(name, out var selected)) throw new ArgumentException("No such profile.");
                        selected.GameCommandLine = options.Value("--command-line") ?? options.Words.ElementAtOrDefault(3) ?? "";
                        if (selected.GameCommandLine.IndexOfAny(['\r', '\n', '\0']) >= 0) throw new ArgumentException("Game command line must be one line.");
                        selected.Arguments.Clear();
                    }
                    else if (sub == "default")
                    {
                        if (!configData.Profiles.ContainsKey(name)) throw new ArgumentException("No such profile.");
                        configData.DefaultProfile = name;
                    }
                    else break;
                    await SaveAsync(configData, token); output($"Saved {ConfigPath}"); return 0;
                case "settings":
                    if (sub == "list")
                    {
                        output(LauncherJson.Text(new { profile = profileName, saved = profile.Variables, capabilities = sessionStore.Capabilities() })); return 0;
                    }
                    if (sub == "set")
                    {
                        var pair = SplitVariable(options.Words.ElementAtOrDefault(2) ?? "");
                        profile.Variables[pair.Key] = pair.Value;
                    }
                    else if (sub == "unset")
                    {
                        string key = options.Words.ElementAtOrDefault(2) ?? "";
                        ConfigurationStore.ValidateVariable(key, ""); profile.Variables.Remove(key);
                    }
                    else if (sub == "apply")
                    {
                        var changes = options.Values("--set").Select(SplitVariable).ToDictionary(p => p.Key, p => p.Value, StringComparer.Ordinal);
                        if (changes.Count == 0) throw new ArgumentException("Use --set VICTORY_NAME=value for each live change.");
                        output(await sessionStore.ApplyLiveAsync(changes, options.Timeout, token)); return 0;
                    }
                    else break;
                    await SaveAsync(configData, token); output("Saved for the next launch. Use settings apply for acknowledged live changes."); return 0;
                case "launch":
                case "precache":
                {
                    var variables = new SortedDictionary<string, string>(profile.Variables, StringComparer.Ordinal);
                    foreach (var pair in options.Values("--set").Select(SplitVariable)) variables[pair.Key] = pair.Value;
                    var patches = options.Values("--patch").Count > 0 ? options.Values("--patch") : profile.Patches;
                    var plan = new LaunchSpecification
                    {
                        Runtime = options.Value("--runtime") is { } runtime ? Path.GetFullPath(runtime) : store.Resolve(configData.Runtime),
                        Game = options.Value("--game") is { } game ? Path.GetFullPath(game) : store.Resolve(configData.Game),
                        Profile = profileName, Console = profile.Console, Variables = variables,
                        Arguments = [.. profile.GameCommandLine is null ? profile.Arguments : GameCommandLine.Split(profile.GameCommandLine), .. options.TitleArguments], Home = home,
                        RuntimeArguments = [.. profile.RuntimeArguments], PrecacheBeforeLaunch = !options.Has("--no-precache") && (profile.PrecacheBeforeLaunch || options.Has("--precache")), FullPrecache = options.Has("--complete"),
                        Config = ConfigPath, Patches = options.Values("--patch").Count > 0 ? patches.Select(Path.GetFullPath).ToList() : patches.Select(store.Resolve).ToList()
                    };
                    if (options.Has("--dry-run")) { output(LauncherJson.Text(plan)); return 0; }
                    if (options.Has("--precache") && options.Has("--no-precache")) throw new ArgumentException("Choose --precache or --no-precache, not both.");
                    using var runLease = sessionStore.AcquireRun();
                    if (BaselineRuntime.Matches(plan.Runtime) && (command == "precache" || plan.Patches.Count > 0))
                        throw new InvalidOperationException("The 71B3380F baseline does not support Vicio patch sets or standalone precaching. Use the experimental runtime configuration, or launch --precache --complete for the baseline full preload.");
                    if (command == "precache") return await RunPrecacheAsync(plan, options, sessionStore, output, token, prompt, progress);
                    bool wait = options.Has("--wait");
                    var foregroundPrompt = wait ? prompt : null;
                    var patchService = new PatchService(store, sessionStore);
                    var selection = plan.Patches.Count > 0 ? patchService.ResolveLaunch(configData, plan.Patches, plan.Variables, plan.Runtime) : null;
                    if (plan.PrecacheBeforeLaunch && !BaselineRuntime.Matches(plan.Runtime))
                    {
                        int result = await RunPrecacheAsync(plan, options, sessionStore, output, token, foregroundPrompt, progress);
                        if (result != 0) return result;
                    }
                    return await LaunchAsync(plan, selection, wait, sessionStore, output, token, foregroundPrompt, progress);
                }
                case "graphics":
                    if (sub == "list") { output(LauncherJson.Text(new { options = ReadGraphicsOptions(), values = ReadGraphicsSettings(profileName) })); return 0; }
                    if (sub == "set") { var pair = SplitVariable(options.Words.ElementAtOrDefault(2) ?? ""); await SaveGraphicsSettingsAsync(new Dictionary<string, string> { [pair.Key] = pair.Value }, token, profileName); output("Saved F1 settings for the next start."); return 0; }
                    break;
                case "cache":
                    if (sub is "info" or "list") { output(LauncherJson.Text(ReadStorageLocations(profileName))); return 0; }
                    if (sub == "clear") { await ClearCacheAsync(token, options.Value("--confirm-path") ?? throw new ArgumentException("Use --confirm-path with the cache path from cache info."), profileName); output("Cache cleared; saves retained."); return 0; }
                    break;
                case "saves":
                    if (sub == "list") { output(LauncherJson.Text(ReadSaveGames(profileName))); return 0; }
                    string save = Path.GetFullPath(options.Words.ElementAtOrDefault(2) ?? throw new ArgumentException("Name a save path or archive."));
                    if (sub == "import") { await ImportSaveAsync(save, token, profileName); output("Save imported."); return 0; }
                    if (sub == "export") { output(await ExportSaveAsync(save, options.Value("--output") ?? throw new ArgumentException("Use --output FILE.zip."), token, profileName)); return 0; }
                    if (sub == "delete")
                    {
                        if (!SamePath(save, Path.GetFullPath(options.Value("--confirm-path") ?? throw new ArgumentException("Use --confirm-path with the selected save path.")))) throw new ArgumentException("Confirmed save path differs.");
                        await DeleteSaveAsync(save, token, profileName); output("Save moved to Recycle Bin."); return 0;
                    }
                    break;
                case "xml":
                    if (sub == "list") { output(LauncherJson.Text(ReadGameSettingsXml(profileName))); return 0; }
                    if (sub == "set")
                    {
                        string field = options.Words.ElementAtOrDefault(2) ?? ""; int equals = field.IndexOf('=');
                        if (equals < 1) throw new ArgumentException("Use xml set KEY=VALUE from xml list.");
                        await SaveGameSettingsXmlAsync(new Dictionary<string, string> { [field[..equals]] = field[(equals + 1)..] }, token, profileName); output("Game settings XML saved with a backup."); return 0;
                    }
                    break;
                case "plugins":
                    if (sub == "list") { output(LauncherJson.Text(ReadPlugins())); return 0; }
                    if (sub is "enable" or "disable") { await SetPluginEnabledAsync(options.Words.ElementAtOrDefault(2) ?? throw new ArgumentException("Name a listed plugin path."), sub == "enable", token); output("Plugin setting saved for the next launch; loaded modules remain resident."); return 0; }
                    break;
                case "status": output(LauncherJson.Text(sessionStore.Status())); return 0;
                case "stop": output(await sessionStore.StopAsync(token)); return 0;
                case "runs":
                    if (sub == "show") { output(LauncherJson.Text(await ReadRunReportAsync(options.Words.ElementAtOrDefault(2) ?? throw new ArgumentException("Name a run folder."), token))); return 0; }
                    if (sub == "export") { output(await ExportRunAsync(options.Words.ElementAtOrDefault(2) ?? throw new ArgumentException("Name a run folder."), options.Value("--output") ?? throw new ArgumentException("Use --output FILE.zip."), token)); return 0; }
                    output(LauncherJson.Text(new { directory = sessionStore.Runs, runs = ReadRunHistory() })); return 0;
                case "base":
                case "patch":
                    return await new PatchService(store, sessionStore).ExecuteAsync(command, sub, options, configData, profile, output, token);
            }
            throw new ArgumentException("Unknown or incomplete command.\n" + Help);
        }
        catch (PendingRequestException error) { output("Pending: " + error.Message); return 3; }
        catch (OperationCanceledException) { output("Cancelled. Owned child processes stopped; published cache work retained. Unfinished work may repeat."); return 130; }
        catch (Exception error) { output("Error: " + error.Message); return 1; }
    }

    private static Func<StartupPrompt, CancellationToken, Task<StartupPromptChoice>>? DownloadPrompt(LaunchSpecification plan,
        SessionStore sessions, Action<string> output, Action<LauncherProgress>? progress,
        Func<StartupPrompt, CancellationToken, Task<StartupPromptChoice>>? prompt)
    {
        if (prompt is null) return null;
        return async (request, token) =>
        {
            StartupPromptChoice choice = await prompt(request, token);
            if (choice.Decision == StartupDecision.Accept)
            {
                string destination = request.Kind switch
                {
                    "nvidia-dlss" => Path.Combine(plan.Home, "nvidia-sdk"),
                    "amd-fsr" => Path.Combine(plan.Home, "amd-fidelityfx"),
                    "mfg-unlocker" => Path.Combine(plan.Home, "mfg-unlocker"),
                    "d3d12-runtime" => Path.Combine(Path.GetDirectoryName(plan.Runtime)!, "D3D12"),
                    _ => throw new InvalidDataException("Unknown SDK request.")
                };
                int result = await LauncherDownloads.RunAsync(request.Kind, destination, plan, sessions, output, progress, token);
                if (result != 0) throw new IOException("SDK preparation failed. See the download run report.");
            }
            return choice;
        };
    }

    private async Task SaveAsync(LauncherConfiguration config, CancellationToken token)
    {
        await mutation.WaitAsync(token);
        try { store.Save(config); } finally { mutation.Release(); }
    }

    private static KeyValuePair<string, string> SplitVariable(string text)
    {
        int split = text.IndexOf('=');
        if (split < 1) throw new ArgumentException("Expected VICTORY_NAME=value.");
        string key = text[..split], value = text[(split + 1)..];
        ConfigurationStore.ValidateVariable(key, value);
        return new(key, value);
    }

    private static async Task<int> LaunchAsync(LaunchSpecification plan, PatchService.Selection? selection, bool wait, SessionStore sessions,
        Action<string> output, CancellationToken token, Func<StartupPrompt, CancellationToken, Task<StartupPromptChoice>>? prompt = null,
        Action<LauncherProgress>? progress = null)
    {
        plan.Validate();
        if (sessions.Current() is { } existing && SessionStore.IsRunning(existing)) throw new InvalidOperationException("This launcher home already owns a running session. Inspect status before starting another.");
        new LauncherCommands(plan.Config).PreparePlugins(plan);
        if (BaselineRuntime.Matches(plan.Runtime) && plan.PrecacheBeforeLaunch && plan.FullPrecache)
            progress?.Invoke(new("precache", "preload", "Preparing the complete recorded cache history with the baseline runtime."));
        if (BaselineRuntime.Matches(plan.Runtime)) await BaselineRuntime.PrepareAsync(plan, sessions, output, token, prompt, progress);
        else prompt = DownloadPrompt(plan, sessions, output, progress, prompt);
        Action<string> runtimeOutput = plan.PrecacheBeforeLaunch ? OperationProgress.RoutePrecache(output, progress) : output;
        var record = sessions.Create("play", plan);
        string control = Path.Combine(record.Directory, "control");
        string recordPath = Path.Combine(record.Directory, "run.json");
        string launchProgram = Environment.ProcessPath ?? throw new InvalidOperationException("Cannot identify the launcher executable.");
        record.Token = Guid.NewGuid().ToString("N"); record.Control = control;
        sessions.InitializeControl(record);
        string privateImage = Path.Combine(control, "victory_hot.dll");
        var variables = new SortedDictionary<string, string>(plan.Variables, StringComparer.Ordinal)
        {
            ["VICTORY_CONTROL_DIR"] = control, ["VICTORY_CONTROL_TOKEN"] = record.Token,
            ["VICTORY_HOT_DLL"] = privateImage,
            ["VICTORY_LAUNCHER_RESTART"] = launchProgram,
            ["VICTORY_LAUNCHER_SESSION"] = recordPath
        };
        if (selection is not null)
        {
            File.Copy(selection.Image, privateImage);
            record.InitialImageSha256 = LauncherJson.Hash(privateImage);
            if (!record.InitialImageSha256.Equals(selection.Sha256, StringComparison.OrdinalIgnoreCase))
            {
                File.Delete(privateImage);
                record.Error = "Selected patch image changed before launch.";
                sessions.Save(record);
                throw new InvalidDataException(record.Error);
            }
            string requirements = string.Concat(selection.Requirements.OrderBy(pair => pair.Key, StringComparer.Ordinal)
                .Select(pair => $"require:{pair.Key}={pair.Value}\n"));
            LauncherJson.AtomicText(Path.Combine(control, "initial-patch.txt"),
                $"schema=1\ntoken={record.Token}\nsha256={record.InitialImageSha256}\n" + requirements);
        }
        var start = plan.PlayStartInfo(variables, [], includeTitleArguments: true);
        record.Arguments = start.ArgumentList.ToList();
        record.Environment = variables; record.Kind = "play";
        if (!wait)
        {
            sessions.Save(record);
            return await StartDetachedAsync(launchProgram, recordPath, output, token);
        }
        return await OwnedProcess.RunAsync(start, record, sessions, runtimeOutput, token, true, prompt: prompt);
    }

    private static string StartupPipeName(string recordPath) =>
        "vicio-start-" + LauncherJson.Fingerprint(Path.GetFullPath(recordPath).ToUpperInvariant());

    private static async Task<bool> ReadStartupSignalAsync(Stream pipe, CancellationToken token = default)
    {
        var signal = new byte[1];
        return await pipe.ReadAsync(signal.AsMemory(), token) == 1 && signal[0] == 1;
    }

    private static async Task<int> StartDetachedAsync(string launchProgram, string recordPath, Action<string> output, CancellationToken token)
    {
        using var pipe = new NamedPipeServerStream(StartupPipeName(recordPath), PipeDirection.InOut, 1,
            PipeTransmissionMode.Byte, PipeOptions.Asynchronous | PipeOptions.CurrentUserOnly);
        using var deadline = CancellationTokenSource.CreateLinkedTokenSource(token);
        deadline.CancelAfter(TimeSpan.FromSeconds(10));
        // Shell launch keeps the quiet owner independent of the CLI's redirected handles.
        var supervisor = new ProcessStartInfo(launchProgram) { UseShellExecute = true, WindowStyle = ProcessWindowStyle.Hidden };
        supervisor.ArgumentList.Add("__run-session"); supervisor.ArgumentList.Add(recordPath);
        token.ThrowIfCancellationRequested();
        using var owner = Process.Start(supervisor) ?? throw new IOException("Session owner did not start.");
        bool committed = false;
        try
        {
            await pipe.WaitForConnectionAsync(deadline.Token);
            if (!await ReadStartupSignalAsync(pipe, deadline.Token))
                throw new IOException(LauncherJson.Read<SessionRecord>(recordPath).Error ?? "Session owner exited before confirming startup.");
            var started = LauncherJson.Read<SessionRecord>(recordPath);
            if (started.Pid <= 0 || started.ProcessStartedUtc == default)
                throw new IOException("Session owner confirmed startup without a valid runtime identity.");
            deadline.Token.ThrowIfCancellationRequested();
            // A successful one-byte write commits the transfer to the owner. Closing the
            // connection before this point instead tells it to stop and reap the runtime.
            await pipe.WriteAsync(new byte[] { 1 });
            committed = true;
            output(LauncherJson.Text(started));
            return 0;
        }
        catch (OperationCanceledException) when (!token.IsCancellationRequested)
        {
            throw new IOException("Session owner did not confirm startup. Inspect " + recordPath);
        }
        finally
        {
            pipe.Dispose();
            if (!committed)
            {
                using var grace = new CancellationTokenSource(TimeSpan.FromSeconds(3));
                try { await owner.WaitForExitAsync(grace.Token); }
                catch (OperationCanceledException) { await OwnedProcess.StopTreeAsync(owner); }
            }
        }
    }

    public static async Task<int> RunBackgroundAsync(string recordPath)
    {
        try
        {
            using var pipe = new NamedPipeClientStream(".", StartupPipeName(recordPath), PipeDirection.InOut,
                PipeOptions.Asynchronous | PipeOptions.CurrentUserOnly);
            await pipe.ConnectAsync(10000);
            using var abandoned = new CancellationTokenSource();
            var handoff = AwaitDetachedTransferAsync(pipe, abandoned);
            try
            {
                var record = LauncherJson.Read<SessionRecord>(recordPath);
                var sessions = new SessionStore(Path.GetDirectoryName(Path.GetDirectoryName(record.Directory))!);
                record.Specification.Validate();
                if (record.InitialImageSha256 is { } hash &&
                    !LauncherJson.Hash(record.Environment["VICTORY_HOT_DLL"]).Equals(hash, StringComparison.OrdinalIgnoreCase))
                    throw new InvalidDataException("Startup patch image changed before launch.");
                var start = record.Specification.PlayStartInfo(record.Environment, [], includeTitleArguments: true);
                return await OwnedProcess.RunAsync(start, record, sessions, _ => { }, abandoned.Token, true, async () =>
                {
                    await pipe.WriteAsync(new byte[] { 1 }, abandoned.Token);
                    await handoff;
                    abandoned.Token.ThrowIfCancellationRequested();
                    pipe.Dispose();
                });
            }
            finally
            {
                pipe.Dispose();
                await handoff;
            }
        }
        catch { return 1; }
    }

    private static async Task AwaitDetachedTransferAsync(Stream pipe, CancellationTokenSource abandoned)
    {
        try { if (await ReadStartupSignalAsync(pipe)) return; }
        catch (Exception error) when (error is IOException or ObjectDisposedException or OperationCanceledException) { }
        await abandoned.CancelAsync();
    }

    public static async Task<int> RestartBackgroundAsync(string recordPath, bool precache)
    {
        string? diagnostic = null;
        try
        {
            recordPath = Path.GetFullPath(recordPath);
            var previous = LauncherJson.Read<SessionRecord>(recordPath);
            var plan = previous.Specification;
            if (!Path.IsPathFullyQualified(plan.Home) || previous.Schema != 1 || previous.Kind != "play" ||
                previous.Pid <= 0 || previous.ProcessStartedUtc == default || !Guid.TryParseExact(previous.Token, "N", out _) ||
                string.IsNullOrEmpty(previous.Id) || previous.Id != Path.GetFileName(previous.Id))
                throw new InvalidDataException("Invalid launcher restart receipt.");
            var sessions = new SessionStore(Path.Combine(plan.Home, "launcher"));
            string directory = Path.Combine(sessions.Runs, previous.Id);
            if (!SamePath(recordPath, Path.Combine(directory, "run.json")) || !SamePath(previous.Directory, directory) ||
                !SamePath(previous.Control, Path.Combine(directory, "control")) ||
                !previous.Environment.TryGetValue("VICTORY_LAUNCHER_SESSION", out var target) || !SamePath(target, recordPath))
                throw new InvalidDataException("Restart receipt does not identify its launcher session.");
            string restartLog = Path.Combine(directory, "restart.log");
            diagnostic = restartLog;

            using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(10));
            await WaitForPreviousAsync(previous, timeout.Token);
            using var runLease = await AcquireRestartRunAsync(sessions, timeout.Token);
            var current = sessions.Current();
            if (current is null || current.Id != previous.Id || current.Token != previous.Token || current.Pid != previous.Pid ||
                current.ProcessStartedUtc != previous.ProcessStartedUtc || !SamePath(current.Directory, directory) || !SamePath(current.Control, previous.Control) ||
                SessionStore.IsRunning(current))
                throw new InvalidOperationException("The requested session is no longer the stopped current session.");

            plan.Validate();
            if (!LauncherJson.Hash(plan.Runtime).Equals(previous.RuntimeSha256, StringComparison.OrdinalIgnoreCase))
                throw new InvalidDataException("Runtime executable changed since the recorded launch.");
            var image = RestartImage(current);
            File.AppendAllText(restartLog, $"Restarting {previous.Id}, preload={precache}, image={image?.Image ?? "baseline"}.{Environment.NewLine}");
            if (precache)
            {
                int result = await RunPrecacheAsync(plan, new CommandOptions([]), sessions, _ => { }, CancellationToken.None);
                if (result != 0)
                {
                    File.AppendAllText(restartLog, $"Restart precache exited {result}.{Environment.NewLine}");
                    return result;
                }
            }
            return await LaunchAsync(plan, image, true, sessions, _ => { }, CancellationToken.None);
        }
        catch (Exception error)
        {
            if (diagnostic is not null)
            {
                try { File.AppendAllText(diagnostic, "Restart failed: " + error.Message + Environment.NewLine); }
                catch (Exception logError) when (logError is IOException or UnauthorizedAccessException) { }
            }
            return 1;
        }
    }

    private static bool SamePath(string first, string second) =>
        Path.IsPathFullyQualified(first) && Path.IsPathFullyQualified(second) &&
        string.Equals(Path.TrimEndingDirectorySeparator(Path.GetFullPath(first)), Path.TrimEndingDirectorySeparator(Path.GetFullPath(second)), StringComparison.OrdinalIgnoreCase);

    private static async Task WaitForPreviousAsync(SessionRecord previous, CancellationToken token)
    {
        if (!SessionStore.IsRunning(previous)) return;
        Process process;
        try { process = Process.GetProcessById(previous.Pid); }
        catch (ArgumentException) { return; }
        using (process)
        {
            try
            {
                if (!process.HasExited && process.StartTime.ToUniversalTime() == previous.ProcessStartedUtc &&
                    SamePath(process.MainModule!.FileName, previous.Specification.Runtime))
                    await process.WaitForExitAsync(token);
            }
            catch (InvalidOperationException) when (process.HasExited) { }
        }
    }

    private static async Task<FileStream> AcquireRestartRunAsync(SessionStore sessions, CancellationToken cancellation)
    {
        while (true)
        {
            cancellation.ThrowIfCancellationRequested();
            try { return sessions.AcquireRun(); }
            catch (IOException error) when ((error.HResult & 0xffff) is 32 or 33)
            {
                // The exited runtime's owner may still be draining its streams and saving its receipt.
                await Task.Delay(50, cancellation);
            }
        }
    }

    private static PatchService.Selection? RestartImage(SessionRecord session)
    {
        string control = session.Control;
        string durable = Path.Combine(control, "active-patch.txt");
        string pointer = Path.Combine(control, "active-image.txt");
        if (File.Exists(durable))
        {
            var applied = AppliedImage(durable, session, allowStartup: true)
                ?? throw new InvalidDataException("The durable active patch receipt is invalid.");
            return applied.Selection;
        }
        if (File.Exists(pointer))
        {
            string active = File.ReadAllText(pointer);
            DateTime published = File.GetLastWriteTimeUtc(pointer);
            var applied = Directory.EnumerateFiles(control, "patch-receipt.txt*")
                .Where(file => File.GetLastWriteTimeUtc(file) >= published)
                .Select(file => AppliedImage(file, session))
                .Where(receipt => receipt.HasValue && SamePath(receipt.Value.Selection.Image, active))
                .OrderByDescending(receipt => receipt!.Value.Generation)
                .FirstOrDefault()
                ?? throw new InvalidDataException("The active patch has no matching applied receipt.");
            return applied.Selection;
        }
        string initial = Path.Combine(control, "victory_hot.dll");
        if (session.InitialImageSha256 is { } hash)
        {
            string proofPath = Path.Combine(control, "initial-patch.txt");
            if (!File.Exists(proofPath)) return new PatchService.Selection(initial, hash, new(StringComparer.Ordinal));
            var proof = SessionStore.ReadFields(proofPath);
            if (!SessionStore.Match(proof, "schema", "1") || !SessionStore.Match(proof, "token", session.Token) ||
                !SessionStore.Match(proof, "sha256", hash))
                throw new InvalidDataException("The startup patch proof does not match the recorded image.");
            return new PatchService.Selection(initial, hash, PatchRequirements(proof));
        }
        if (File.Exists(initial)) throw new InvalidDataException("Startup patch image has no recorded SHA-256.");
        return null;
    }

    private static (PatchService.Selection Selection, ulong Generation)? AppliedImage(string receipt, SessionRecord session, bool allowStartup = false)
    {
        var fields = SessionStore.ReadFields(receipt);
        string? Field(string name) => fields.TryGetValue(name, out var values) && values.Length == 1 ? values[0] : null;
        string? image = Field("image"), hash = Field("sha256"), id = Field("id");
        if (Field("schema") != "1" || Field("status") != "applied" || Field("token") != session.Token ||
            Field("pid") != session.Pid.ToString(CultureInfo.InvariantCulture) ||
            (!Guid.TryParseExact(id, "N", out _) && !(allowStartup && id == "startup")) ||
            image is null || !Path.IsPathFullyQualified(image) || hash is null || hash.Length != 64 || !hash.All(Uri.IsHexDigit) ||
            !ulong.TryParse(Field("generation"), NumberStyles.None, CultureInfo.InvariantCulture, out ulong generation) || generation == 0)
            return null;
        return (new PatchService.Selection(image, hash, PatchRequirements(fields)), generation);
    }

    private static Dictionary<string, string> PatchRequirements(Dictionary<string, string[]> fields)
    {
        var requirements = new Dictionary<string, string>(StringComparer.Ordinal);
        foreach (var (name, values) in fields.Where(field => field.Key.StartsWith("require:", StringComparison.Ordinal)))
        {
            if (values.Length != 1) throw new InvalidDataException("The patch proof repeats a requirement.");
            string key = name["require:".Length..];
            ConfigurationStore.ValidateVariable(key, values[0]);
            requirements.Add(key, values[0]);
        }
        return requirements;
    }

    private static async Task<int> RunPrecacheAsync(LaunchSpecification plan, CommandOptions options, SessionStore sessions,
        Action<string> output, CancellationToken token, Func<StartupPrompt, CancellationToken, Task<StartupPromptChoice>>? prompt = null,
        Action<LauncherProgress>? progress = null)
    {
        plan.Validate();
        if (sessions.Current() is { } current && SessionStore.IsRunning(current)) throw new InvalidOperationException("Close the running session before writing its precache.");
        if (BaselineRuntime.Matches(plan.Runtime)) throw new InvalidOperationException("The unchanged baseline supports full preload only as part of Play. Select the experimental runtime for standalone preparation.");
        string stage = options.Value("--stage") ?? (options.Words.FirstOrDefault() == "launch" && !options.Has("--complete") ? "pipelines" : "all");
        if (stage is not ("all" or "shaders" or "pipelines")) throw new ArgumentException("Stage must be shaders, pipelines or all.");
        var playOptions = new List<string> { "--precache-only", "--precache-stage", stage };
        if (!options.Has("--complete"))
        {
            bool library = await RuntimeFeatures.HasLibraryPreparationAsync(plan.Runtime, token);
            if (library) playOptions.Add("--precache-library-only");
            else if (stage != "shaders")
                throw new InvalidOperationException("This runtime only offers exhaustive pipeline warming. Select the updated experimental runtime for normal preparation, or request --complete explicitly.");
        }
        progress?.Invoke(new("precache", "preparing", stage == "pipelines" ? "Preparing the recorded loading and slow pipeline library." : stage == "shaders" ? "Preparing missing shader translations." : "Preparing shaders and the recorded pipeline library."));
        prompt = DownloadPrompt(plan, sessions, output, progress, prompt);
        if (options.Value("--jobs") is { } jobs)
        {
            if (!int.TryParse(jobs, out int count) || count is < 1 or > 256) throw new ArgumentException("Workers must be between 1 and 256.");
            playOptions.Add("--precache-jobs");
            playOptions.Add(count.ToString(System.Globalization.CultureInfo.InvariantCulture));
        }
        output($"Preparing {stage} with the {plan.Profile} play settings. Existing compatible cache entries are retained.");
        var record = sessions.Create("precache-" + stage, plan);
        var start = plan.PlayStartInfo(plan.Variables, playOptions, includeTitleArguments: false);
        int result;
        long refusedShaders = 0, unavailablePipelines = 0;
        var precacheOutput = OperationProgress.RoutePrecache(output, progress, update =>
        {
            if (update.Stage == "shaders") refusedShaders = Math.Max(refusedShaders, update.Refused);
            else if (update.Stage is "pipelines" or "library") unavailablePipelines = Math.Max(unavailablePipelines, update.Refused);
        });
        try { result = await OwnedProcess.RunAsync(start, record, sessions, precacheOutput, token, false, prompt: prompt); }
        catch (OperationCanceledException) { progress?.Invoke(new("precache", "preparing", "Preparation canceled; published entries retained. Unfinished work may repeat.", State: "canceled")); throw; }
        catch { progress?.Invoke(new("precache", "preparing", "Preparation failed; inspect the run report.", State: "failed")); throw; }
        var unavailable = new List<string>();
        if (refusedShaders > 0) unavailable.Add($"{refusedShaders:N0} shader translations");
        if (unavailablePipelines > 0) unavailable.Add($"{unavailablePipelines:N0} pipelines");
        string completion = result != 0 ? "Cache preparation failed." : unavailable.Count == 0
            ? "Cache preparation completed."
            : $"Preparation pass completed; {string.Join(" and ", unavailable)} remain unavailable. See the run log for reasons.";
        progress?.Invoke(new("precache", "preparing", completion, State: result == 0 ? "completed" : "failed"));
        if (unavailable.Count > 0) output(completion);
        if (result != 0) return result;
        if (options.Has("--complete") && stage == "all")
        {
            try { PrecacheState.Record(new LauncherCommands(plan.Config).ReadStorageLocations(plan.Profile).CacheDirectory, plan.Runtime); }
            catch (Exception error) when (error is IOException or InvalidDataException or UnauthorizedAccessException)
            { output("Full precache completed, but its marker could not be written: " + error.Message); }
        }
        output("Precache command completed. Coverage and compatibility are reported by the runtime; unseen game pipelines may remain."); return 0;
    }

    public const string Help = """
Vicio - no arguments opens the GUI
  config init|show|set FIELD PATH          Optional adjacent victory.launcher.json
  profile list|save NAME|delete NAME|default NAME
  settings list|set NAME=VALUE|unset NAME   Save profile variables
  settings apply --set NAME=VALUE          Apply a session-bound live batch
  launch [--no-precache|--precache] [--wait] [--dry-run]  Discover the adjacent game and runtime
  precache [--stage shaders|pipelines|all] [--jobs N] [--complete]
                                          Use the play profile without starting the title
  base capture --output DIR               Freeze a developer hot-build base
  patch create --worktree DIR --output DIR
  patch enable PATH|disable PATH|list|build|apply|restore
  profile precache NAME on|off
  profile arguments NAME --command-line TEXT
  graphics list|set NAME=VALUE             Same settings as F1
  cache info|clear --confirm-path PATH
  xml list|set KEY=VALUE                    Native settings.xml
  saves list|import ZIP|export PATH --output ZIP
  saves delete PATH --confirm-path PATH    Move to Recycle Bin
  plugins list|enable PATH|disable PATH     Next-launch module selection
  status | stop | runs [show DIR|export DIR --output ZIP] | version
Common: --config FILE --home DIR --profile NAME --set NAME=VALUE --patch PATH
Launch: --runtime FILE --game FILE -- [title arguments]
Live/patch apply: --timeout SECONDS (default 15; no present remains pending)
Paths in configuration are relative to that configuration file.
""";
}

public sealed class LaunchSpecification
{
    public string Runtime { get; set; } = "";
    public string Game { get; set; } = "";
    public string Profile { get; set; } = "";
    public string Console { get; set; } = "series-x";
    public string Home { get; set; } = "";
    public string Config { get; set; } = "";
    public SortedDictionary<string, string> Variables { get; set; } = new(StringComparer.Ordinal);
    public List<string> Arguments { get; set; } = [];
    public List<string> RuntimeArguments { get; set; } = [];
    public List<string> Patches { get; set; } = [];
    public bool PrecacheBeforeLaunch { get; set; } = true;
    public bool FullPrecache { get; set; }
    public void Validate()
    {
        if (!File.Exists(Runtime)) throw new FileNotFoundException("Runtime not found. Put victory.exe beside the launcher or configure runtime.", Runtime);
        if (BaselineRuntime.Matches(Runtime) && Arguments.Count > 0) throw new InvalidDataException("The unchanged 71B3380F Play mode cannot forward game arguments. Use the experimental runtime for the saved game command line.");
        if (Path.GetFullPath(Runtime).Equals(Environment.ProcessPath, StringComparison.OrdinalIgnoreCase)) throw new InvalidDataException("The launcher cannot be its own runtime.");
        if (!File.Exists(Game)) throw new FileNotFoundException("Game not found. Put game_scarlett_master.exe beside the launcher or configure game.", Game);
    }
    public ProcessStartInfo PlayStartInfo(IReadOnlyDictionary<string, string> variables, IEnumerable<string> playOptions, bool includeTitleArguments)
    {
        var utf8 = new UTF8Encoding(encoderShouldEmitUTF8Identifier: false);
        var start = new ProcessStartInfo(Runtime)
        {
            WorkingDirectory = Path.GetDirectoryName(Game)!,
            UseShellExecute = false,
            CreateNoWindow = true,
            RedirectStandardOutput = true,
            RedirectStandardError = true,
            RedirectStandardInput = true,
            StandardOutputEncoding = utf8,
            StandardErrorEncoding = utf8,
            StandardInputEncoding = utf8
        };
        foreach (string key in start.Environment.Keys.Where(k => k.StartsWith("VICTORY_", StringComparison.OrdinalIgnoreCase)).ToArray()) start.Environment.Remove(key);
        start.Environment["VICTORY_HOME"] = Home;
        bool baseline = BaselineRuntime.Matches(Runtime);
        if (!baseline) start.Environment[StartupPrompts.EnvironmentName] = "stdio";
        start.ArgumentList.Add("play");
        start.ArgumentList.Add(Game);
        if (!baseline) start.ArgumentList.Add("--launcher-prompts");
        if (baseline && PrecacheBeforeLaunch && FullPrecache) start.ArgumentList.Add("--preload");
        if (Console == "series-s") start.ArgumentList.Add("--series-s");
        foreach (string argument in RuntimeArguments) start.ArgumentList.Add(argument);
        foreach (var (key, value) in variables)
        {
            if (value.Length == 0) start.Environment.Remove(key); else start.Environment[key] = value;
            start.ArgumentList.Add("--set");
            start.ArgumentList.Add($"{key}={value}");
        }
        foreach (string option in playOptions) start.ArgumentList.Add(option);
        if (includeTitleArguments && Arguments.Count > 0)
        {
            start.ArgumentList.Add("--");
            foreach (string argument in Arguments) start.ArgumentList.Add(argument);
        }
        return start;
    }
}

public sealed class CommandOptions
{
    private readonly List<KeyValuePair<string, string>> values = [];
    private readonly HashSet<string> flags = [];
    public List<string> Words { get; } = [];
    public List<string> TitleArguments { get; } = [];
    public CommandOptions(string[] args)
    {
        string[] flagNames = ["--wait", "--precache", "--dry-run", "--help", "-h", "--version", "--no-precache", "--complete"];
        string[] valueNames = ["--config", "--home", "--profile", "--set", "--patch", "--runtime", "--game", "--stage", "--jobs", "--timeout", "--output", "--worktree", "--name", "--manifest", "--command-line", "--confirm-path"];
        for (int i = 0; i < args.Length; i++)
        {
            string word = args[i];
            if (word == "--") { TitleArguments.AddRange(args.Skip(i + 1)); break; }
            if (flagNames.Contains(word)) flags.Add(word);
            else if (valueNames.Contains(word))
            {
                if (word == "--command-line")
                {
                    if (++i == args.Length) throw new ArgumentException("--command-line needs a value.");
                    values.Add(new(word, args[i])); continue;
                }
                if (++i == args.Length || args[i] == "--" || flagNames.Contains(args[i]) || valueNames.Contains(args[i]))
                    throw new ArgumentException($"{word} needs a value.");
                values.Add(new(word, args[i]));
            }
            else if (word.StartsWith('-')) throw new ArgumentException($"Unknown option: {word}");
            else Words.Add(word);
        }
    }
    public bool Has(string key) => flags.Contains(key);
    public string? Value(string key) => values.LastOrDefault(p => p.Key == key).Value;
    public List<string> Values(string key) => values.Where(p => p.Key == key).Select(p => p.Value).ToList();
    public TimeSpan Timeout => double.TryParse(Value("--timeout") ?? "15", System.Globalization.CultureInfo.InvariantCulture, out double seconds) && double.IsFinite(seconds) && seconds > 0 && seconds <= 300
        ? TimeSpan.FromSeconds(seconds) : throw new ArgumentException("Timeout must be greater than 0 and at most 300 seconds.");
    public string[] Without(string key) => [.. Words, .. flags, .. values.Where(p => p.Key != key).SelectMany(p => new[] { p.Key, p.Value }), .. TitleArguments.Count > 0 ? new[] { "--" }.Concat(TitleArguments) : []];
}
