using System.IO;
using System.Text;
using Victory.Launcher;

internal static class LauncherRoutingTests
{
    public static async Task RunAsync(string root)
    {
        string game = Path.Combine(root, "game");
        Directory.CreateDirectory(game);
        File.WriteAllText(Path.Combine(game, "game_scarlett_master.exe"), "fixture");
        File.WriteAllText(Path.Combine(game, "MicrosoftGame.config"), "<Game><TitleId>7952987A</TitleId></Game>");
        string home = Path.Combine(root, "home"), other = Path.Combine(root, "other-home");
        string configPath = Path.Combine(root, "victory.launcher.json");
        var config = new LauncherConfiguration { Game = Path.Combine(game, "game_scarlett_master.exe"), Runtime = Path.Combine(root, "fixture-runtime.exe"), Home = home };
        config.Profiles["Default"].PrecacheBeforeLaunch = false;
        LauncherJson.Write(configPath, config);
        var commands = new LauncherCommands(configPath);
        var output = new StringBuilder();
        async Task<int> Run(params string[] args) { output.Clear(); return await commands.ExecuteAsync(args, line => output.AppendLine(line), CancellationToken.None); }
        void Check(bool value, string message) { if (!value) throw new Exception(message); Console.WriteLine("PASS " + message); }
        Check(await Run("cache", "info", "--home", other) == 0 && output.ToString().Contains(Path.Combine(other, "cache").Replace("\\", "\\\\")), "CLI home override reaches typed path resolver");
        Directory.CreateDirectory(Path.Combine(home, "cache"));
        Directory.CreateDirectory(Path.Combine(other, "cache"));
        string kept = Path.Combine(home, "cache", "keep.bin"), removed = Path.Combine(other, "cache", "remove.bin");
        File.WriteAllText(kept, "keep"); File.WriteAllText(removed, "remove");
        Check(await Run("cache", "clear", "--home", other, "--confirm-path", Path.Combine(other, "cache")) == 0 && File.Exists(kept) && !File.Exists(removed), "CLI cache clear respects its scoped home and preserves default data");
        Check(await Run("graphics", "set", "VICTORY_FPS_LINE=0", "--home", other) == 0 && File.Exists(Path.Combine(other, "victory-settings.txt")) && !File.Exists(Path.Combine(home, "victory-settings.txt")), "CLI F1 settings honor scoped home");
        Check(await Run("profile", "arguments", "Default", "--command-line", "--config") == 0, "literal recognized option can be a saved game command line");
        Check(LauncherJson.Read<LauncherConfiguration>(configPath).Profiles["Default"].GameCommandLine == "--config", "raw game option remains literal data");
        Check(await Run("profile", "arguments", "Default", "--command-line", "") == 0 && LauncherJson.Read<LauncherConfiguration>(configPath).Profiles["Default"].Arguments.Count == 0, "clearing game command line does not revive vector arguments");
    }
}
