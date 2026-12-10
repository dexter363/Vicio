using System.IO;
using System.Text;
using System.Reflection;
using Victory.Launcher;

internal static class BaselineRuntimeTests
{
    internal static async Task Run(string root, string runtime)
    {
        runtime = Path.GetFullPath(runtime);
        int count = 0;
        void Check(bool condition, string message) { if (!condition) throw new Exception(message); Console.WriteLine("PASS " + message); count++; }
        Check(LauncherJson.Hash(runtime) == "71b3380f9755219da35aca3043d4b1b0e0fdb15f799c26219c9b2e730c33f151", "test uses the real exact baseline executable");
        string game = Path.Combine(root, "game_scarlett_master.exe");
        File.WriteAllText(game, "fixture; game is never executed");
        var plan = new LaunchSpecification { Runtime = runtime, Game = game, Home = root };
        var start = plan.PlayStartInfo(new Dictionary<string, string> { ["VICTORY_NATIVE_INPUT_ENABLE"] = "1" }, [], true);
        Check(!start.ArgumentList.Contains("--launcher-prompts"), "baseline receives no unsupported consent flag");
        Check(!start.Environment.ContainsKey("VICTORY_LAUNCHER_PROMPTS"), "baseline receives no unsupported consent environment");
        Check(start.RedirectStandardInput && start.RedirectStandardOutput && start.RedirectStandardError, "baseline retains owned redirected streams");
        Check(start.ArgumentList.Contains("VICTORY_NATIVE_INPUT_ENABLE=1"), "baseline receives native input override through canonical --set");
        string modern = Path.Combine(root, "modern.exe");
        File.WriteAllText(modern, "a different binary must require managed startup consent");
        plan.Runtime = modern;
        start = plan.PlayStartInfo(new Dictionary<string, string>(), [], true);
        Check(start.ArgumentList.Contains("--launcher-prompts") && start.Environment["VICTORY_LAUNCHER_PROMPTS"] == "stdio", "other runtimes retain mandatory structured consent");
        string config = Path.Combine(root, "victory.launcher.json");
        var data = new LauncherConfiguration { Runtime = runtime, Game = game, Home = Path.Combine(root, "home") };
        LauncherJson.Write(config, data);
        var commands = new LauncherCommands(config);
        var text = new StringBuilder();
        async Task<int> Run(params string[] args) { text.Clear(); return await commands.ExecuteAsync(args, line => text.AppendLine(line), CancellationToken.None); }
        Check(await Run("precache") == 1 && text.ToString().Contains("71B3380F baseline"), "baseline standalone precache fails clearly before starting a process");
        plan.Runtime = runtime; plan.PrecacheBeforeLaunch = true; plan.FullPrecache = true;
        Check(plan.PlayStartInfo(plan.Variables, [], true).ArgumentList.Contains("--preload"), "baseline explicit full launch preparation uses its supported preload flag");
        plan.FullPrecache = false;
        Check(!plan.PlayStartInfo(plan.Variables, [], true).ArgumentList.Contains("--preload"), "baseline normal automatic mode does not force full historical warming");
        Check(await Run("launch", "--patch", Path.Combine(root, "missing-patch")) == 1 && text.ToString().Contains("71B3380F baseline"), "baseline patch selection fails before resolution or process start");
        Check(!Directory.Exists(Path.Combine(data.Home, "launcher", "runs")), "rejected operations create no child or run record");
        string prepared = Path.Combine(root, "preflight");
        Directory.CreateDirectory(Path.Combine(prepared, "D3D12"));
        string fakeRuntime = Path.Combine(prepared, "victory.exe");
        File.WriteAllText(fakeRuntime, "preflight-only fixture; never executed");
        File.WriteAllText(Path.Combine(prepared, "D3D12", "D3D12Core.dll"), "fixture suppresses hardware preflight; never loaded");
        string home = Path.Combine(prepared, "home");
        Directory.CreateDirectory(home);
        string menu = Path.Combine(home, "victory-settings.txt");
        const string saved = "VICTORY_MENU_DLSS=off\nVICTORY_MFG_UNLOCKER=1\n";
        File.WriteAllText(menu, saved);
        string refusal = Path.Combine(home, "mfg-unlocker", "download-declined");
        var prepare = typeof(LauncherCommands).Assembly.GetType("Victory.Launcher.BaselineRuntime")!
            .GetMethod("PrepareAsync", BindingFlags.Static | BindingFlags.NonPublic)!;
        int requests = 0;
        async Task<LaunchSpecification> Prepare(Func<StartupPrompt, CancellationToken, Task<StartupPromptChoice>>? prompt)
        {
            var next = new LaunchSpecification { Runtime = fakeRuntime, Game = game, Home = home };
            await (Task)prepare.Invoke(null, [next, new SessionStore(Path.Combine(home, "launcher")),
                (Action<string>)(_ => { }), CancellationToken.None, prompt, null])!;
            return next;
        }
        Task<StartupPromptChoice> DeclineRemember(StartupPrompt request, CancellationToken token)
        {
            requests++;
            Check(request.Kind == "mfg-unlocker", "MFG refusal is requested for the correct SDK");
            return Task.FromResult(new StartupPromptChoice(StartupDecision.Decline, true));
        }
        var first = await Prepare(DeclineRemember);
        Check(File.Exists(refusal) && first.Variables["VICTORY_MFG_UNLOCKER"] == "0", "remembered MFG skip persists and disables the current launch");
        var repeated = await Prepare(DeclineRemember);
        Check(requests == 1 && repeated.Variables["VICTORY_MFG_UNLOCKER"] == "0", "fresh repeated launch honors remembered MFG skip without another prompt");
        Check(File.ReadAllText(menu) == saved, "repeated skips preserve saved settings byte for byte");
        File.Delete(refusal);
        bool canceled = false;
        try { await Prepare((_, _) => Task.FromResult(new StartupPromptChoice(StartupDecision.Cancel, true))); }
        catch (OperationCanceledException) { canceled = true; }
        Check(canceled && !File.Exists(refusal), "cancel stops baseline preflight without persisting a refusal");
        var unattended = await Prepare(null);
        Check(unattended.Variables["VICTORY_MFG_UNLOCKER"] == "0" && !File.Exists(refusal), "unattended baseline MFG skip neither blocks nor persists");
        Console.WriteLine($"{count} baseline checks passed");
    }
}
