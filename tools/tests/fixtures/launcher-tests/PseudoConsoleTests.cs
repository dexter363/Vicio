using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using Victory.Launcher;

internal static class PseudoConsoleTests
{
    private const string UnicodeMarker = "Native console Ren\u00e9 \u6e2c\u8a66";
    [DllImport("kernel32.dll")] private static extern IntPtr GetStdHandle(int identifier);
    [DllImport("kernel32.dll")] private static extern uint GetFileType(IntPtr handle);
    [DllImport("kernel32.dll")] [return: MarshalAs(UnmanagedType.Bool)] private static extern bool GetProcessHandleCount(IntPtr process, out uint count);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern IntPtr CreateFileW(string name, uint access, uint share, IntPtr security, uint creation, uint flags, IntPtr template);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool WriteConsoleW(IntPtr handle, string text, uint length, out uint count, IntPtr reserved);
    [DllImport("kernel32.dll")] [return: MarshalAs(UnmanagedType.Bool)] private static extern bool CloseHandle(IntPtr handle);
    [UnmanagedFunctionPointer(CallingConvention.Cdecl)] private delegate int ProbeRun([MarshalAs(UnmanagedType.LPWStr)] string directory);

    public static async Task<int> ProduceAsync(string mode, string directory)
    {
        if (mode == "quick") return 23;
        Console.WriteLine("STANDARD-TYPES=" + string.Join(",", new[] { -10, -11, -12 }.Select(x => GetFileType(GetStdHandle(x)))));
        await Console.OpenStandardOutput().WriteAsync(Encoding.UTF8.GetBytes("PIPE-OUT=" + UnicodeMarker + "\n"));
        await Console.OpenStandardError().WriteAsync(Encoding.UTF8.GetBytes("PIPE-ERR=" + UnicodeMarker + "\n"));
        if (mode == "eof")
        {
            Console.Out.Flush();
            if (!CloseHandle(GetStdHandle(-11))) return 81;
            bool eof = Console.ReadLine() is null;
            Console.Error.WriteLine("STDIN-EOF=" + eof);
            return eof ? 0 : 82;
        }
        var request = new StartupPrompt(1, $"{Environment.ProcessId}-1", Environment.ProcessId, "nvidia-dlss",
            "Console fixture consent", "Synthetic request; no download.", "https://example.invalid/fixture", 0, false, false);
        Console.WriteLine("VICTORY-LAUNCHER-PROMPT " + JsonSerializer.Serialize(request, new JsonSerializerOptions { PropertyNamingPolicy = JsonNamingPolicy.CamelCase }));
        Console.Out.Flush();
        string? response = Console.ReadLine();
        if (response is null || JsonDocument.Parse(response).RootElement.GetProperty("decision").GetString() != "accept") return 83;
        Console.WriteLine("PIPE-RESPONSE-RECEIVED");
        if (mode is "md" or "mt")
        {
            string dll = Path.Combine(directory, mode, $"native-console-{mode}.dll");
            IntPtr library = NativeLibrary.Load(dll);
            try
            {
                var run = Marshal.GetDelegateForFunctionPointer<ProbeRun>(NativeLibrary.GetExport(library, "ConsoleProbeRun"));
                return run(Environment.GetEnvironmentVariable("VICTORY_CONSOLE_EVIDENCE")!);
            }
            finally { NativeLibrary.Free(library); }
        }
        IntPtr console = CreateFileW("CONOUT$", 0x40000000, 3, IntPtr.Zero, 3, 0, IntPtr.Zero);
        if (console == new IntPtr(-1)) return 84;
        try
        {
            string text = "\x1b[31m" + UnicodeMarker + "\x1b[0m\r\n\x1b]0;hidden-title\a";
            if (!WriteConsoleW(console, text, (uint)text.Length, out uint written, IntPtr.Zero) || written != text.Length) return 85;
            if (mode == "burst")
            {
                string burst = string.Concat(Enumerable.Range(0, 1000).Select(i => "DRAIN-LINE-" + i + "\r\n"));
                if (!WriteConsoleW(console, burst, (uint)burst.Length, out written, IntPtr.Zero) || written != burst.Length) return 86;
            }
        }
        finally { CloseHandle(console); }
        if (mode == "hold") await Task.Delay(Timeout.InfiniteTimeSpan);
        return 0;
    }

