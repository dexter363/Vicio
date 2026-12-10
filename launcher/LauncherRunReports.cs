using System.IO.Compression;

namespace Victory.Launcher;

public sealed partial class LauncherCommands
{
    public IReadOnlyList<RunSummary> ReadRunHistory()
    {
        string root = Sessions().Runs;
        if (!Directory.Exists(root)) return [];
        return Directory.EnumerateDirectories(root).OrderDescending().Take(100).Select(directory =>
        {
            try { return Summary(LauncherJson.Read<SessionRecord>(Path.Combine(directory, "run.json")), directory); }
            catch (Exception error) when (error is IOException or System.Text.Json.JsonException or InvalidDataException)
            { return new RunSummary(Path.GetFileName(directory), directory, "Unreadable record", Directory.GetCreationTimeUtc(directory), null, null, "", error.Message); }
        }).ToArray();
    }
    public Task<RunReport> ReadRunReportAsync(string directory, CancellationToken token) => Task.Run(() =>
    {
        directory = RequireRun(directory);
        var record = LauncherJson.Read<SessionRecord>(Path.Combine(directory, "run.json"));
        var telemetry = new RunTelemetry();
        string output = Path.Combine(directory, "output.log");
        string statistics = Path.Combine(directory, "statistics.json");
        if (File.Exists(output) && !File.Exists(statistics))
        {
            using var file = new FileStream(output, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete);
            using var reader = new StreamReader(file);
            while (reader.ReadLine() is { } line) { token.ThrowIfCancellationRequested(); telemetry.Add(line); }
        }
        var files = SafeFiles(directory).ToArray();
        foreach (string failure in files.Where(file => Path.GetFileName(file).StartsWith("failure-events-", StringComparison.Ordinal)))
            foreach (string line in File.ReadLines(failure)) { token.ThrowIfCancellationRequested(); telemetry.Add(line, Path.GetFileName(failure)); }
        var summary = telemetry.Snapshot();
        if (File.Exists(statistics))
        {
            var captured = LauncherJson.Read<TelemetrySummary>(statistics);
            summary = captured with { Events = captured.Events.Concat(summary.Events).TakeLast(1000).ToArray() };
        }
        var artifacts = files.Select(file => new RunArtifact(Path.GetRelativePath(directory, file), file, ArtifactKind(file), new FileInfo(file).Length)).ToArray();
        return new RunReport(Summary(record, directory), summary.Events, summary.Metrics, artifacts,
            artifacts.Where(file => file.Kind == "Screenshot").Select(file => file.Path).ToArray(), summary.HitchCount, summary.Coverage);
    }, token);
    public Task<string> ExportRunAsync(string directory, string zip, CancellationToken token) => Task.Run(() =>
    {
        directory = RequireRun(directory);
        if (IsWithin(zip, directory)) throw new InvalidDataException("Save the ZIP outside the run folder.");
        return WriteArchive(zip, token, archive =>
        {
            foreach (string file in SafeFiles(directory)) { token.ThrowIfCancellationRequested(); archive.CreateEntryFromFile(file, Path.GetRelativePath(directory, file).Replace('\\', '/'), CompressionLevel.Fastest); }
        });
    }, token);
    private string RequireRun(string directory)
    {
        directory = Path.GetFullPath(directory);
        string root = Sessions().Runs;
        if (!IsWithin(directory, root) || !SamePath(Path.GetDirectoryName(directory)!, root) || !Directory.Exists(directory)) throw new InvalidDataException("Choose a recorded run from this launcher home.");
        EnsurePlainTree(directory);
        return directory;
    }
    private static RunSummary Summary(SessionRecord record, string directory) => new(record.Id, directory, record.Kind, record.StartedUtc,
        record.FinishedUtc, record.ExitCode, record.RuntimeSha256, record.Error);
    private static string ArtifactKind(string path) => Path.GetExtension(path).ToLowerInvariant() switch
    {
        ".png" or ".jpg" or ".jpeg" or ".bmp" => "Screenshot",
        ".dmp" or ".mdmp" => "Crash dump",
        _ when Path.GetFileName(path).Contains("crash", StringComparison.OrdinalIgnoreCase) => "Crash log",
        _ when Path.GetFileName(path).StartsWith("failure-events", StringComparison.Ordinal) => "Failure events",
        ".log" or ".txt" => "Log",
        ".json" => "Record",
        _ => "Artifact"
    };
}
