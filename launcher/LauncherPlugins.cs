using System.Diagnostics;

namespace Victory.Launcher;

public sealed record PluginInfo(string Key, string Name, string Path, string Location, bool Enabled, bool Loaded, string Status);
internal sealed record PluginCopy(string Source, string Sha256);

public sealed partial class LauncherCommands
{
    public IReadOnlyList<PluginInfo> ReadPlugins() => ReadPluginsForGame(null);
    private IReadOnlyList<PluginInfo> ReadPluginsForGame(string? gameExecutable)
    {
        var config = store.Load();
        string local = Path.Combine(InstallDirectory, "plugins"), game = Path.Combine(Path.GetDirectoryName(gameExecutable ?? store.Resolve(config.Game))!, "plugins");
        var loaded = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        var current = Sessions().Current();
        if (current is not null && SessionStore.IsRunning(current))
        {
            string file = Path.Combine(current.Directory, "plugins.json");
            if (File.Exists(file)) loaded.UnionWith(LauncherJson.Read<List<string>>(file));
            loaded.UnionWith(current.LoadedPlugins);
            try
            {
                using var process = Process.GetProcessById(current.Pid);
                foreach (ProcessModule module in process.Modules) if (module.FileName is { } name) loaded.Add(name);
            }
            catch (Exception error) when (error is System.ComponentModel.Win32Exception or InvalidOperationException or ArgumentException) { }
        }
        var copies = ReadPluginCopies(game);
        var folders = new[] { (Path: local, Label: "Launcher plugins"), (Path: game, Label: "Game plugins") }.DistinctBy(folder => folder.Path, StringComparer.OrdinalIgnoreCase);
        return folders.Where(folder => Directory.Exists(folder.Path)).SelectMany(folder => Directory.EnumerateFiles(folder.Path)
            .Where(IsPluginFile).GroupBy(BasePluginPath, StringComparer.OrdinalIgnoreCase).Select(group => group.OrderBy(path => path.EndsWith(".disabled", StringComparison.OrdinalIgnoreCase)).First())
            .Select(path =>
            {
                string key = BasePluginPath(path);
                bool enabled = config.PluginStates.GetValueOrDefault(key, !path.EndsWith(".disabled", StringComparison.OrdinalIgnoreCase));
                bool active = loaded.Contains(key) || copies.Any(copy => SamePath(copy.Value.Source, key) && loaded.Contains(Path.Combine(game, copy.Key)));
                return new PluginInfo(key, Path.GetFileName(key), path, folder.Label, enabled, active,
                    active ? enabled ? "Loaded; enabled next launch" : "Loaded; disabled next launch" : enabled ? "Enabled next launch" : "Disabled next launch");
            })).OrderBy(plugin => plugin.Name, StringComparer.OrdinalIgnoreCase).ToArray();
    }

    public async Task SetPluginEnabledAsync(string path, bool enabled, CancellationToken token)
    {
        await mutation.WaitAsync(token);
        try
        {
            using var edit = store.AcquireEdit();
            var plugin = ReadPlugins().FirstOrDefault(plugin => SamePath(plugin.Path, Path.GetFullPath(path)) || SamePath(plugin.Key, Path.GetFullPath(path)))
                ?? throw new InvalidDataException("Select a DLL or ASI from a configured plugins folder.");
            EnsurePlainPath(plugin.Path);
            var config = store.Load();
            bool hadPrevious = config.PluginStates.TryGetValue(plugin.Key, out bool previous);
            config.PluginStates[plugin.Key] = enabled;
            token.ThrowIfCancellationRequested();
            store.Save(config);
            try { MovePlugin(plugin.Path, enabled); }
            catch (IOException) when (plugin.Loaded) { }
            catch
            {
                if (hadPrevious) config.PluginStates[plugin.Key] = previous; else config.PluginStates.Remove(plugin.Key);
                store.Save(config);
                throw;
            }
        }
        finally { mutation.Release(); }
    }

