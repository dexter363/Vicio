using System.Globalization;
using System.Text.Json;
using System.Text;
using System.Xml.Linq;

namespace Victory.Launcher;

internal static class RunEvidence
{
    // The 71B3380F baseline runtime writes the second name.
    private static readonly string[] NativeLogPrefixes = ["vicio-play-", "victory-nvidia-play-"];

    internal static void Start(SessionRecord record)
    {
        if (record.Kind != "play") return;
        string game = Path.GetDirectoryName(record.Specification.Game)!;
        var profile = new LauncherProfile { Variables = new(record.Specification.Variables, StringComparer.Ordinal) };
        string? configured = record.Specification.Variables.GetValueOrDefault("VICTORY_DATA_DIR");
        string data = !string.IsNullOrEmpty(configured) ? configured :
            LauncherCommands.RuntimeDataPaths(game, profile).GetValueOrDefault("data_dir", Path.Combine(record.Specification.Home, "data"));
        string title = LauncherCommands.NativeTitleId(record.Specification.Game);
        record.NativeDataRoot = Path.Combine(Path.GetFullPath(data, game), title);
        string crash = Path.Combine(record.NativeDataRoot, "crashes.log");
        record.CrashLogOffset = File.Exists(crash) ? new FileInfo(crash).Length : 0;
    }
    internal static void Observe(SessionRecord record, string line)
    {
        if (record.Kind != "play") return;
        if (record.NativeLogFile is null && line.StartsWith("Log: ", StringComparison.Ordinal))
        {
            string path = line[5..].Trim();
            if (Path.IsPathFullyQualified(path) && LauncherCommands.IsWithin(path, Path.Combine(record.Specification.Home, "logs")) &&
                NativeLogPrefixes.Any(prefix => Path.GetFileName(path).StartsWith(prefix, StringComparison.Ordinal))) record.NativeLogFile = path;
        }
        const string marker = "native plugin loaded path=";
        int at = line.IndexOf(marker, StringComparison.Ordinal);
        if (at >= 0)
        {
            string path = line[(at + marker.Length)..].Trim().Trim('"');
            if (path.StartsWith(@"\\?\", StringComparison.Ordinal)) path = path[4..];
            if (Path.IsPathFullyQualified(path) && !record.LoadedPlugins.Contains(path, StringComparer.OrdinalIgnoreCase))
            {
                record.LoadedPlugins.Add(path);
                try { LauncherJson.Write(Path.Combine(record.Directory, "plugins.json"), record.LoadedPlugins); }
                catch (Exception error) when (error is IOException or UnauthorizedAccessException) { }
            }
        }
    }
    internal static void Complete(SessionRecord record)
    {
        if (record.Kind != "play") return;
        string destination = Path.Combine(record.Directory, "native");
        void Copy(string source)
        {
            if (!File.Exists(source) || (File.GetAttributes(source) & FileAttributes.ReparsePoint) != 0) return;
            Directory.CreateDirectory(destination);
            using var input = new FileStream(source, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete);
            using var output = File.Create(Path.Combine(destination, Path.GetFileName(source)));
            input.CopyTo(output);
        }
        if (record.NativeLogFile is { } native) Copy(native);
        CollectCaptures(record);
        if (record.NativeDataRoot is not { } root || !Directory.Exists(root)) return;
        foreach (string file in Directory.EnumerateFiles(root, $"failure-events-{record.Pid}-*.log"))
            if (File.GetLastWriteTimeUtc(file) >= record.ProcessStartedUtc.AddSeconds(-2)) Copy(file);
        string crash = Path.Combine(root, "crashes.log");
        if (!File.Exists(crash)) return;
        using var stream = new FileStream(crash, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete);
        if (stream.Length <= record.CrashLogOffset) return;
        stream.Position = record.CrashLogOffset;
        using var reader = new StreamReader(stream, Encoding.UTF8, true);
        string text = reader.ReadToEnd();
        string[] chunks = text.Split("unix time ", StringSplitOptions.RemoveEmptyEntries);
        string owned = string.Concat(chunks.Where(chunk => System.Text.RegularExpressions.Regex.IsMatch(chunk.Split('\n', 2)[0].TrimEnd(), @"\bprocess " + record.Pid + @"$")).Select(chunk => "unix time " + chunk));
        if (owned.Length > 0) { Directory.CreateDirectory(destination); File.WriteAllText(Path.Combine(destination, "crashes.log"), owned, new UTF8Encoding(false)); }
    }
    private static void CollectCaptures(SessionRecord record)
    {
        string root = Path.Combine(record.Specification.Home, "logs", "hitches");
        if (!Directory.Exists(root)) return;
        LauncherCommands.EnsurePlainPath(root);
        LauncherCommands.EnsurePlainPath(record.Directory);
        foreach (string folder in Directory.EnumerateDirectories(root))
        {
            try
            {
                LauncherCommands.EnsurePlainPath(folder);
                string manifest = Path.Combine(folder, "manifest.json");
                if (!File.Exists(manifest)) continue;
                LauncherCommands.EnsurePlainPath(manifest);
                using var document = JsonDocument.Parse(LauncherJson.ReadText(manifest));
                var data = document.RootElement;
                if (!data.TryGetProperty("pid", out var pid) || !pid.TryGetInt32(out int process) || process != record.Pid ||
                    !data.TryGetProperty("birthUtc", out var birth) || !DateTimeOffset.TryParse(birth.GetString(), CultureInfo.InvariantCulture,
                        DateTimeStyles.AssumeUniversal, out var started) || started.UtcDateTime != record.ProcessStartedUtc.ToUniversalTime() ||
                    !data.TryGetProperty("executable", out var image) || !string.Equals(image.GetString(), record.Specification.Runtime, StringComparison.OrdinalIgnoreCase) ||
                    !data.TryGetProperty("sha256", out var hash) || !string.Equals(hash.GetString(), record.RuntimeSha256, StringComparison.OrdinalIgnoreCase)) continue;
                var files = new List<string>();
                var pending = new Stack<string>();
                pending.Push(folder);
                while (pending.TryPop(out string? directory))
                    foreach (string entry in Directory.EnumerateFileSystemEntries(directory))
                    {
                        LauncherCommands.EnsurePlainPath(entry);
                        if (Directory.Exists(entry)) pending.Push(entry); else files.Add(entry);
                    }
                string target = Path.Combine(record.Directory, "captures", Path.GetFileName(folder));
                foreach (string file in files)
                {
                    string destination = Path.Combine(target, Path.GetRelativePath(folder, file));
                    LauncherCommands.EnsurePlainPath(destination);
                    Directory.CreateDirectory(Path.GetDirectoryName(destination)!);
                    File.Copy(file, destination, true);
                }
            }
            catch (Exception error) when (error is IOException or UnauthorizedAccessException or JsonException or InvalidOperationException or FormatException)
            {
                // An incomplete optional capture must not suppress the remaining run evidence.
            }
        }
    }

}
