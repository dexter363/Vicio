using System.Diagnostics;
using System.Net;
using System.Text;
using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;

namespace Victory.Launcher;

public sealed class SessionRecord
{
    public int Schema { get; set; } = 1;
    public string Id { get; set; } = "";
    public string Kind { get; set; } = "";
    public string Directory { get; set; } = "";
    public DateTime StartedUtc { get; set; } = DateTime.UtcNow;
    public DateTime? FinishedUtc { get; set; }
    public int Pid { get; set; }
    public DateTime ProcessStartedUtc { get; set; }
    public string RuntimeSha256 { get; set; } = "";
    public string? InitialImageSha256 { get; set; }
    public LaunchSpecification Specification { get; set; } = new();
    public List<string> Arguments { get; set; } = [];
    public SortedDictionary<string, string> Environment { get; set; } = new(StringComparer.Ordinal);
    public string Token { get; set; } = "";
    public string Control { get; set; } = "";
    public int? ExitCode { get; set; }
    public string Cleanup { get; set; } = "Not started.";
    public string? Error { get; set; }
    public string? EvidenceWarning { get; set; }
    public string? NativeDataRoot { get; set; }
    public string? NativeLogFile { get; set; }
    public long CrashLogOffset { get; set; }
    public List<string> LoadedPlugins { get; set; } = [];
}

public sealed class PendingRequestException(string message) : Exception(message);

