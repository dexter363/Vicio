using System.Security.Cryptography;
using System.Text.Json;
using System.Text.Json.Serialization;
using System.Text.RegularExpressions;

namespace Victory.Launcher;

public sealed class LauncherConfiguration
{
    public int Schema { get; set; } = 1;
    public string Runtime { get; set; } = "victory.exe";
    public string Game { get; set; } = "game_scarlett_master.exe";
    public string Home { get; set; } = "";
    public string Repository { get; set; } = "";
    public string BaseBuild { get; set; } = "";
    public string DefaultProfile { get; set; } = "Default";
    public string SettingsXml { get; set; } = "";
    public string SavesDirectory { get; set; } = "";
    public Dictionary<string, bool> PluginStates { get; set; } = new(StringComparer.OrdinalIgnoreCase);
    public Dictionary<string, LauncherProfile> Profiles { get; set; } = new(StringComparer.OrdinalIgnoreCase)
    {
        ["Default"] = new()
    };
}

public sealed class LauncherProfile
{
    public string Console { get; set; } = "series-x";
    public bool PrecacheBeforeLaunch { get; set; } = true;
    public string? GameCommandLine { get; set; }
    public Dictionary<string, string> Variables { get; set; } = new(StringComparer.Ordinal);
    public List<string> Patches { get; set; } = [];
    public List<string> Arguments { get; set; } = [];
    public List<string> RuntimeArguments { get; set; } = [];
}

public static class LauncherJson
{
    public static readonly JsonSerializerOptions Options = new()
    {
        PropertyNamingPolicy = JsonNamingPolicy.CamelCase,
        WriteIndented = true,
        UnmappedMemberHandling = JsonUnmappedMemberHandling.Disallow
    };

    public static T Read<T>(string path) => JsonSerializer.Deserialize<T>(ReadText(path), Options)
        ?? throw new InvalidDataException($"Empty JSON document: {path}");

    public static string ReadText(string path)
    {
        using var input = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete);
        using var reader = new StreamReader(input, System.Text.Encoding.UTF8, true);
        return reader.ReadToEnd();
    }

    public static string Text<T>(T value) => JsonSerializer.Serialize(value, Options);

    public static void Write<T>(string path, T value) => AtomicText(path, Text(value));

    public static void AtomicText(string path, string text)
    {
        Directory.CreateDirectory(Path.GetDirectoryName(Path.GetFullPath(path))!);
        string temp = path + "." + Guid.NewGuid().ToString("N") + ".tmp";
        try { File.WriteAllText(temp, text, new System.Text.UTF8Encoding(false)); File.Move(temp, path, true); }
        finally { if (File.Exists(temp)) File.Delete(temp); }
    }

    public static string Hash(string path)
    {
        using var input = File.OpenRead(path);
        return Convert.ToHexStringLower(SHA256.HashData(input));
    }

    public static string Fingerprint<T>(T value) => Convert.ToHexStringLower(SHA256.HashData(System.Text.Encoding.UTF8.GetBytes(Text(value))));
}

public sealed class ConfigurationStore(string path)
{
    public string PathName { get; } = Path.GetFullPath(path);
    public string DirectoryName => Path.GetDirectoryName(PathName)!;
    public string Resolve(string path) => Path.GetFullPath(path, DirectoryName);
    public LauncherConfiguration Load()
    {
        var value = File.Exists(PathName) ? LauncherJson.Read<LauncherConfiguration>(PathName) : new();
        if (value.Schema != 1) throw new InvalidDataException("Unsupported launcher configuration schema.");
        if (value.Profiles is null || value.Profiles.Count == 0) throw new InvalidDataException("At least one profile is required.");
        value.Profiles = new(value.Profiles, StringComparer.OrdinalIgnoreCase);
        if (value.PluginStates is null) throw new InvalidDataException("Null plugin states.");
        value.PluginStates = new(value.PluginStates, StringComparer.OrdinalIgnoreCase);
        if (!value.Profiles.ContainsKey(value.DefaultProfile)) throw new InvalidDataException("defaultProfile names a missing profile.");
        foreach (var (name, profile) in value.Profiles)
        {
            if (string.IsNullOrWhiteSpace(name) || profile is null) throw new InvalidDataException("Invalid profile.");
            if (profile.Console is not ("series-x" or "series-s")) throw new InvalidDataException($"Invalid console in {name}.");
            if (profile.Variables is null || profile.Patches is null || profile.Arguments is null || profile.RuntimeArguments is null) throw new InvalidDataException($"Null profile field in {name}.");
            ValidateRuntimeArguments(profile.RuntimeArguments);
            if (profile.GameCommandLine?.IndexOfAny(['\r', '\n', '\0']) >= 0) throw new InvalidDataException("Game command line must be one line.");
            foreach (var (key, item) in profile.Variables) ValidateVariable(key, item);
        }
        if (string.IsNullOrWhiteSpace(value.Runtime) || string.IsNullOrWhiteSpace(value.Game)) throw new InvalidDataException("Runtime and game paths cannot be empty.");
        return value;
    }

    public void Save(LauncherConfiguration value) => LauncherJson.Write(PathName, value);
    public FileStream AcquireEdit()
    {
        Directory.CreateDirectory(DirectoryName);
        return new FileStream(PathName + ".lock", FileMode.OpenOrCreate, FileAccess.ReadWrite, FileShare.None, 1, FileOptions.DeleteOnClose);
    }

    public static void ValidateVariable(string name, string value)
    {
        if (!Regex.IsMatch(name, "^VICTORY_[A-Z0-9_]+$") || value is null || value.IndexOfAny(['\r', '\n', '\0']) >= 0)
            throw new InvalidDataException("Expected VICTORY_NAME=value without line breaks.");
        if (name is "VICTORY_HOME" or "VICTORY_CONTROL_DIR" or "VICTORY_CONTROL_TOKEN" or "VICTORY_HOT_DLL" or
            "VICTORY_PATCH_REQUEST" or "VICTORY_PATCH_RECEIPT" or "VICTORY_LAUNCHER_RESTART" or "VICTORY_LAUNCHER_SESSION" or
            StartupPrompts.EnvironmentName)
            throw new InvalidDataException($"{name} is managed by the launcher.");
    }

    public static void ValidateRuntimeArguments(List<string> arguments)
    {
        string[] values = ["--res", "--dlss", "--framegen", "--fg-type", "--fps"];
        var seen = new HashSet<string>(StringComparer.Ordinal);
        for (int i = 0; i < arguments.Count; i++)
        {
            string option = arguments[i];
            if (!seen.Add(option)) throw new InvalidDataException("Duplicate runtime option: " + option);
            if (option == "--no-framegen-ready") continue;
            if (!values.Contains(option) || ++i >= arguments.Count || arguments[i].StartsWith('-')) throw new InvalidDataException("Unsupported or incomplete runtime option: " + option);
        }
    }
}
