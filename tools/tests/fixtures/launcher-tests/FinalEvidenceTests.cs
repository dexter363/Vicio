using System.IO;
using System.IO.Compression;
using System.Reflection;
using Victory.Launcher;

internal static class FinalEvidenceTests
{
    public static async Task RunAsync(string root)
    {
        root = Path.GetFullPath(root);
        void Check(bool value, string message) { if (!value) throw new Exception(message); Console.WriteLine("PASS " + message); }
        string game = Path.Combine(root, "game"), home = Path.Combine(root, "home"), data = Path.Combine(root, "native-data");
        Directory.CreateDirectory(game); Directory.CreateDirectory(home);
        string title = Path.Combine(game, "game.exe"), configPath = Path.Combine(root, "victory.launcher.json");
        File.WriteAllText(title, "inert fixture");
        File.WriteAllText(Path.Combine(game, "MicrosoftGame.config"), "<Game><TitleId>7952987A</TitleId></Game>");
        File.WriteAllText(Path.Combine(game, "victory.toml"), "[paths]\ndata_dir='" + data + "'\n");
        var config = new LauncherConfiguration { Game = title, Runtime = Path.Combine(root, "runtime.exe"), Home = home };
        File.WriteAllText(config.Runtime, "inert runtime fixture; never executed");
        config.Profiles["Default"].RuntimeArguments = ["--fps", "30", "--framegen", "4", "--dlss", "off", "--res", "4k", "--fg-type", "fsr"];
        config.Profiles["Default"].Variables["VICTORY_DATA_DIR"] = "";
        LauncherJson.Write(configPath, config);
        var commands = new LauncherCommands(configPath);
        var settings = commands.ReadGraphicsSettings();
        Check(settings["VICTORY_MENU_FPS"] == "30" && settings["VICTORY_MENU_FRAMEGEN"] == "4" && settings["VICTORY_MENU_DLSS"] == "off" && settings["VICTORY_MENU_RES"] == "4k" && settings["VICTORY_MENU_FG_TYPE"] == "fsr", "Graphics dialog resolves all supported saved runtime arguments");
        await commands.SaveGraphicsSettingsAsync(new Dictionary<string, string> { ["VICTORY_MENU_FPS"] = "1000", ["VICTORY_MENU_FRAMEGEN"] = "0" }, CancellationToken.None);
        Check(commands.ReadGraphicsSettings()["VICTORY_MENU_FPS"] == "1000" && commands.ReadGraphicsSettings()["VICTORY_MENU_FRAMEGEN"] == "0", "Saved native F1 values override raw runtime arguments");
        var store = new SessionStore(Path.Combine(home, "launcher"));
        var plan = new LaunchSpecification { Config = configPath, Game = title, Runtime = config.Runtime, Home = home, Variables = new(config.Profiles["Default"].Variables) };
        var run = store.Create("play", plan);
        run.Pid = 9876; run.ProcessStartedUtc = DateTime.UtcNow; run.RuntimeSha256 = new string('a', 64);
        var evidence = typeof(LauncherCommands).Assembly.GetType("Victory.Launcher.RunEvidence")!;
        evidence.GetMethod("Start", BindingFlags.Static | BindingFlags.NonPublic)!.Invoke(null, [run]);
        Check(run.NativeDataRoot == Path.Combine(data, "7952987A"), "Run evidence treats an empty data override as absent and retains TOML precedence");
        string captures = Path.Combine(home, "logs", "hitches");
        foreach (var (name, pid, birth) in new[] { ("owned", run.Pid, run.ProcessStartedUtc), ("wrong-pid", 9999, run.ProcessStartedUtc), ("wrong-birth", run.Pid, run.ProcessStartedUtc.AddMinutes(-1)) })
        {
            string folder = Path.Combine(captures, name); Directory.CreateDirectory(Path.Combine(folder, "screenshot"));
            LauncherJson.Write(Path.Combine(folder, "manifest.json"), new { pid, birthUtc = birth.ToString("o"), executable = plan.Runtime, sha256 = run.RuntimeSha256 });
            File.WriteAllText(Path.Combine(folder, "screenshot", "still.png"), "synthetic captured bytes");
            File.WriteAllText(Path.Combine(folder, "threads.json"), "{}");
        }
        evidence.GetMethod("Complete", BindingFlags.Static | BindingFlags.NonPublic)!.Invoke(null, [run]);
        string collected = Path.Combine(run.Directory, "captures");
        Check(File.ReadAllText(Path.Combine(collected, "owned", "screenshot", "still.png")) == "synthetic captured bytes" && File.Exists(Path.Combine(collected, "owned", "threads.json")), "Native F11 screenshot and companion package collected byte-for-byte");
        Check(!Directory.Exists(Path.Combine(collected, "wrong-pid")) && !Directory.Exists(Path.Combine(collected, "wrong-birth")), "Capture collection rejects foreign PID and reused PID birth");
        store.Save(run);
        string zip = Path.Combine(root, "recorded-run.zip");
        await commands.ExportRunAsync(run.Directory, zip, CancellationToken.None);
        using var package = ZipFile.OpenRead(zip);
        Check(package.Entries.Any(item => item.FullName.EndsWith("captures/owned/screenshot/still.png", StringComparison.Ordinal)), "Run ZIP includes collected native screenshot packages");
    }
}