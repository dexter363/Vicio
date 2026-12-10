using System.Globalization;

namespace Victory.Launcher;

public sealed partial class LauncherCommands
{
    public string HomeDirectory => ResolveHome(store.Load());
    private string ResolveHome(LauncherConfiguration config) => homeOverride ?? (string.IsNullOrWhiteSpace(config.Home)
        ? Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "victory") : store.Resolve(config.Home));
    private static LauncherProfile Selected(LauncherConfiguration config, string? profile) =>
        config.Profiles.TryGetValue(profile ?? config.DefaultProfile, out var selected) ? selected : throw new ArgumentException("No such profile.");
    private SessionStore Sessions() => new(Path.Combine(HomeDirectory, "launcher"));
    public SessionOverview ReadSessionStatus()
    {
        var sessions = Sessions();
        var record = sessions.Current();
        bool running = record is not null && SessionStore.IsRunning(record);
        bool busy = false;
        string guard = Path.Combine(sessions.Root, "run.lock");
        if (File.Exists(guard))
        {
            try { using var check = new FileStream(guard, FileMode.Open, FileAccess.Read, FileShare.None); }
            catch (IOException) { busy = true; }
        }
        var live = sessions.Capabilities().GetValueOrDefault("live", []);
        return new(running, busy, running ? "Game running" : busy ? "Preparation in progress" : "Ready",
            running ? record!.Specification.Runtime : store.Resolve(store.Load().Runtime), live);
    }
    public IReadOnlyList<GraphicsOption> ReadGraphicsOptions() => GraphicsOptions.All;
    public IReadOnlyDictionary<string, string> ReadGraphicsSettings(string? profile = null)
    {
        var config = store.Load();
        var selected = Selected(config, profile);
        var values = GraphicsOptions.All.ToDictionary(option => option.Key, option => option.Choices.FirstOrDefault()?.Value ?? "", StringComparer.Ordinal);
        values["VICTORY_MENU_CONSOLE"] = selected.Console;
        var argumentKeys = new Dictionary<string, string>(StringComparer.Ordinal)
        {
            ["--dlss"] = "VICTORY_MENU_DLSS", ["--res"] = "VICTORY_MENU_RES", ["--fps"] = "VICTORY_MENU_FPS",
            ["--fg-type"] = "VICTORY_MENU_FG_TYPE", ["--framegen"] = "VICTORY_MENU_FRAMEGEN"
        };
        for (int i = 0; i < selected.RuntimeArguments.Count; i++)
        {
            string argument = selected.RuntimeArguments[i];
            if (argument == "--series-s") values["VICTORY_MENU_CONSOLE"] = "series-s";
            else if (argumentKeys.TryGetValue(argument.Split('=', 2)[0], out string? key))
            {
                string? value = argument.Contains('=') ? argument.Split('=', 2)[1] :
                    i + 1 < selected.RuntimeArguments.Count ? selected.RuntimeArguments[++i] : null;
                if (value is not null) values[key] = value;
            }
        }
        string file = Path.Combine(ResolveHome(config), "victory-settings.txt");
        if (File.Exists(file))
            foreach (string line in File.ReadLines(file))
                if (line.Split('=', 2) is [var key, var value] && values.ContainsKey(key.Trim())) values[key.Trim()] = value.Trim();
        foreach (var (key, value) in selected.Variables)
            if (!key.StartsWith("VICTORY_MENU_", StringComparison.Ordinal) && values.ContainsKey(key)) values[key] = value;
        return values;
    }
    public async Task SaveGraphicsSettingsAsync(IReadOnlyDictionary<string, string> dirtyValues, CancellationToken token, string? profile = null)
    {
        await mutation.WaitAsync(token);
        try
        {
            using var edit = store.AcquireEdit();
            var config = store.Load();
            var selected = Selected(config, profile);
            var definitions = GraphicsOptions.All.ToDictionary(option => option.Key, StringComparer.Ordinal);
            foreach (var (key, value) in dirtyValues)
            {
                ConfigurationStore.ValidateVariable(key, value);
                if (!definitions.TryGetValue(key, out var option)) throw new InvalidDataException("Unknown F1 setting: " + key);
                bool valid = option.Choices.Any(choice => choice.Value == value) || option.Editor == "slider" &&
                    double.TryParse(value, NumberStyles.Float, CultureInfo.InvariantCulture, out double number) && double.IsFinite(number) &&
                    number >= option.Minimum && number <= option.Maximum;
                if (!valid) throw new InvalidDataException("Invalid value for " + option.Name);
            }
            string file = Path.Combine(ResolveHome(config), "victory-settings.txt");
            string before = File.Exists(file) ? File.ReadAllText(file) : "";
            string newline = before.Contains("\r\n", StringComparison.Ordinal) ? "\r\n" : "\n";
            var remaining = new Dictionary<string, string>(dirtyValues, StringComparer.Ordinal);
            var lines = new List<string>();
            foreach (string line in before.Split('\n'))
            {
                string clean = line.TrimEnd('\r');
                if (clean.Split('=', 2) is [var key, _] && dirtyValues.TryGetValue(key.Trim(), out var value))
                {
                    if (remaining.Remove(key.Trim())) lines.Add(key.Trim() + "=" + value);
                }
                else if (clean.Length > 0 || lines.Count > 0) lines.Add(clean);
            }
            while (lines.Count > 0 && lines[^1].Length == 0) lines.RemoveAt(lines.Count - 1);
            lines.AddRange(remaining.Select(pair => pair.Key + "=" + pair.Value));
            token.ThrowIfCancellationRequested();
            LauncherJson.AtomicText(file, string.Join(newline, lines) + newline);
            bool changed = false;
            foreach (string key in dirtyValues.Keys) changed |= selected.Variables.Remove(key);
            if (changed)
            {
                try { store.Save(config); }
                catch { LauncherJson.AtomicText(file, before); throw; }
            }
        }
        finally { mutation.Release(); }
    }
}