    public static async Task RunAsync(string root, string nativeRoot)
    {
        Directory.CreateDirectory(root);
        void Check(bool passed, string message)
        {
            if (!passed) throw new Exception(message);
            Console.WriteLine("PASS " + message);
        }
        var results = new List<object>();
        async Task<(SessionRecord Record, string Output, Exception? Failure)> Run(string mode, string kind = "play", bool cancel = false, string? executable = null)
        {
            string home = Path.Combine(root, mode + "-" + kind);
            Directory.CreateDirectory(home);
            var store = new SessionStore(home);
            string game = Path.Combine(home, "fixture-game.exe");
            File.WriteAllText(game, "inert fixture");
            var record = store.Create(kind, new LaunchSpecification { Runtime = Environment.ProcessPath!, Game = game, Home = home });
            var start = new ProcessStartInfo(executable ?? record.Specification.Runtime)
            {
                UseShellExecute = false, CreateNoWindow = true,
                RedirectStandardInput = true, RedirectStandardOutput = true, RedirectStandardError = true,
                StandardOutputEncoding = Encoding.UTF8, StandardErrorEncoding = Encoding.UTF8
            };
            start.ArgumentList.Add("__pseudoconsole-child"); start.ArgumentList.Add(mode); start.ArgumentList.Add(nativeRoot);
            start.Environment["VICTORY_CONSOLE_EVIDENCE"] = record.Directory;
            var lines = new StringBuilder();
            using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(20));
            Exception? failure = null;
            int? exit = null;
            try
            {
                exit = await OwnedProcess.RunAsync(start, record, store, line =>
                {
                    lock (lines) lines.AppendLine(line);
                    if (cancel && line == UnicodeMarker) timeout.Cancel();
                }, timeout.Token, false, prompt: (_, _) => Task.FromResult(new StartupPromptChoice(StartupDecision.Accept)));
            }
            catch (Exception error) { failure = error; }
            string output = lines.ToString();
            results.Add(new { mode, kind, exit, record.Pid, record.Cleanup, failure = failure?.GetType().Name, record.Directory });
            LauncherJson.Write(Path.Combine(root, "results.json"), results);
            return (record, output, failure);
        }

