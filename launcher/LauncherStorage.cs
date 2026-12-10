using System.IO.Compression;
using System.Text.Json;
using System.Xml;
using System.Xml.Linq;

namespace Victory.Launcher;

public sealed partial class LauncherCommands
{
    public StorageLocations ReadStorageLocations(string? profile = null)
    {
        var config = store.Load();
        var selected = Selected(config, profile);
        string home = ResolveHome(config), game = Path.GetDirectoryName(store.Resolve(config.Game))!;
        var paths = RuntimeDataPaths(game, selected);
        string Resolve(string name, string fallback) => selected.Variables.TryGetValue(name, out string? value) && value.Length > 0
            ? Path.GetFullPath(value, game) : fallback;
        string cache = Resolve("VICTORY_CACHE_DIR", paths.GetValueOrDefault("cache_dir", Path.Combine(home, "cache")));
        string data = Resolve("VICTORY_DATA_DIR", paths.GetValueOrDefault("data_dir", Path.Combine(home, "data")));
        string title = NativeTitleId(store.Resolve(config.Game));
        string storage = Path.Combine(data, title, "storage");
        string saves = string.IsNullOrWhiteSpace(config.SavesDirectory) ? Path.Combine(data, title, "saves") : store.Resolve(config.SavesDirectory);
        string xml = string.IsNullOrWhiteSpace(config.SettingsXml) ? Path.Combine(storage, "settings.xml") : store.Resolve(config.SettingsXml);
        if (string.IsNullOrWhiteSpace(config.SettingsXml) && !File.Exists(xml) && Directory.Exists(storage))
        {
            string[] found = SafeFiles(storage).Where(path => Path.GetFileName(path).Equals("settings.xml", StringComparison.OrdinalIgnoreCase)).Take(2).ToArray();
            if (found.Length == 1) xml = found[0];
            else if (found.Length > 1) throw new InvalidDataException("Several settings.xml files exist. Configure the exact settingsXml path.");
        }
        return new(Path.GetFullPath(cache), Path.GetFullPath(xml), Path.GetFullPath(saves), Path.GetFullPath(storage));
    }

    internal static string NativeTitleId(string gameExecutable)
    {
        string manifest = Path.Combine(Path.GetDirectoryName(gameExecutable)!, "MicrosoftGame.config");
        if (!File.Exists(manifest)) return "00000000";
        string? id = ReadXml(manifest).Descendants().FirstOrDefault(node => node.Name.LocalName == "TitleId")?.Value.Trim();
        return uint.TryParse(id, System.Globalization.NumberStyles.HexNumber, null, out uint value) ? value.ToString("X8") : "00000000";
    }

    internal static Dictionary<string, string> RuntimeDataPaths(string game, LauncherProfile profile)
    {
        string file = profile.Variables.TryGetValue("VICTORY_CONFIG", out var named) && named.Length > 0 ? Path.GetFullPath(named, game) : Path.Combine(game, "victory.toml");
        var result = new Dictionary<string, string>(StringComparer.Ordinal);
        if (!File.Exists(file)) return result;
        var unresolved = new HashSet<string>(StringComparer.Ordinal);
        foreach (string candidate in File.ReadLines(file).Select(line => line.Trim()).Where(line => !line.StartsWith('#')))
            foreach (string key in new[] { "cache_dir", "data_dir" })
                if (System.Text.RegularExpressions.Regex.IsMatch(candidate, @"\b" + key + @"\s*=")) unresolved.Add(key);
        bool HasOverride(string key) => profile.Variables.TryGetValue(key == "cache_dir" ? "VICTORY_CACHE_DIR" : "VICTORY_DATA_DIR", out var value) && value.Length > 0;
        bool paths = false;
        foreach (string raw in File.ReadLines(file))
        {
            string line = raw.Trim();
            if (line.StartsWith('[')) { paths = line == "[paths]"; continue; }
            if (!paths || line.StartsWith('#') || line.Split('=', 2) is not [var key, var value]) continue;
            key = key.Trim(); value = value.Trim();
            if (key is not ("cache_dir" or "data_dir") || HasOverride(key)) continue;
            string path;
            if (value.StartsWith('\''))
            {
                int end = value.IndexOf('\'', 1);
                if (end < 0) throw new InvalidDataException("Invalid path in " + file);
                path = value[1..end];
            }
            else if (value.StartsWith('"'))
            {
                int end = 1;
                for (; end < value.Length; end++) if (value[end] == '"' && value[..end].Reverse().TakeWhile(c => c == '\\').Count() % 2 == 0) break;
                if (end >= value.Length) throw new InvalidDataException("Invalid path in " + file);
                path = JsonSerializer.Deserialize<string>(value[..(end + 1)]) ?? "";
            }
            else throw new InvalidDataException("Configure an explicit VICTORY_CACHE_DIR or VICTORY_DATA_DIR to manage non-string TOML paths.");
            result[key] = Path.GetFullPath(path, game);
        }
        foreach (string key in unresolved)
            if (!result.ContainsKey(key) && !HasOverride(key))
                throw new InvalidDataException("Use explicit VICTORY_CACHE_DIR/VICTORY_DATA_DIR for file management with this TOML path syntax.");
        return result;
    }