    private void PreparePlugins(LaunchSpecification plan)
    {
        using var edit = store.AcquireEdit();
        var config = store.Load();
        string local = Path.Combine(InstallDirectory, "plugins"), game = Path.Combine(Path.GetDirectoryName(plan.Game)!, "plugins");
        EnsurePlainPath(local); EnsurePlainPath(game);
        string ownership = Path.Combine(game, ".vicio-managed-plugins.json");
        EnsurePlainPath(ownership);
        var copies = ReadPluginCopies(game);
        var plugins = ReadPluginsForGame(plan.Game);
        foreach (var plugin in plugins)
        {
            EnsurePlainPath(plugin.Path);
            EnsurePlainPath(PluginTargetPath(plugin.Path, plugin.Enabled));
        }
        foreach (var copy in copies)
        {
            if (!SamePath(Path.GetDirectoryName(copy.Value.Source)!, local)) throw new InvalidDataException("Managed plugin source is outside the local plugins folder.");
            EnsurePlainPath(copy.Value.Source);
            EnsurePlainPath(Path.Combine(game, copy.Key));
        }
        foreach (var plugin in plugins) MovePlugin(plugin.Path, plugin.Enabled);
        if (SamePath(local, game) || !Directory.Exists(local)) return;
        foreach (var copy in copies.ToArray())
        {
            string source = copy.Value.Source, target = Path.Combine(game, copy.Key);
            if (!SamePath(Path.GetDirectoryName(source)!, local)) throw new InvalidDataException("Managed plugin source is outside the local plugins folder.");
            EnsurePlainPath(target);
            if (!File.Exists(source) || !config.PluginStates.GetValueOrDefault(source, true))
            {
                if (File.Exists(target) && LauncherJson.Hash(target) == copy.Value.Sha256) File.Delete(target);
                copies.Remove(copy.Key);
                LauncherJson.Write(ownership, copies);
            }
        }
        foreach (string source in Directory.EnumerateFiles(local).Where(path => IsPluginFile(path) && !path.EndsWith(".disabled", StringComparison.OrdinalIgnoreCase)))
        {
            if (!config.PluginStates.GetValueOrDefault(source, true)) continue;
            EnsurePlainPath(source);
            string name = Path.GetFileName(source), target = Path.Combine(game, name);
            if (!config.PluginStates.GetValueOrDefault(target, true)) continue;
            string hash = LauncherJson.Hash(source);
            EnsurePlainPath(target);
            if (File.Exists(target))
            {
                if (LauncherJson.Hash(target) == hash) continue;
                if (!copies.TryGetValue(name, out var owned) || LauncherJson.Hash(target) != owned.Sha256)
                    throw new IOException("Different plugins use the same game filename: " + name + ". Disable one copy before launching.");
            }
            Directory.CreateDirectory(game);
            File.Copy(source, target, true);
            if (LauncherJson.Hash(target) != hash) throw new IOException("Plugin copy changed while preparing: " + name);
            copies[name] = new(source, hash);
            LauncherJson.Write(ownership, copies);
        }
        if (Directory.Exists(game)) LauncherJson.Write(ownership, copies);
    }

    private static Dictionary<string, PluginCopy> ReadPluginCopies(string game)
    {
        string file = Path.Combine(game, ".vicio-managed-plugins.json");
        var result = File.Exists(file) ? LauncherJson.Read<Dictionary<string, PluginCopy>>(file) : new();
        foreach (var (name, copy) in result)
            if (Path.GetFileName(name) != name || !Path.IsPathFullyQualified(copy.Source) || copy.Sha256.Length != 64 || !copy.Sha256.All(Uri.IsHexDigit))
                throw new InvalidDataException("Invalid managed plugin record.");
        return new(result, StringComparer.OrdinalIgnoreCase);
    }
    private static bool IsPluginFile(string path)
    {
        string name = BasePluginPath(path);
        return Path.GetExtension(name).Equals(".dll", StringComparison.OrdinalIgnoreCase) || Path.GetExtension(name).Equals(".asi", StringComparison.OrdinalIgnoreCase);
    }
    private static string BasePluginPath(string path) => path.EndsWith(".disabled", StringComparison.OrdinalIgnoreCase) ? path[..^9] : path;
    private static string PluginTargetPath(string path, bool enabled) => enabled ? BasePluginPath(path) : BasePluginPath(path) + ".disabled";
    private static void MovePlugin(string path, bool enabled)
    {
        string target = PluginTargetPath(path, enabled);
        EnsurePlainPath(path); EnsurePlainPath(target);
        if (SamePath(path, target)) return;
        if (File.Exists(target)) throw new IOException("A plugin file already exists at " + target + ". No file was overwritten.");
        File.Move(path, target);
    }
}
