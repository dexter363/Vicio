namespace Victory.Launcher;

/// <summary>Finds the game's executable in the usual install and download places.</summary>
public static class GameLocator
{
    public const string FileName = "game_scarlett_master.exe";

    private static readonly HashSet<string> SystemFolders = new(StringComparer.OrdinalIgnoreCase)
    {
        "Windows", "Program Files", "Program Files (x86)", "ProgramData", "$Recycle.Bin", "System Volume Information",
        "Recovery", "PerfLogs", "$WinREAgent", "$SysReset", "$Windows.~BT", "$Windows.~WS", "Config.Msi", "MSOCache",
        "Boot", "Documents and Settings"
    };

    public sealed record Places(IReadOnlyList<string> Exact, IReadOnlyList<string> Trees, IReadOnlyList<string> DriveRoots);

    public static Places Default()
    {
        string profile = Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
        string system = Environment.GetEnvironmentVariable("SystemRoot") ?? @"C:\Windows";
        string programFiles = Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles);
        var exact = new List<string> { @"C:\Program Files\Rockstar Games\Grand Theft Auto VI\" + FileName };
        if (programFiles.Length > 0)
            exact.Add(Path.Combine(programFiles, "Rockstar Games", "Grand Theft Auto VI", FileName));
        var trees = new List<string> { Path.Combine(profile, "Downloads"), Path.Combine(profile, "Desktop"), Path.Combine(system, "Downloads") };
        var drives = DriveInfo.GetDrives().Where(drive => drive.DriveType == DriveType.Fixed && drive.IsReady)
            .Select(drive => drive.RootDirectory.FullName).ToList();
        return new(exact, trees, drives);
    }

    /// <summary>The first match: the exact paths, then any folder under each tree, then the top-level folders of each drive.</summary>
    public static string? Find(Places places, CancellationToken token)
    {

        foreach (string path in places.Exact.Distinct(StringComparer.OrdinalIgnoreCase))
        {
            token.ThrowIfCancellationRequested();
            if (File.Exists(path)) return Path.GetFullPath(path);
        }

        var tree = new EnumerationOptions
        {
            RecurseSubdirectories = true, IgnoreInaccessible = true, MatchCasing = MatchCasing.CaseInsensitive,
            AttributesToSkip = FileAttributes.ReparsePoint | FileAttributes.System, MaxRecursionDepth = 12
        };
        foreach (string root in places.Trees.Distinct(StringComparer.OrdinalIgnoreCase))
        {
            token.ThrowIfCancellationRequested();
            if (!Directory.Exists(root)) continue;
            try
            {
                foreach (string path in Directory.EnumerateFiles(root, FileName, tree))
                {
                    token.ThrowIfCancellationRequested();
                    return Path.GetFullPath(path);
                }
            }
            catch (Exception error) when (error is IOException or UnauthorizedAccessException) { }
        }

        var top = new EnumerationOptions
        {
            IgnoreInaccessible = true, AttributesToSkip = FileAttributes.ReparsePoint | FileAttributes.System | FileAttributes.Hidden
        };
        foreach (string drive in places.DriveRoots.Distinct(StringComparer.OrdinalIgnoreCase))
        {
            token.ThrowIfCancellationRequested();
            IEnumerable<string> folders;
            try { folders = Directory.EnumerateDirectories(drive, "*", top).ToList(); }
            catch (Exception error) when (error is IOException or UnauthorizedAccessException) { continue; }
            foreach (string folder in folders)
            {
                token.ThrowIfCancellationRequested();
                if (SystemFolders.Contains(Path.GetFileName(folder))) continue;
                string path = Path.Combine(folder, FileName);
                if (File.Exists(path)) return Path.GetFullPath(path);
            }
        }
        return null;
    }
}

/// <summary>Whether a full precache has completed for a runtime, kept in the cache folder so clearing the cache resets it.</summary>
public static class PrecacheState
{
    public static string MarkerPath(string cacheDirectory) => Path.Combine(cacheDirectory, "launcher-full-precache.txt");

    public static bool IsComplete(string cacheDirectory, string runtime)
    {

        if (cacheDirectory.Length == 0 || !File.Exists(runtime)) return false;
        string marker = MarkerPath(cacheDirectory);
        if (!File.Exists(marker)) return false;
        try { return File.ReadAllText(marker).Trim().Equals(LauncherJson.Hash(runtime), StringComparison.OrdinalIgnoreCase); }
        catch (IOException) { return false; }
    }

    public static void Record(string cacheDirectory, string runtime)
    {

        if (cacheDirectory.Length == 0) return;
        Directory.CreateDirectory(cacheDirectory);
        LauncherJson.AtomicText(MarkerPath(cacheDirectory), LauncherJson.Hash(runtime) + Environment.NewLine);
    }
}
