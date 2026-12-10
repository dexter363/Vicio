using System.Diagnostics;
using System.IO;
using System.Text;
using System.Text.Json.Nodes;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Windows.Threading;
using Victory.Launcher;

internal static class Program
{
    [STAThread]
    private static int Main(string[] args)
    {
        if (args is ["play", "--help"])
        {
            Console.WriteLine("Fixture runtime supports --precache-library-only.");
            return 0;
        }
        if (args is ["__precache-job-child", var jobMode, var jobRoot]) return PrecacheJobTests.ProduceAsync(jobMode, jobRoot).GetAwaiter().GetResult();
        if (args is ["__pseudoconsole-child", var mode, var directory]) return PseudoConsoleTests.ProduceAsync(mode, directory).GetAwaiter().GetResult();
        if (args.FirstOrDefault() == "play") return Probe(args).GetAwaiter().GetResult();
        if (args.Length == 2 && args[0] == "__run-session")
            return (Environment.GetEnvironmentVariable("VICTORY_TEST_PENDING_OWNER") is { } marker
                ? PendingOwner(args[1], marker) : LauncherCommands.RunBackgroundAsync(args[1])).GetAwaiter().GetResult();
        try
        {
            string root = Path.GetFullPath(args.ElementAtOrDefault(1) ?? "launcher-test-output");
            Directory.CreateDirectory(root);
            if (args.FirstOrDefault() == "--precache-job-tests") { PrecacheJobTests.RunAsync(root).GetAwaiter().GetResult(); return 0; }
            if (args.FirstOrDefault() == "--pseudoconsole-tests") { PseudoConsoleTests.RunAsync(root, args[2]).GetAwaiter().GetResult(); return 0; }
            if (args.FirstOrDefault() == "--final-evidence-tests") { FinalEvidenceTests.RunAsync(root).GetAwaiter().GetResult(); return 0; }
            if (args.FirstOrDefault() == "--final-safety-tests") { FinalSafetyTests.RunAsync(root).GetAwaiter().GetResult(); return 0; }
            if (args.FirstOrDefault() == "--routing-tests") { LauncherRoutingTests.RunAsync(root).GetAwaiter().GetResult(); return 0; }
            if (args.FirstOrDefault() == "--workflow-tests") { LauncherWorkflowTests.RunAsync(root).GetAwaiter().GetResult(); return 0; }
            if (args.FirstOrDefault() == "--baseline-tests") { BaselineRuntimeTests.Run(root, args[2]).GetAwaiter().GetResult(); return 0; }
            if (args.FirstOrDefault() == "--render") { Render(root); return 0; }
            if (args.FirstOrDefault() == "--gui-path-tests") { PatchPathTests.RunGui(root); return 0; }
            if (args.FirstOrDefault() == "--play-console-tests") { PlayConsoleTests.Run(root); return 0; }
            if (args.FirstOrDefault() == "--launcher-ux-tests") { LauncherUxTests.Run(root); return 0; }
            if (args.FirstOrDefault() == "--game-locator-tests") { GameLocatorTests.Run(root); return 0; }
            if (args.FirstOrDefault() == "--gui-prompt-tests") { StartupPromptTests.RunDialog(root); return 0; }
            if (args.FirstOrDefault() == "--render-native-prompts" && args.Length == 3) { StartupPromptTests.RenderNativeDialogs(root, args[2]); return 0; }
            if (args.FirstOrDefault() == "--prompt-tests") { StartupPromptTests.RunAsync(root).GetAwaiter().GetResult(); return 0; }
            Tests(root).GetAwaiter().GetResult(); return 0;
        }
        catch (Exception error) { Console.Error.WriteLine(error); return 1; }
    }
    private static async Task<int> Probe(string[] args)
    {
        string home = Environment.GetEnvironmentVariable("VICTORY_HOME")!;
        Directory.CreateDirectory(home);
        LauncherJson.Write(Path.Combine(home, "probe.json"), new { args, variables = Environment.GetEnvironmentVariables().Cast<System.Collections.DictionaryEntry>().Where(p => p.Key.ToString()!.StartsWith("VICTORY_")).ToDictionary(p => p.Key.ToString()!, p => p.Value!.ToString()) });
        Console.WriteLine("probe start " + string.Join(" ", args));
        if (Environment.GetEnvironmentVariable("VICTORY_TEST_STARTUP_PROMPT") is { } prompt)
            return await StartupPromptTests.ProduceAsync(prompt, home, args);
        if (args.Contains("--precache-only")) { Console.WriteLine("shaders: 2 prepared, 0 failed; pipelines: 3 prepared, 0 failed"); return 0; }
        string? control = Environment.GetEnvironmentVariable("VICTORY_CONTROL_DIR"), token = Environment.GetEnvironmentVariable("VICTORY_CONTROL_TOKEN");
        string header = $"schema=1\npid={Environment.ProcessId}\ntoken={token}\n";
        if (control is not null)
        {
            Directory.CreateDirectory(control);
            LauncherJson.AtomicText(Path.Combine(control, "capabilities.txt"), header + "live=VICTORY_FPS_LINE\n");
        }
        int duration = int.Parse(Environment.GetEnvironmentVariable("VICTORY_TEST_DURATION_MS") ?? "50");
        string last = "";
        var until = DateTime.UtcNow.AddMilliseconds(duration);
        while (DateTime.UtcNow < until)
        {
            if (control is not null && Environment.GetEnvironmentVariable("VICTORY_TEST_NO_PRESENT") != "1")
            {
                var request = SessionStore.ReadFields(Path.Combine(control, "request.txt"));
                if (request.TryGetValue("id", out var ids) && ids[0] != last && SessionStore.Match(request, "token", token!))
                {
                    last = ids[0];
                    string effective = string.Concat(request.Where(p => p.Key.StartsWith("set:")).Select(p => $"effective:{p.Key[4..]}={p.Value[0]}\n"));
                    LauncherJson.AtomicText(Path.Combine(control, "receipt.txt"), header + $"id={last}\nstatus=applied\n" + effective);
                }
            }
            await Task.Delay(20);
        }
        return int.Parse(Environment.GetEnvironmentVariable("VICTORY_TEST_EXIT") ?? "0");
    }
    private static async Task Tests(string root)
    {
        int count = 0;
        void Check(bool condition, string message) { if (!condition) throw new Exception(message); Console.WriteLine("PASS " + message); count++; }
        string folder = Path.Combine(root, "game folder"); Directory.CreateDirectory(folder);
        string configuration = Path.Combine(folder, "victory.launcher.json");
        var commands = new LauncherCommands(configuration);
        var text = new StringBuilder();
        async Task<int> Run(params string[] args) { text.Clear(); return await commands.ExecuteAsync(args, line => { lock (text) text.AppendLine(line); }, CancellationToken.None); }
        Check(await Run("config", "show") == 0 && !File.Exists(configuration), "reading defaults does not create configuration");
        Check(await Run("--version") == 0 && text.ToString().Contains("Vicio"), "version reports product branding");
        Check(await Run("config", "init") == 0, "create optional side-by-side configuration");
        Check(await Run("config", "init") != 0, "existing configuration is preserved");
        Check(await Run("profile", "save", "Experiment") == 0, "copy a profile");
        Check(await Run("settings", "set", "VICTORY_TEST_VALUE=space \"quotes\" trailing\\", "--profile", "Experiment") == 0, "save literal setting value");
        Check(await Run("launch", "--profile", "Experiment", "--set", "VICTORY_TEST_VALUE=override", "--dry-run") == 0, "resolve launch without requiring game files");
        var plan = JsonNode.Parse(text.ToString())!;
        Check(plan["game"]!.GetValue<string>() == Path.Combine(folder, "game_scarlett_master.exe"), "game discovery uses configuration directory");
        Check(plan["variables"]!["VICTORY_TEST_VALUE"]!.GetValue<string>() == "override", "CLI variables override profile");
        Check(await Run("settings", "set", "VICTORY_BAD=one\ntwo") != 0, "reject protocol line injection");
        Check(await Run("profile", "delete", "Default") != 0, "preserve default profile");
        Check(await Run("settings", "set", "VICTORY_CONTROL_TOKEN=wrong") != 0, "session identity cannot be overridden");
        var config = LauncherJson.Read<LauncherConfiguration>(configuration);
        config.Runtime = Environment.ProcessPath!; config.Game = "game_scarlett_master.exe"; config.Home = Path.Combine(root, "home");
        // LauncherTests is the child runtime stand-in; LauncherCommands only refuses the launcher itself.
        File.WriteAllText(Path.Combine(folder, config.Game), "fixture");
        LauncherJson.Write(configuration, config);
        Check(await Run("precache", "--jobs", "257") != 0, "reject invalid worker count");
        Check(await Run("launch", "--unknown") != 0, "reject unknown CLI option");
        // Exercise actual published CLI in test-launcher.ps1 for process ownership;
        // in-process tests intentionally share Environment.ProcessPath with this probe.
        var patchFolder = Path.Combine(root, "bad-patch"); Directory.CreateDirectory(patchFolder);
        File.WriteAllText(Path.Combine(patchFolder, "image.dll"), "fixture");
        LauncherJson.Write(Path.Combine(patchFolder, "manifest.json"), new PatchManifest { Id = "bad", Kind = "image", BaseIdentity = "0123456789abcdef", RuntimeSha256 = new string('a', 64), Image = "image.dll", ImageSha256 = new string('0', 64) });
        Check(await Run("patch", "enable", patchFolder) != 0, "reject corrupted imported image before native loading");
        string badConfig = Path.Combine(root, "bad.json"); File.WriteAllText(badConfig, "{\"schema\":999}");
        Check(await Run("config", "show", "--config", badConfig) != 0, "reject unsupported configuration schema");
        var checkedWork = OperationProgress.ParsePrecache("Shaders: 120 attempted, 116 checked, 90 cached, 21 translated, 5 refused, 4 non-program, 1.2 s");
        Check(checkedWork is { Stage: "shaders", Completed: 116, Total: null, Refused: 5 },
            "shader progress distinguishes checked inputs and refusals without inventing a total");
        Check(OperationProgress.ParsePrecache("Indexing pipeline books...") is { Stage: "indexing", Total: null },
            "book indexing shows an indeterminate preparation stage");
        Check(OperationProgress.ParsePrecache("116 shaders in the cache, 5 do not translate, 2 s") is { Refused: 5 } &&
            OperationProgress.ParsePrecache("116 shaders in the cache, 2 s") is { Refused: 0 },
            "existing runtime shader summaries remain compatible");
        Check(OperationProgress.ParsePrecache("43 of 100, 2 s") is { Stage: "pipelines", Completed: 43, Total: 100 } &&
            OperationProgress.ParsePrecache("43 of 100 in the library, 2 s") is { Stage: "library", Completed: 43, Total: 100 },
            "full and library progress retain actual pipeline totals");
        Check(OperationProgress.ParsePrecache("120 attempted in 8 s (100 made, 18 have no host pipeline, 2 ended their process); ms each: median 1.0") is { Refused: 20 } &&
            OperationProgress.ParsePrecache("100 of 120 in the pipeline library in 8 s") is { Refused: 20 },
            "full and library completion report unavailable pipelines instead of claiming all were made");
        var routed = new List<string>();
        var observed = new List<LauncherProgress>();
        var cliProgress = OperationProgress.RoutePrecache(routed.Add, null, observed.Add);
        const string shaderLine = "Shaders: 120 attempted, 116 checked, 90 cached, 21 translated, 5 refused, 4 non-program, 1.2 s";
        cliProgress(shaderLine);
        cliProgress("converter shader.dxil v1: fixture refusal");
        Check(routed.SequenceEqual(new[] { shaderLine, "converter shader.dxil v1: fixture refusal" }) && observed.Count == 1,
            "CLI retains progress and diagnostics while observing refusal counts");
        routed.Clear(); observed.Clear();
        var modalProgress = OperationProgress.RoutePrecache(routed.Add, observed.Add);
        modalProgress(shaderLine);
        modalProgress("converter shader.dxil v1: fixture refusal");
        Check(routed.SequenceEqual(new[] { "converter shader.dxil v1: fixture refusal" }) && observed.Count == 1,
            "GUI routes shader counters to its modal while keeping real failures in the console");
        const string pipelineSummary = "120 attempted in 8 s (100 made, 18 have no host pipeline, 2 ended their process); ms each: median 1.0";
        routed.Clear(); observed.Clear();
        modalProgress(pipelineSummary);
        Check(routed.SequenceEqual(new[] { pipelineSummary }) && observed.Single().Refused == 20,
            "GUI preserves final pipeline diagnostics in its console while updating progress");
        await PatchPathTests.Run(root);
        await LifecycleTests(root, Check);
        LauncherJson.Write(Path.Combine(root, "result.json"), new { passed = count, kind = "offline command service checks", realGame = false });
        Console.WriteLine($"PASS {count} offline command checks");
    }
    private sealed record PendingIdentity(int Owner, int Runtime);