    private IDisposable AcquireDataEdit()
    {
        var sessions = Sessions();
        var lease = sessions.AcquireRun();
        IDisposable? configuration = null;
        try
        {
            configuration = store.AcquireEdit();
            if (sessions.Current() is { } current && SessionStore.IsRunning(current)) throw new InvalidOperationException("Close the running game before changing its data.");
            var config = store.Load();
            string runtime = store.Resolve(config.Runtime);
            foreach (var process in System.Diagnostics.Process.GetProcessesByName(Path.GetFileNameWithoutExtension(runtime)))
                using (process)
                    try { if (!process.HasExited) throw new InvalidOperationException("Close the running runtime or precache job before changing its data."); }
                    catch (System.ComponentModel.Win32Exception) { throw new InvalidOperationException("Runtime ownership could not be verified. Close it before changing data."); }
            return new DataEditLease(lease, configuration);
        }
        catch { configuration?.Dispose(); lease.Dispose(); throw; }
    }
    private sealed class DataEditLease(IDisposable run, IDisposable configuration) : IDisposable
    {
        public void Dispose() { try { configuration.Dispose(); } finally { run.Dispose(); } }
    }

    public Task ClearCacheAsync(CancellationToken token, string? expectedPath = null, string? profile = null) => Task.Run(() =>
    {
        using var guard = AcquireDataEdit();
        string path = ReadStorageLocations(profile).CacheDirectory;
        if (expectedPath is not null && !SamePath(path, Path.GetFullPath(expectedPath))) throw new InvalidOperationException("The cache path changed after confirmation. Review it again.");
        var config = store.Load();
        string game = Path.GetDirectoryName(store.Resolve(config.Game))!;
        var locations = ReadStorageLocations(profile);
        string saves = locations.SavesDirectory, persistent = locations.PersistentStorageDirectory, xml = locations.SettingsXml;
        if (SamePath(path, persistent) || IsWithin(path, persistent) || IsWithin(persistent, path) || SamePath(path, xml) || IsWithin(xml, path) || Path.GetPathRoot(path) == path || SamePath(path, ResolveHome(config)) || SamePath(path, game) || SamePath(path, saves) || IsWithin(ResolveHome(config), path) || IsWithin(game, path) || IsWithin(saves, path) || IsWithin(path, saves))
            throw new InvalidOperationException("The configured cache overlaps game settings, persistent storage, saves or a protected root. Choose a dedicated cache directory.");
        if (!Directory.Exists(path)) return;
        EnsurePlainPath(path);
        foreach (string entry in Directory.EnumerateFileSystemEntries(path))
        {
            token.ThrowIfCancellationRequested();
            EnsurePlainTree(entry);
            if (Directory.Exists(entry)) Directory.Delete(entry, true); else File.Delete(entry);
        }
    }, token);

    public IReadOnlyList<XmlSetting> ReadGameSettingsXml(string? profile = null)
    {
        string path = ReadStorageLocations(profile).SettingsXml;
        if (!File.Exists(path)) return [];
        var document = ReadXml(path);
        return XmlValues(document).Select(pair => new XmlSetting(pair.Key, pair.Element.Parent?.Name.LocalName ?? "Settings", pair.Attribute?.Name.LocalName == "value" ? pair.Element.Name.LocalName : pair.Element.Name.LocalName + (pair.Attribute is null ? "" : " / " + pair.Attribute.Name.LocalName), pair.Attribute?.Value ?? pair.Element.Value)).ToArray();
    }

