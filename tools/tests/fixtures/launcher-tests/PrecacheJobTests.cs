using System.Diagnostics;
using System.IO;
using System.Text;
using Victory.Launcher;

internal static class PrecacheJobTests
{
    public static async Task<int> ProduceAsync(string mode, string root)
    {
        Directory.CreateDirectory(root);
        using var self = Process.GetCurrentProcess();
        string marker = Path.Combine(root, "pid-" + self.Id + ".json");
        LauncherJson.Write(marker, new { pid = self.Id, started = self.StartTime.ToUniversalTime() });
        Process Spawn(string childMode)
        {
            var start = new ProcessStartInfo(Environment.ProcessPath!) { UseShellExecute = false, CreateNoWindow = true };
            foreach (string argument in new[] { "__precache-job-child", childMode, root }) start.ArgumentList.Add(argument);
            return Process.Start(start)!;
        }
        if (mode == "writer")
        {
            using var lease = new FileStream(Path.Combine(root, "cache.writer"), FileMode.OpenOrCreate, FileAccess.ReadWrite, FileShare.None);
            File.WriteAllText(Path.Combine(root, "writer-ready"), "ready");
            while (true) { File.AppendAllText(Path.Combine(root, "work.tmp"), "."); await Task.Delay(10); }
        }
        if (mode == "leaf") { await Task.Delay(60000); return 0; }
        if (mode == "branch")
        {
            for (int i = 0; i < 3; i++) using (Spawn("leaf")) { }
            await Task.Delay(60000); return 0;
        }
        using (Spawn("writer")) { }
        using (Spawn("branch")) { }
        var until = DateTime.UtcNow.AddSeconds(10);
        while (!File.Exists(Path.Combine(root, "writer-ready")) || Directory.GetFiles(root, "pid-*.json").Length < 6)
        {
            if (DateTime.UtcNow > until) return 91;
            await Task.Delay(10);
        }
        Console.WriteLine("JOB-READY");
        Console.Out.Flush();
        if (mode == "exit") return 0;
        await Task.Delay(60000);
        return 0;
    }
    public static async Task RunAsync(string root)
    {
        root = Path.GetFullPath(root);
        int count = 0;
        void Check(bool value, string message) { if (!value) throw new Exception(message); count++; Console.WriteLine("PASS " + message); }
        async Task Run(string name, string mode, bool cancel)
        {
            string work = Path.Combine(root, name);
            Directory.CreateDirectory(work);
            string published = Path.Combine(work, "published.bin");
            File.WriteAllText(published, "last complete cache generation");
            var sessions = new SessionStore(Path.Combine(work, "launcher"));
            var record = sessions.Create("precache-pipelines", new LaunchSpecification { Runtime = Environment.ProcessPath!, Home = work });
            var start = new ProcessStartInfo(Environment.ProcessPath!) { UseShellExecute = false, CreateNoWindow = true,
                RedirectStandardInput = true, RedirectStandardOutput = true, RedirectStandardError = true,
                StandardOutputEncoding = Encoding.UTF8, StandardErrorEncoding = Encoding.UTF8 };
            foreach (string argument in new[] { "__precache-job-child", mode, work }) start.ArgumentList.Add(argument);
            using var stop = new CancellationTokenSource(TimeSpan.FromSeconds(20));
            bool ready = false, canceled = false;
            try
            {
                int exit = await OwnedProcess.RunAsync(start, record, sessions, line =>
                {
                    if (line == "JOB-READY") { ready = true; if (cancel) stop.Cancel(); }
                }, stop.Token, false);
                Check(!cancel && exit == 0, name + " normal parent exit retained");
            }
            catch (OperationCanceledException) when (cancel) { canceled = true; }
            Check(ready && canceled == cancel, name + " requested stop path reached");
            Check(record.FinishedUtc is not null && !SessionStore.IsRunning(record), name + " parent stopped before completion");
            int descendants = 0;
            foreach (string path in Directory.GetFiles(work, "pid-*.json"))
            {
                var identity = LauncherJson.Read<Identity>(path);
                try
                {
                    using var process = Process.GetProcessById(identity.Pid);
                    Check(process.StartTime.ToUniversalTime() != identity.Started || process.HasExited, name + " descendant " + identity.Pid + " stopped");
                }
                catch (ArgumentException) { }
                descendants++;
            }
            Check(descendants >= 6, name + " real child and grandchild tree exercised");
            using (new FileStream(Path.Combine(work, "cache.writer"), FileMode.OpenOrCreate, FileAccess.ReadWrite, FileShare.None))
                Check(true, name + " writer lease available immediately after stop");
            Check(File.ReadAllText(published) == "last complete cache generation", name + " last published generation retained");
            Check(record.Cleanup.StartsWith("Owned child stopped", StringComparison.Ordinal), name + " cleanup confirmed");
        }
        await Run("cancel", "hold", true);
        await Run("parent-exit", "exit", false);
        await Run("restart", "hold", true);
        foreach (string marker in Directory.GetFiles(Path.Combine(root, "restart"), "pid-*.json")) File.Delete(marker);
        File.Delete(Path.Combine(root, "restart", "writer-ready"));
        await Run("restart", "exit", false);
        LauncherJson.Write(Path.Combine(root, "result.json"), new { checks = count, gameStarted = false, realCacheModified = false });
    }
    private sealed record Identity(int Pid, DateTime Started);
}