    private static async Task<int> PendingOwner(string recordPath, string marker)
    {
        var record = LauncherJson.Read<SessionRecord>(recordPath);
        var start = record.Specification.PlayStartInfo(record.Environment, [], includeTitleArguments: true);
        // Start a real synthetic child and withhold readiness.
        using var child = Process.Start(start) ?? throw new Exception("Pending fixture runtime did not start.");
        LauncherJson.Write(marker, new PendingIdentity(Environment.ProcessId, child.Id));
        await child.WaitForExitAsync();
        return child.ExitCode;
    }

    private static async Task LifecycleTests(string root, Action<bool, string> check)
    {
        // The copy loads the same fixture assembly and can be launched by the command service.
        string source = Environment.ProcessPath!;
        string probe = Path.Combine(Path.GetDirectoryName(source)!, $"LauncherTests.Child.{Guid.NewGuid():N}.exe");
        File.Copy(source, probe);
        string game = Path.Combine(root, "lifecycle-game.exe");
        File.WriteAllText(game, "synthetic");
        try
        {
            LaunchSpecification Plan(string name) => new()
            {
                Runtime = probe, Game = game, Profile = "Default", Home = Path.Combine(root, name),
                Config = Path.Combine(root, name + ".json"), Variables = new(StringComparer.Ordinal)
                {
                    ["VICTORY_TEST_DURATION_MS"] = "15000",
                    ["VICTORY_TEST_NO_PRESENT"] = "1"
                }
            };
            void WriteConfig(LaunchSpecification plan)
            {
                var config = new LauncherConfiguration { Game = plan.Game, Runtime = plan.Runtime, Home = plan.Home };
                config.Profiles["Default"].Variables = new(plan.Variables, StringComparer.Ordinal);
                config.Profiles["Default"].PrecacheBeforeLaunch = false;
                LauncherJson.Write(plan.Config, config);
            }

            var failedPlan = Plan("startup-fault");
            var failedStore = new SessionStore(Path.Combine(failedPlan.Home, "launcher"));
            var failed = failedStore.Create("play", failedPlan);
            Directory.CreateDirectory(Path.Combine(failedStore.Root, "current.json"));
            bool caught = false;
            try
            {
                await OwnedProcess.RunAsync(failedPlan.PlayStartInfo(failedPlan.Variables, [], true), failed,
                    failedStore, _ => { }, CancellationToken.None, true);
            }
            catch (Exception error) when (error is IOException or UnauthorizedAccessException) { caught = true; }
            try
            {
                var saved = LauncherJson.Read<SessionRecord>(Path.Combine(failed.Directory, "run.json"));
                check(caught && saved.Pid > 0 && saved.FinishedUtc.HasValue && saved.ExitCode.HasValue &&
                    !SessionStore.IsRunning(saved), "startup metadata failure reaps the started child and records exit");
            }
            finally
            {
                if (SessionStore.IsRunning(failed))
                {
                    using var child = Process.GetProcessById(failed.Pid);
                    child.Kill(true);
                    await child.WaitForExitAsync();
                }
            }

            var racePlan = Plan("receipt-race");
            var raceStore = new SessionStore(Path.Combine(racePlan.Home, "launcher"));
            var running = raceStore.Create("play", racePlan);
            running.Token = Guid.NewGuid().ToString("N");
            running.Control = Path.Combine(running.Directory, "control");
            raceStore.InitializeControl(running);
            var runtimeVariables = new SortedDictionary<string, string>(racePlan.Variables, StringComparer.Ordinal)
            {
                ["VICTORY_CONTROL_DIR"] = running.Control, ["VICTORY_CONTROL_TOKEN"] = running.Token
            };
            using (var cancelChild = new CancellationTokenSource())
            {
                var ready = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
                var owned = OwnedProcess.RunAsync(racePlan.PlayStartInfo(runtimeVariables, [], true), running, raceStore,
                    _ => { }, cancelChild.Token, true, () => { ready.SetResult(); return Task.CompletedTask; });
                try
                {
                    await ready.Task.WaitAsync(TimeSpan.FromSeconds(5));
                    var stale = raceStore.Current()!;
                    string id = Guid.NewGuid().ToString("N");
                    string request = $"schema=1\nid={id}\ntoken={running.Token}\nset:VICTORY_FPS_LINE=0\n";
                    var acknowledgement = raceStore.RequestAsync(stale, "request.txt", "receipt.txt", id, request,
                        TimeSpan.FromSeconds(5), CancellationToken.None);

                    // Reproduce the writer ordering without relying on process-exit timing.
                    var finished = raceStore.Current()!;
                    finished.FinishedUtc = DateTime.UtcNow;
                    finished.ExitCode = 7;
                    finished.Cleanup = "Finalized by owner fixture.";
                    raceStore.Save(finished);
                    string runPath = Path.Combine(running.Directory, "run.json");
                    string indexPath = Path.Combine(running.Directory, "index.html");
                    string finalJson = LauncherJson.ReadText(runPath), finalIndex = LauncherJson.ReadText(indexPath);
                    LauncherJson.AtomicText(Path.Combine(running.Control, "receipt.txt"),
                        $"schema=1\npid={running.Pid}\ntoken={running.Token}\nid={id}\nstatus=applied\neffective:VICTORY_FPS_LINE=0\n");
                    await acknowledgement;
                    string archive = "receipt.txt." + id;
                    check(LauncherJson.ReadText(runPath) == finalJson && LauncherJson.ReadText(indexPath) == finalIndex &&
                        File.Exists(Path.Combine(running.Directory, archive)) &&
                        LauncherJson.ReadText(Path.Combine(running.Control, "history.html")).Contains(archive),
                        "control receipt archives independently of the finalized run record and index");

                    var lateId = Guid.NewGuid().ToString("N");
                    string lateRequest = $"schema=1\nid={lateId}\ntoken={running.Token}\nset:VICTORY_FPS_LINE=1\n";
                    bool observedPending = false;
                    try
                    {
                        await raceStore.RequestAsync(stale, "request.txt", "receipt.txt", lateId, lateRequest,
                            TimeSpan.FromMilliseconds(50), CancellationToken.None);
                    }
                    catch (PendingRequestException) { observedPending = true; }
                    string lateReceipt = $"schema=1\npid={running.Pid}\ntoken={running.Token}\nid={lateId}\nstatus=applied\neffective:VICTORY_FPS_LINE=1\n";
                    LauncherJson.AtomicText(Path.Combine(running.Control, "receipt.txt"), lateReceipt);

                    string nextId = Guid.NewGuid().ToString("N");
                    string nextRequest = $"schema=1\nid={nextId}\ntoken={running.Token}\nset:VICTORY_FPS_LINE=0\n";
                    var next = raceStore.RequestAsync(stale, "request.txt", "receipt.txt", nextId, nextRequest,
                        TimeSpan.FromMilliseconds(50), CancellationToken.None);
                    LauncherJson.AtomicText(Path.Combine(running.Control, "receipt.txt"),
                        $"schema=1\npid={running.Pid}\ntoken={running.Token}\nid={nextId}\nstatus=applied\neffective:VICTORY_FPS_LINE=0\n");
                    await next;
                    check(observedPending && LauncherJson.ReadText(Path.Combine(running.Directory, "request.txt." + lateId)) == lateRequest &&
                        LauncherJson.ReadText(Path.Combine(running.Directory, "receipt.txt." + lateId)) == lateReceipt &&
                        LauncherJson.ReadText(Path.Combine(running.Control, "history.html")).Contains("receipt.txt." + lateId) &&
                        LauncherJson.ReadText(runPath) == finalJson && LauncherJson.ReadText(indexPath) == finalIndex,
                        "late acknowledgement archived before replacing request and short-timeout receipt observed");
                }
                finally
                {
                    await cancelChild.CancelAsync();
                    try { await owned; }
                    catch (OperationCanceledException) { }
                }
            }

            var pending = Plan("before-handoff");
            WriteConfig(pending);
            string marker = Path.Combine(root, "pending-owner.json");
            string flag = "VICTORY_TEST_PENDING_OWNER";
            string? prior = Environment.GetEnvironmentVariable(flag);
            Environment.SetEnvironmentVariable(flag, marker);
            using (var cancelStartup = new CancellationTokenSource())
            {
                try
                {
                    var launch = new LauncherCommands(pending.Config).ExecuteAsync(["launch"], _ => { }, cancelStartup.Token);
                    using var markerDeadline = new CancellationTokenSource(TimeSpan.FromSeconds(7));
                    while (!File.Exists(marker)) await Task.Delay(25, markerDeadline.Token);
                    var ids = LauncherJson.Read<PendingIdentity>(marker);
                    using var supervisor = Process.GetProcessById(ids.Owner);
                    using var child = Process.GetProcessById(ids.Runtime);
                    _ = supervisor.SafeHandle;
                    _ = child.SafeHandle;
                    try
                    {
                        await cancelStartup.CancelAsync();
                        int code = await launch.WaitAsync(TimeSpan.FromSeconds(8));
                        check(code == 130 && supervisor.WaitForExit(1000) && child.WaitForExit(1000),
                            "cancelling before detached acknowledgement stops the pending supervisor and runtime");
                    }
                    finally
                    {
                        if (!supervisor.HasExited) supervisor.Kill(true);
                        if (!child.HasExited) child.Kill(true);
                        await supervisor.WaitForExitAsync();
                        await child.WaitForExitAsync();
                    }
                }
                finally
                {
                    await cancelStartup.CancelAsync();
                    Environment.SetEnvironmentVariable(flag, prior);
                }
            }

            var transferred = Plan("after-handoff");
            WriteConfig(transferred);
            var detached = new LauncherCommands(transferred.Config);
            var transferredStore = new SessionStore(Path.Combine(transferred.Home, "launcher"));
            using var lateCancel = new CancellationTokenSource();
            var text = new StringBuilder();
            try
            {
                int code = await detached.ExecuteAsync(["launch"], line => { text.AppendLine(line); lateCancel.Cancel(); }, lateCancel.Token);
                if (code != 0) throw new Exception("Detached launch failed: " + text.ToString().Trim());
                check(lateCancel.IsCancellationRequested && transferredStore.Current() is { } current &&
                    SessionStore.IsRunning(current), "cancelling after detached acknowledgement preserves the new owner");
            }
            finally
            {
                if (transferredStore.Current() is { } record && SessionStore.IsRunning(record))
                {
                    await transferredStore.StopAsync(CancellationToken.None);
                    using var finalizedDeadline = new CancellationTokenSource(TimeSpan.FromSeconds(5));
                    while (transferredStore.Current()?.FinishedUtc is null) await Task.Delay(25, finalizedDeadline.Token);
                }
            }
        }
        finally { File.Delete(probe); }
    }