public sealed class SessionStore(string root)
{
    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetExitCodeProcess(SafeProcessHandle process, out uint exitCode);
    public string Root { get; } = Path.GetFullPath(root);
    public string Runs => Path.Combine(Root, "runs");
    public FileStream AcquireRun()
    {
        Directory.CreateDirectory(Root);
        return new FileStream(Path.Combine(Root, "run.lock"), FileMode.OpenOrCreate, FileAccess.ReadWrite, FileShare.None, 1, FileOptions.DeleteOnClose);
    }
    public SessionRecord Create(string kind, LaunchSpecification plan)
    {
        string id = DateTime.UtcNow.ToString("yyyyMMddTHHmmssfffZ") + "-" + Guid.NewGuid().ToString("N")[..8];
        var record = new SessionRecord { Id = id, Kind = kind, Directory = Path.Combine(Runs, id), Specification = plan, RuntimeSha256 = LauncherJson.Hash(plan.Runtime) };
        try { RunEvidence.Start(record); }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException or System.Xml.XmlException or InvalidDataException)
        { record.EvidenceWarning = error.Message; }
        Directory.CreateDirectory(record.Directory); Save(record); return record;
    }
    public void Save(SessionRecord record)
    {
        LauncherJson.Write(Path.Combine(record.Directory, "run.json"), record);
        string Encode(string value) => WebUtility.HtmlEncode(value);
        string[] links = Directory.EnumerateFiles(record.Directory).Select(Path.GetFileName).Where(n => n != "index.html").Select(n => $"<li><a href=\"{Uri.EscapeDataString(n!)}\">{Encode(n!)}</a></li>").ToArray();
        string control = System.IO.Directory.Exists(record.Control)
            ? "<li><a href=\"control/\">Runtime capabilities and receipts</a></li><li><a href=\"control/history.html\">Control request history</a></li>" : "";
        LauncherJson.AtomicText(Path.Combine(record.Directory, "index.html"), $"<!doctype html><meta charset=\"utf-8\"><title>Vicio run {Encode(record.Id)}</title><style>body{{font:16px Segoe UI;background:#1b142b;color:#f2f2f7;max-width:1000px;margin:40px auto}}a{{color:#f58bcd}}pre{{white-space:pre-wrap}}</style><h1>{Encode(record.Kind)}: {Encode(record.Id)}</h1><p>PID {record.Pid}; exit {record.ExitCode?.ToString() ?? "unconfirmed"}.</p><p>{Encode(record.Cleanup)}</p><ul>{string.Join("", links)}{control}</ul><p>Visual captures and performance measurements: not collected by this launcher operation. Runtime logs may also be under the selected home/logs.</p><pre>{Encode(LauncherJson.Text(record))}</pre>");
    }
    public void InitializeControl(SessionRecord record)
    {
        Directory.CreateDirectory(record.Control);
        SaveControlHistory(record);
    }
    private static void SaveControlHistory(SessionRecord record)
    {
        string[] prefixes = ["request.txt.", "receipt.txt.", "patch-request.txt.", "patch-receipt.txt."];
        var links = Directory.EnumerateFiles(record.Directory).Select(Path.GetFileName)
            .Where(name => name is not null && prefixes.Any(prefix => name.StartsWith(prefix, StringComparison.Ordinal)))
            .Order().Select(name => $"<li><a href=\"../{Uri.EscapeDataString(name!)}\">{WebUtility.HtmlEncode(name)}</a></li>");
        LauncherJson.AtomicText(Path.Combine(record.Control, "history.html"),
            "<!doctype html><meta charset=\"utf-8\"><title>Control request history</title><h1>Control request history</h1><ul>" +
            string.Join("", links) + "</ul>");
    }
    public void SetCurrent(SessionRecord record) => LauncherJson.Write(Path.Combine(Root, "current.json"), new Dictionary<string, string> { ["record"] = Path.Combine(record.Directory, "run.json") });
    public SessionRecord? Current()
    {
        string pointer = Path.Combine(Root, "current.json");
        if (!File.Exists(pointer)) return null;
        var path = LauncherJson.Read<Dictionary<string, string>>(pointer);
        return path.TryGetValue("record", out string? record) && File.Exists(record) ? LauncherJson.Read<SessionRecord>(record) : null;
    }
    public static bool IsRunning(SessionRecord record)
    {
        if (record.Pid == 0) return false;
        try
        {
            using var process = Process.GetProcessById(record.Pid);
            return !process.HasExited && process.StartTime.ToUniversalTime() == record.ProcessStartedUtc
                && string.Equals(Path.GetFullPath(process.MainModule!.FileName), Path.GetFullPath(record.Specification.Runtime), StringComparison.OrdinalIgnoreCase);
        }
        catch (Exception e) when (e is ArgumentException or InvalidOperationException or System.ComponentModel.Win32Exception) { return false; }
    }
    public SessionRecord RequireCurrent()
    {
        var record = Current() ?? throw new InvalidOperationException("No launcher session is recorded for this home.");
        if (!IsRunning(record)) throw new InvalidOperationException("Recorded process is no longer the running runtime. Launch a new session.");
        return record;
    }
    public async Task<string> StopAsync(CancellationToken token)
    {
        var record = RequireCurrent();
        using var process = Process.GetProcessById(record.Pid);
        if (process.StartTime.ToUniversalTime() != record.ProcessStartedUtc || !string.Equals(process.MainModule!.FileName, record.Specification.Runtime, StringComparison.OrdinalIgnoreCase))
            throw new InvalidOperationException("Process identity changed; nothing stopped.");
        var handle = process.SafeHandle;
        process.Kill(true);
        await process.WaitForExitAsync(token);
        int? exitCode = GetExitCodeProcess(handle, out uint code) ? unchecked((int)code) : null;
        // The child owner alone finalizes run.json/index.html after draining output.
        // Stop records its own verified outcome instead of racing that publisher.
        string stopPath = Path.Combine(record.Directory, "stop.json");
        var receipt = new { stopped = record.Pid, id = record.Id, exitCode, finishedUtc = DateTime.UtcNow,
            cleanup = "Exact launcher-owned runtime stopped; cache and saves retained.", evidence = Path.Combine(record.Directory, "index.html"), stopReceipt = stopPath };
        LauncherJson.Write(stopPath, receipt);
        return LauncherJson.Text(receipt);
    }
    public Dictionary<string, string[]> Capabilities()
    {
        var record = Current();
        if (record is null || !IsRunning(record)) return [];
        var fields = ReadFields(Path.Combine(record.Control, "capabilities.txt"));
        if (!Match(fields, "token", record.Token) || !Match(fields, "pid", record.Pid.ToString())) return [];
        return fields;
    }
    public object Status()
    {
        var record = Current();
        return new { session = record, running = record is not null && IsRunning(record), capabilities = Capabilities(),
            liveReceipt = record is null ? null : ReadFields(Path.Combine(record.Control, "receipt.txt")),
            patchReceipt = record is null ? null : ReadFields(Path.Combine(record.Control, "patch-receipt.txt")) };
    }
    public async Task<string> ApplyLiveAsync(Dictionary<string, string> changes, TimeSpan timeout, CancellationToken token)
    {
        var record = RequireCurrent();
        var capabilities = Capabilities();
        if (!capabilities.TryGetValue("live", out var live)) throw new InvalidOperationException("Runtime has not advertised live controls. It may need a newer build or a rendered scene.");
        foreach (var key in changes.Keys) if (!live.Contains(key, StringComparer.Ordinal)) throw new InvalidOperationException($"{key} is not live in this session; save it and restart.");
        string id = Guid.NewGuid().ToString("N");
        string text = $"schema=1\nid={id}\ntoken={record.Token}\n" + string.Concat(changes.Select(p => $"set:{p.Key}={p.Value}\n"));
        return await RequestAsync(record, "request.txt", "receipt.txt", id, text, timeout, token);
    }
    private static string ReadControlText(string path) => File.Exists(path) ? LauncherJson.ReadText(path) : "";
    public static Dictionary<string, string[]> ReadFields(string path) => ParseFields(ReadControlText(path));
    private static Dictionary<string, string[]> ParseFields(string text)
    {
        if (text.Length > 65536) throw new InvalidDataException("Runtime receipt exceeds protocol limit.");
        return text.Split('\n').Select(l => l.TrimEnd('\r')).Where(l => l.Contains('=')).Select(l => l.Split('=', 2)).GroupBy(p => p[0], StringComparer.Ordinal).ToDictionary(g => g.Key, g => g.Select(p => p[1]).ToArray(), StringComparer.Ordinal);
    }
    public static bool Match(Dictionary<string, string[]> fields, string name, string expected) => fields.TryGetValue(name, out var values) && values.Length == 1 && values[0] == expected;
    private static bool IsControlReceipt(Dictionary<string, string[]> receipt, SessionRecord record, string id) =>
        Match(receipt, "schema", "1") && Match(receipt, "id", id) && Match(receipt, "token", record.Token) &&
        Match(receipt, "pid", record.Pid.ToString(System.Globalization.CultureInfo.InvariantCulture)) &&
        (Match(receipt, "status", "applied") || Match(receipt, "status", "rejected"));

    private static void ArchiveControl(SessionRecord record, string requestName, string receiptName, string id, string request, string receipt)
    {
        void SaveArchive(string name, string text)
        {
            string path = Path.Combine(record.Directory, name + "." + id);
            if (!File.Exists(path)) LauncherJson.AtomicText(path, text);
            else if (LauncherJson.ReadText(path) != text) throw new InvalidDataException("Existing control archive differs: " + name);
        }
        SaveArchive(requestName, request);
        SaveArchive(receiptName, receipt);
        SaveControlHistory(record);
    }

    public async Task<string> RequestAsync(SessionRecord record, string requestName, string receiptName, string id, string text, TimeSpan timeout, CancellationToken token)
    {
        Directory.CreateDirectory(record.Control);
        using var gate = new FileStream(Path.Combine(record.Control, "launcher.lock"), FileMode.OpenOrCreate, FileAccess.ReadWrite, FileShare.None);
        string requestPath = Path.Combine(record.Control, requestName), receiptPath = Path.Combine(record.Control, receiptName);
        string previousText = ReadControlText(requestPath);
        if (previousText.Length > 0)
        {
            var previous = ParseFields(previousText);
            if (!Match(previous, "schema", "1") || !Match(previous, "token", record.Token) ||
                !previous.TryGetValue("id", out var old) || old.Length != 1 || !Guid.TryParseExact(old[0], "N", out _))
                throw new InvalidDataException("Previous control request does not identify this session.");
            string oldReceiptText = ReadControlText(receiptPath);
            if (!IsControlReceipt(ParseFields(oldReceiptText), record, old[0]))
                throw new InvalidOperationException("A previous request is still pending. Wait for a present or restart the session before sending another.");
            ArchiveControl(record, requestName, receiptName, old[0], previousText, oldReceiptText);
        }
        if (!IsRunning(record)) throw new InvalidOperationException("Runtime changed before request publication.");
        LauncherJson.AtomicText(requestPath, text);
        var elapsed = Stopwatch.StartNew();
        while (true)
        {
            token.ThrowIfCancellationRequested();
            string receiptText = ReadControlText(receiptPath);
            var receipt = ParseFields(receiptText);
            if (IsControlReceipt(receipt, record, id))
            {
                string json = LauncherJson.Text(receipt);
                ArchiveControl(record, requestName, receiptName, id, text, receiptText);
                if (!Match(receipt, "status", "applied")) throw new InvalidOperationException("Runtime rejected request: " + json);
                return json;
            }
            if (!IsRunning(record)) throw new InvalidOperationException("Runtime exited before acknowledging the request.");
            TimeSpan remaining = timeout - elapsed.Elapsed;
            if (remaining <= TimeSpan.Zero)
                throw new PendingRequestException($"Request {id} is pending; no matching application receipt arrived. It may apply at a later present. Inspect status.");
            await Task.Delay(remaining < TimeSpan.FromMilliseconds(100) ? remaining : TimeSpan.FromMilliseconds(100), token);
        }
    }
}