        var hybrid = await Run("hybrid");
        Check(hybrid.Failure is null && hybrid.Record.ExitCode == 0, "hybrid child exits with confirmed ownership");
        Check(hybrid.Output.Contains("STANDARD-TYPES=3,3,3"), "all standard handles remain redirected pipes");
        Check(hybrid.Output.Contains("PIPE-OUT=" + UnicodeMarker) && hybrid.Output.Contains("PIPE-ERR=" + UnicodeMarker), "original pipe UTF-8 channels retained");
        Check(hybrid.Output.Split('\n').Any(line => line.TrimEnd('\r') == UnicodeMarker), "WriteConsoleW Unicode reaches shared output");
        Check(!hybrid.Output.Contains('\x1b') && !hybrid.Output.Contains("hidden-title") && !hybrid.Output.Contains("\"decision\""), "VT controls removed and stdin response has no terminal echo");
        Check(Directory.GetFiles(hybrid.Record.Directory, "prompt-response.*.json").Length == 1 && hybrid.Output.Contains("PIPE-RESPONSE-RECEIVED"), "structured consent remains on independent pipes");
        var eof = await Run("eof");
        Check(eof.Failure is null && eof.Record.ExitCode == 0 && eof.Output.Contains("STDIN-EOF=True"), "closing input after stdout EOF reaches actual pipe EOF");
        var quick = await Run("quick");
        Check(quick.Failure is null && quick.Record.ExitCode == 23 && quick.Record.Pid != 0, "fast exit retains Process identity and exit code");
        using var self = Process.GetCurrentProcess();
        Check(GetProcessHandleCount(self.Handle, out uint before), "read launcher handle count before repeated launches");
        var samples = new List<object>();
        for (int i = 0; i < 12; i++)
        {
            var repeated = await Run("quick");
            Check(repeated.Failure is null && repeated.Record.ExitCode == 23, "repeated fast child " + i + " exits cleanly");
            GetProcessHandleCount(self.Handle, out uint sample);
            self.Refresh();
            samples.Add(new { i, handles = sample, threads = self.Threads.Count });
        }
        GetProcessHandleCount(self.Handle, out uint after);
        GC.Collect(); GC.WaitForPendingFinalizers(); GC.Collect();
        GetProcessHandleCount(self.Handle, out uint collected);
        var controlSamples = new List<object>();
        for (int i = 0; i < 12; i++)
        {
            var control = await Run("quick", "precache");
            Check(control.Failure is null && control.Record.ExitCode == 23, "pipe-only control child " + i + " exits cleanly");
            GetProcessHandleCount(self.Handle, out uint sample);
            self.Refresh();
            controlSamples.Add(new { i, handles = sample, threads = self.Threads.Count });
        }
        GetProcessHandleCount(self.Handle, out uint controlAfter);
        GC.Collect(); GC.WaitForPendingFinalizers(); GC.Collect();
        GetProcessHandleCount(self.Handle, out uint controlCollected);
        LauncherJson.Write(Path.Combine(root, "handles.json"), new { before, after, collected, controlAfter, controlCollected, launches = 12, samples, controlSamples });
        Check(collected <= before + 4 && controlCollected <= collected + 4,
            "no retained handle growth after finalizers (console " + before + "/" + after + "/" + collected +
            ", pipe control " + collected + "/" + controlAfter + "/" + controlCollected + ")");
        var failed = await Run("missing", executable: Path.Combine(root, "missing-child.exe"));
        Check(failed.Failure is System.ComponentModel.Win32Exception && failed.Record.Pid == 0 && failed.Record.Cleanup.StartsWith("Child did not start"), "failed creation releases transport without publishing a PID");
        var burst = await Run("burst");
        Check(burst.Failure is null && burst.Record.ExitCode == 0 && burst.Output.Contains("DRAIN-LINE-999"), "shutdown drains terminal output larger than pipe capacity");
        var canceled = await Run("hold", cancel: true);
        Check(canceled.Failure is OperationCanceledException && !SessionStore.IsRunning(canceled.Record) && canceled.Record.ExitCode is not null, "cancellation kills owned child and completes all drains");
        foreach (string crt in new[] { "md", "mt" })
        {
            var native = await Run(crt);
            Check(native.Failure is null && native.Record.ExitCode == 0, crt + " DLL console fixture returns success");
            string prefix = "NATIVE-" + crt.ToUpperInvariant() + "|";
            string[] captured = native.Output.Split('\n').Select(line => line.TrimEnd('\r')).ToArray();
            foreach (string phase in new[] { "static-init", "dllmain" })
                foreach (string channel in new[] { "printf-stdout", "fputs-stdout", "fprintf-stderr", "fputs-stderr", "writefile-stdout", "writefile-stderr" })
                    Check(captured.Count(line => line == prefix + phase + "|" + channel) == 1, crt + " " + phase + " " + channel + " captured once");
            foreach (string channel in new[] { "printf-stdout", "fputs-stdout", "fprintf-stderr", "fputs-stderr" })
                Check(captured.Count(line => line == prefix + "freopen|" + channel) == 1, crt + " freopen " + channel + " captured once");
            Check(captured.Count(line => line == prefix + "run|writeconsole-unicode:\u03a9\u4e2d\ud83d\ude80") == 1,
                crt + " native Unicode console text captured once");
            Check(!native.Output.Contains("file-only"), crt + " file-only logger stays outside console capture");
            Check(File.ReadAllText(Path.Combine(native.Record.Directory, "native-console-" + crt.ToUpperInvariant() + "-file-only.log")) ==
                prefix + "file-only|not-console\r\n", crt + " file-only control retains its own file");
        }
        // The fallback worker path still uses Process.Start and never acquires a console.
        var worker = await Run("quick", "precache");
        Check(worker.Failure is null && worker.Record.ExitCode == 23, "non-play worker retains redirected Process transport");
    }
}