    public Task SaveGameSettingsXmlAsync(IReadOnlyDictionary<string, string> dirtyValues, CancellationToken token, string? profile = null) => Task.Run(() =>
    {
        using var guard = AcquireDataEdit();
        string path = ReadStorageLocations(profile).SettingsXml;
        EnsurePlainPath(path);
        var document = ReadXml(path);
        var values = XmlValues(document).ToDictionary(pair => pair.Key);
        foreach (var (key, value) in dirtyValues)
        {
            token.ThrowIfCancellationRequested();
            if (!values.TryGetValue(key, out var item)) throw new InvalidDataException("The XML structure changed. Reload its values before saving.");
            if (item.Attribute is { } attribute) attribute.Value = value; else item.Element.Value = value;
        }
        string backup = path + ".vicio-backup-" + DateTime.UtcNow.ToString("yyyyMMddTHHmmssfff");
        token.ThrowIfCancellationRequested();
        File.Copy(path, backup, false);
        if (document.Declaration is not null) document.Declaration.Encoding = "utf-8";
        string xml = document.ToString(SaveOptions.DisableFormatting);
        if (document.Declaration is not null) xml = document.Declaration + Environment.NewLine + xml;
        token.ThrowIfCancellationRequested();
        LauncherJson.AtomicText(path, xml);
    }, token);

    public IReadOnlyList<SaveItem> ReadSaveGames(string? profile = null)
    {
        string root = ReadStorageLocations(profile).SavesDirectory;
        if (!Directory.Exists(root)) return [];
        var found = new List<SaveItem>();
        foreach (string user in Directory.EnumerateDirectories(root))
            foreach (string service in Directory.EnumerateDirectories(user))
                foreach (string container in Directory.EnumerateDirectories(service))
                {
                    if (Path.GetFileName(container).StartsWith('.')) continue;
                    EnsurePlainTree(container);
                    long bytes = SafeFiles(container).Sum(path => new FileInfo(path).Length);
                    found.Add(new(Path.GetRelativePath(root, container), container, Directory.GetLastWriteTimeUtc(container), bytes, true));
                }
        return found.OrderByDescending(save => save.LastWriteUtc).ToArray();
    }

    public Task DeleteSaveAsync(string path, CancellationToken token, string? profile = null) => Task.Run(() =>
    {
        using var guard = AcquireDataEdit();
        string root = ReadStorageLocations(profile).SavesDirectory;
        RequireSave(root, path);
        token.ThrowIfCancellationRequested();
        Microsoft.VisualBasic.FileIO.FileSystem.DeleteDirectory(path, Microsoft.VisualBasic.FileIO.UIOption.OnlyErrorDialogs,
            Microsoft.VisualBasic.FileIO.RecycleOption.SendToRecycleBin, Microsoft.VisualBasic.FileIO.UICancelOption.ThrowException);
    }, token);

    public Task<string> ExportSaveAsync(string path, string zip, CancellationToken token, string? profile = null) => Task.Run(() =>
    {
        using var guard = AcquireDataEdit();
        string root = ReadStorageLocations(profile).SavesDirectory;
        RequireSave(root, path);
        if (IsWithin(zip, path)) throw new InvalidDataException("Save the ZIP outside the save container.");
        return WriteArchive(zip, token, archive =>
        {
            var manifest = archive.CreateEntry("vicio-save.json");
            using (var stream = manifest.Open()) JsonSerializer.Serialize(stream, new SavePackage(1, Path.GetRelativePath(root, path), NativeTitleId(store.Resolve(store.Load().Game))), LauncherJson.Options);
            foreach (string file in SafeFiles(path)) { token.ThrowIfCancellationRequested(); archive.CreateEntryFromFile(file, "save/" + Path.GetRelativePath(path, file).Replace('\\', '/'), CompressionLevel.Fastest); }
        });
    }, token);

    public Task ImportSaveAsync(string source, CancellationToken token, string? profile = null) => Task.Run(() =>
    {
        using var guard = AcquireDataEdit();
        string root = ReadStorageLocations(profile).SavesDirectory;
        EnsurePlainPath(root);
        using var archive = ZipFile.OpenRead(source);
        var metadata = archive.GetEntry("vicio-save.json") ?? throw new InvalidDataException("Choose a Victory save ZIP exported by this launcher.");
        SavePackage package;
        using (var stream = metadata.Open()) package = JsonSerializer.Deserialize<SavePackage>(stream, LauncherJson.Options) ?? throw new InvalidDataException("Missing save metadata.");
        if (package.TitleId != NativeTitleId(store.Resolve(store.Load().Game))) throw new InvalidDataException("This save archive belongs to another title.");
        if (package.Schema != 1 || package.RelativePath.Split(['/', '\\']).Length != 3) throw new InvalidDataException("Invalid save layout.");
        string destination = Path.GetFullPath(Path.Combine(root, package.RelativePath));
        if (!IsWithin(destination, root) || Path.GetRelativePath(root, destination).Split(Path.DirectorySeparatorChar).Length != 3) throw new InvalidDataException("Save path escapes the configured save directory.");
        EnsurePlainPath(Path.GetDirectoryName(destination)!);
        if (Directory.Exists(destination) || File.Exists(destination)) throw new IOException("That save already exists. Export it, then delete it before importing a replacement.");
        string staging = Path.Combine(root, ".vicio-import-" + Guid.NewGuid().ToString("N"));
        try
        {
            Directory.CreateDirectory(staging);
            foreach (var entry in archive.Entries.Where(entry => entry.FullName.StartsWith("save/", StringComparison.Ordinal)))
            {
                token.ThrowIfCancellationRequested();
                string name = entry.FullName[5..].Replace('/', Path.DirectorySeparatorChar);
                string target = Path.GetFullPath(Path.Combine(staging, name));
                if (name.Contains(':') || !IsWithin(target, staging)) throw new InvalidDataException("Save archive contains an invalid path.");
                if (entry.FullName.EndsWith('/')) { Directory.CreateDirectory(target); continue; }
                Directory.CreateDirectory(Path.GetDirectoryName(target)!);
                entry.ExtractToFile(target, false);
            }
            if (!SafeFiles(staging).Any()) throw new InvalidDataException("Save archive contains no save files.");
            token.ThrowIfCancellationRequested();
            Directory.CreateDirectory(Path.GetDirectoryName(destination)!);
            Directory.Move(staging, destination);
        }
        finally { if (Directory.Exists(staging)) Directory.Delete(staging, true); }
    }, token);