public static class OwnedProcess
{
    public static async Task<int> RunAsync(ProcessStartInfo start, SessionRecord record, SessionStore sessions, Action<string> output,
        CancellationToken token, bool current, Func<Task>? ready = null,
        Func<StartupPrompt, CancellationToken, Task<StartupPromptChoice>>? prompt = null)
    {
        record.Arguments = start.ArgumentList.ToList();
        record.Environment = new(start.Environment.Where(p => p.Key.StartsWith("VICTORY_", StringComparison.Ordinal)).ToDictionary(p => p.Key, p => p.Value ?? ""), StringComparer.Ordinal);
        using var redirectedProcess = new Process { StartInfo = start };
        bool precache = record.Kind.StartsWith("precache-", StringComparison.Ordinal);
        using var capture = record.Kind == "play" || precache ? new PseudoConsoleProcess() : null;
        Process process = redirectedProcess;
        using var log = new StreamWriter(Path.Combine(record.Directory, "output.log"), false, new UTF8Encoding(false)) { AutoFlush = true };
        using var promptLifetime = CancellationTokenSource.CreateLinkedTokenSource(token);
        var sync = new object();
        var telemetry = new RunTelemetry();
        bool started = false;
        bool stopped = false;
        Exception? failure = null;
        void Line(string? line) { if (line is null) return; lock (sync) { log.WriteLine(line); telemetry.Add(line); RunEvidence.Observe(record, line); output(line); } }
        try
        {
            token.ThrowIfCancellationRequested();
            if (capture is not null)
            {
                if (record.Kind == "play" && !OperatingSystem.IsWindowsVersionAtLeast(10, 0, 17763))
                    throw new PlatformNotSupportedException("Play console capture requires Windows 10 version 1809 or later.");
                capture.Start(start, attachConsole: record.Kind == "play", ownTree: precache);
                process = capture.Process;
            }
            else if (!process.Start()) throw new IOException("Child process did not start.");
            started = true;
            Task stdout = Task.CompletedTask, stderr = Task.CompletedTask, native = Task.CompletedTask;
            StreamReader childOutput = capture?.Output ?? process.StandardOutput;
            StreamReader childError = capture?.Error ?? process.StandardError;
            Stream? stdin = null;
            void CloseInput() => Interlocked.Exchange(ref stdin, null)?.Dispose();
            async Task PumpPrompts(Stream input)
            {
                try { await StartupPrompts.PumpAsync(childOutput, input, record, Line, prompt, promptLifetime.Token); }
                finally { CloseInput(); }
            }
            try
            {
                if (capture is { HasConsole: true }) native = capture.PumpConsoleAsync(Line);
                if (start.RedirectStandardInput) stdin = capture?.Input ?? process.StandardInput.BaseStream;
                record.Pid = process.Id;
                record.ProcessStartedUtc = process.StartTime.ToUniversalTime();
                stdout = stdin is null ? Pump(childOutput, Line) : PumpPrompts(stdin);
                stderr = Pump(childError, Line);
                record.Cleanup = "Running; launcher owns this child.";
                sessions.Save(record);
                if (current) sessions.SetCurrent(record);
                if (ready is not null) await ready();
                await WaitForChildAsync(process.WaitForExitAsync(token), stdout, stderr, native);
            }
            finally
            {
                try
                {
                    await promptLifetime.CancelAsync();
                    CloseInput();
                }
                finally
                {
                    if (capture is { OwnsTree: true }) await capture.StopTreeAsync();
                    else await StopTreeAsync(process);
                    stopped = true;
                    if (capture is { HasConsole: true })
                    {
                        // ClosePseudoConsole can block on older Windows while the
                        // console flushes. Keep the independent drain running.
                        if (native.IsFaulted || native.IsCanceled) capture.ConsoleOutput.Dispose();
                        await Task.Run(capture.CloseConsole);
                    }
                    await Task.WhenAll(stdout, stderr, native);
                }
            }
            record.ExitCode = process.ExitCode; token.ThrowIfCancellationRequested(); return process.ExitCode;
        }
        catch (Exception error) { failure = error; record.Error = error.Message; throw; }
        finally
        {
            record.FinishedUtc = DateTime.UtcNow;
            if (stopped) record.ExitCode = process.ExitCode;
            record.Cleanup = stopped ? "Owned child stopped/exited; deployed files: none. Cache and saves retained."
                : started ? "Could not confirm child termination." : "Child did not start; deployed files: none.";
            try
            {
                try { RunEvidence.Complete(record); }
                catch (Exception evidenceError) when (evidenceError is IOException or UnauthorizedAccessException)
                { output("Native evidence collection: " + evidenceError.Message); }
                LauncherJson.Write(Path.Combine(record.Directory, "statistics.json"), telemetry.Snapshot());
                sessions.Save(record);
            }
            catch (Exception saveError) when (failure is not null && saveError is IOException or UnauthorizedAccessException)
            {
                output("Final run evidence could not be saved: " + saveError.Message);
            }
            output("Evidence: " + Path.Combine(record.Directory, "index.html"));
        }
    }
    internal static async Task StopTreeAsync(Process process)
    {
        if (process.HasExited) return;
        try { process.Kill(true); }
        catch (InvalidOperationException) when (process.HasExited) { }
        await process.WaitForExitAsync(CancellationToken.None);
    }

    private static async Task WaitForChildAsync(Task exited, params Task[] streams)
    {
        var running = streams.Append(exited).ToList();
        while (true)
        {
            Task completed = await Task.WhenAny(running);
            await completed;
            if (completed == exited) return;
            running.Remove(completed);
        }
    }

    private static async Task Pump(StreamReader reader, Action<string?> output)
    {
        while (await reader.ReadLineAsync() is { } line) output(line);
    }
}