    private static void Render(string root)
    {
        var app = new Application { ShutdownMode = ShutdownMode.OnExplicitShutdown };
        string config = Path.Combine(root, "victory.launcher.json");
        LauncherJson.Write(config, new LauncherConfiguration());
        var window = new LauncherWindow(new LauncherCommands(config));
        window.Show();
        foreach (var size in new[] { (Width: 1110d, Height: 800d), (Width: 760d, Height: 620d) })
        {
            window.Width = size.Width; window.Height = size.Height;
            foreach (string page in new[] { "Play", "Precache", "Variables", "Patches", "Plugins", "Runs", "Saves", "Settings" })
            {
                window.Navigate(page);
                var frame = new DispatcherFrame();
                var timer = new DispatcherTimer(DispatcherPriority.ApplicationIdle) { Interval = TimeSpan.FromMilliseconds(600) };
                timer.Tick += (_, _) => { timer.Stop(); frame.Continue = false; };
                timer.Start(); Dispatcher.PushFrame(frame); window.UpdateLayout();
                var bitmap = new RenderTargetBitmap((int)window.ActualWidth, (int)window.ActualHeight, 96, 96, PixelFormats.Pbgra32);
                bitmap.Render(window);
                var encoder = new PngBitmapEncoder(); encoder.Frames.Add(BitmapFrame.Create(bitmap));
                string path = Path.Combine(root, $"{page}-{(int)size.Width}.png");
                using var output = File.Create(path); encoder.Save(output); Console.WriteLine(path);
            }
        }
        window.Close(); app.Shutdown();
    }
}
