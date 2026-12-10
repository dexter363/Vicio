using System.IO;
using Victory.Launcher;

internal static class GameLocatorTests
{
    internal static void Run(string root)
    {

        int count = 0;
        void Check(bool condition, string message) { if (!condition) throw new Exception(message); Console.WriteLine("PASS " + message); count++; }
        string Make(params string[] parts)
        {
            string path = Path.Combine([root, .. parts, GameLocator.FileName]);
            Directory.CreateDirectory(Path.GetDirectoryName(path)!);
            File.WriteAllText(path, "fixture");
            return path;
        }
        string exact = Path.Combine(root, "exact", GameLocator.FileName);
        string downloads = Path.Combine(root, "Downloads"), desktop = Path.Combine(root, "Desktop");
        string drive = Path.Combine(root, "drive");
        Directory.CreateDirectory(downloads); Directory.CreateDirectory(desktop); Directory.CreateDirectory(drive);
        var places = new GameLocator.Places([exact], [downloads, desktop], [drive]);

        Check(GameLocator.Find(places, CancellationToken.None) is null, "nothing found when no place holds the game");
        string inDrive = Make("drive", "GTA6");
        Check(GameLocator.Find(places, CancellationToken.None) == inDrive, "a drive's top-level folder is found");
        Make("drive", "Windows");
        Make("drive", "Games", "Deep");
        File.Delete(inDrive);
        Check(GameLocator.Find(places, CancellationToken.None) is null, "system folders and deeper drive folders are not searched");
        string inDesktop = Make("Desktop", "a", "b", "c");
        Check(GameLocator.Find(places, CancellationToken.None) == inDesktop, "any subfolder of a searched tree is found");
        string inDownloads = Make("Downloads", "dump");
        Check(GameLocator.Find(places, CancellationToken.None) == inDownloads, "Downloads is searched before Desktop");
        Make("exact");
        Check(GameLocator.Find(places, CancellationToken.None) == exact, "the install path wins over every other place");
        using var canceled = new CancellationTokenSource();
        canceled.Cancel();
        bool stopped = false;
        try { GameLocator.Find(places, canceled.Token); } catch (OperationCanceledException) { stopped = true; }
        Check(stopped, "a canceled search stops");

        string cache = Path.Combine(root, "cache"), runtime = Path.Combine(root, "victory.exe");
        File.WriteAllText(runtime, "runtime one");
        Check(!PrecacheState.IsComplete(cache, runtime), "no full precache before one completes");
        PrecacheState.Record(cache, runtime);
        Check(PrecacheState.IsComplete(cache, runtime), "a completed full precache is remembered for its runtime");
        File.WriteAllText(runtime, "runtime two");
        Check(!PrecacheState.IsComplete(cache, runtime), "a different runtime needs its own full precache");
        Directory.Delete(cache, true);
        Check(!PrecacheState.IsComplete(cache, runtime), "clearing the cache forgets the full precache");
        Console.WriteLine($"{count} game locator checks passed");
    }
}