    private sealed record SavePackage(int Schema, string RelativePath, string TitleId);
    private static void RequireSave(string root, string path)
    {
        path = Path.GetFullPath(path);
        if (!IsWithin(path, root) || Path.GetRelativePath(root, path).Split(Path.DirectorySeparatorChar).Length != 3 || !Directory.Exists(path)) throw new InvalidDataException("Select a complete save container within the configured save folder.");
        EnsurePlainTree(path);
    }
    internal static bool IsWithin(string path, string root) => Path.GetFullPath(path).StartsWith(Path.TrimEndingDirectorySeparator(Path.GetFullPath(root)) + Path.DirectorySeparatorChar, StringComparison.OrdinalIgnoreCase);
    internal static void EnsurePlainPath(string path)
    {
        string full = Path.GetFullPath(path);
        for (string? at = full; at is not null; at = Path.GetDirectoryName(at))
            if ((Directory.Exists(at) || File.Exists(at)) && (File.GetAttributes(at) & FileAttributes.ReparsePoint) != 0) throw new IOException("Linked filesystem paths are not managed automatically: " + at);
    }
    private static void EnsurePlainTree(string path)
    {
        EnsurePlainPath(path);
        if (Directory.Exists(path)) foreach (string file in SafeFiles(path)) EnsurePlainPath(file);
    }
    private static IEnumerable<string> SafeFiles(string root)
    {
        foreach (string entry in Directory.EnumerateFileSystemEntries(root))
        {
            if ((File.GetAttributes(entry) & FileAttributes.ReparsePoint) != 0) throw new IOException("Linked files are not included: " + entry);
            if (Directory.Exists(entry)) { foreach (string file in SafeFiles(entry)) yield return file; }
            else yield return entry;
        }
    }
    private static XDocument ReadXml(string path)
    {
        using var reader = XmlReader.Create(path, new XmlReaderSettings { DtdProcessing = DtdProcessing.Prohibit, XmlResolver = null });
        return XDocument.Load(reader, LoadOptions.PreserveWhitespace);
    }
    private static IEnumerable<(string Key, XElement Element, XAttribute? Attribute)> XmlValues(XDocument document)
    {
        foreach (var element in document.Descendants())
        {
            string key = string.Join("/", element.AncestorsAndSelf().Reverse().Select(node =>
                Uri.EscapeDataString(node.Name.ToString()) + "[" + node.ElementsBeforeSelf(node.Name).Count() + "]"));
            foreach (var attribute in element.Attributes().Where(attribute => !attribute.IsNamespaceDeclaration)) yield return (key + "/@" + Uri.EscapeDataString(attribute.Name.ToString()), element, attribute);
            if (!element.HasElements && !element.HasAttributes) yield return (key + "/#text", element, null);
        }
    }
    private static string WriteArchive(string target, CancellationToken token, Action<ZipArchive> write)
    {
        target = Path.GetFullPath(target);
        Directory.CreateDirectory(Path.GetDirectoryName(target)!);
        string temporary = target + "." + Guid.NewGuid().ToString("N") + ".tmp";
        try
        {
            using (var archive = ZipFile.Open(temporary, ZipArchiveMode.Create)) write(archive);
            token.ThrowIfCancellationRequested();
            File.Move(temporary, target, true);
            return target;
        }
        finally { if (File.Exists(temporary)) File.Delete(temporary); }
    }
}
