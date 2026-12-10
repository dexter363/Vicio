using System.Globalization;
using System.Text.Json;
using System.Text.Json.Serialization;
using System.Text.RegularExpressions;

namespace Victory.Launcher;

public sealed record LauncherProgress(string Operation, string Stage, string Message, double? Completed = null,
    double? Total = null, string Unit = "", string State = "running", long Refused = 0);

public static partial class OperationProgress
{
    private const string DownloadPrefix = "VICTORY-LAUNCHER-DOWNLOAD ";
    private static readonly JsonSerializerOptions DownloadWire = new()
    {
        PropertyNamingPolicy = JsonNamingPolicy.CamelCase,
        RespectRequiredConstructorParameters = true,
        UnmappedMemberHandling = JsonUnmappedMemberHandling.Disallow,
        AllowDuplicateProperties = false
    };

    private sealed record DownloadRecord(int Schema, string Message, long Completed, long? Total);

    internal static LauncherProgress? ParseDownload(string kind, string line)
    {
        if (!line.StartsWith(DownloadPrefix, StringComparison.Ordinal)) return null;
        ReadOnlySpan<char> payload = line.AsSpan(DownloadPrefix.Length);
        if (payload.Length > 4096) throw new InvalidDataException("SDK download progress record is too large.");
        DownloadRecord? record;
        try { record = JsonSerializer.Deserialize<DownloadRecord>(payload, DownloadWire); }
        catch (JsonException error) { throw new InvalidDataException("Invalid SDK download progress record.", error); }
        if (record is null || record.Schema != 1 || string.IsNullOrWhiteSpace(record.Message) ||
            record.Message.Any(char.IsControl) || record.Completed < 0 || record.Total is <= 0 || record.Completed > record.Total)
            throw new InvalidDataException("SDK download progress has invalid counts or text.");
        return new("download", kind, record.Message, record.Completed, record.Total, "bytes");
    }

    public static Action<string> RoutePrecache(Action<string> output, Action<LauncherProgress>? progress, Action<LauncherProgress>? observe = null)
    {
        if (progress is null && observe is null) return output;
        return line =>
        {
            if (ParsePrecache(line) is { } update)
            {
                observe?.Invoke(update);
                if (progress is not null)
                {
                    progress(update);
                    if (PipelineResult().IsMatch(line) || LibraryResult().IsMatch(line)) output(line);
                }
                else output(line);
            }
            else output(line);
        };
    }

    public static LauncherProgress? ParsePrecache(string line)
    {
        if (line.StartsWith("Preloading shaders:", StringComparison.Ordinal) ||
            line.StartsWith("The shader cache has no pipelines made for this version:", StringComparison.Ordinal))
            return new("precache", "shaders", line);
        if (line.StartsWith("Shaders preloaded in ", StringComparison.Ordinal) &&
            line.EndsWith(" min. Starting the game.", StringComparison.Ordinal))
            return new("precache", "preload", line, State: "completed");
        if (line.StartsWith("The preload stopped (", StringComparison.Ordinal) ||
            line.StartsWith("The preload did not start (", StringComparison.Ordinal))
            return new("precache", "preload", line, State: "failed");

        if (line.StartsWith("Indexing pipeline books", StringComparison.Ordinal))
            return new("precache", "indexing", line);
        Match shaderWork = ShaderWork().Match(line);
        if (Count(shaderWork, 2) is { } checkedShaders && Count(shaderWork, 5) is { } refused)
            return new("precache", "shaders", line, checkedShaders, Unit: "shaders checked", Refused: refused);
        Match shaderCount = ShaderCount().Match(line);
        if (Count(shaderCount, 1) is { } shaders)
            return new("precache", "shaders", line, shaders, Unit: "shaders", Refused: Count(shaderCount, 2) ?? 0);
        if (Count(PipelinePlan().Match(line), 1) is { } pipelines)
            return new("precache", "pipelines", line, 0, pipelines, "pipelines");
        if (Count(LibraryPlan().Match(line), 1) is { } library)
            return new("precache", "library", line, 0, library, "pipelines");

        Match summary = PipelineResult().Match(line);
        if (Count(summary, 1) is { } attempted && Count(summary, 2) is { } noHost &&
            Count(summary, 3) is { } ended && noHost <= attempted && ended <= attempted - noHost)
            return new("precache", "pipelines", line, attempted, Unit: "pipelines attempted", Refused: noHost + ended);
        Match libraryResult = LibraryResult().Match(line);
        if (Count(libraryResult, 1) is { } made && Count(libraryResult, 2) is { } expected && made <= expected)
            return new("precache", "library", line, made, expected, "pipelines", Refused: expected - made);
        Match build = PipelineCount().Match(line);
        if (Count(build, 1) is { } completed && Count(build, 2) is { } total && completed <= total)
            return new("precache", build.Groups[3].Success ? "library" : "pipelines", line, completed, total, "pipelines");
        return null;
    }

    private static long? Count(Match match, int group) =>
        match.Success && long.TryParse(match.Groups[group].ValueSpan, NumberStyles.None, CultureInfo.InvariantCulture, out long count)
            ? count : null;

    [GeneratedRegex(@"^([0-9]+) shaders in the cache, (?:([0-9]+) do not translate, )?[0-9]+ s$")]
    private static partial Regex ShaderCount();
    [GeneratedRegex(@"^Shaders: ([0-9]+) attempted, ([0-9]+) checked, ([0-9]+) cached, ([0-9]+) translated, ([0-9]+) refused, ([0-9]+) non-program, [0-9]+(?:\.[0-9]+)? s$")]
    private static partial Regex ShaderWork();
    [GeneratedRegex(@"^[0-9]+ pipelines known, [0-9]+ made before \([^)]*\), [0-9]+ bad; ([0-9]+) to make, [0-9]+ processes$")]
    private static partial Regex PipelinePlan();
    [GeneratedRegex(@"^into the pipeline library: ([0-9]+) pipelines \(loading and slow ones\), [0-9]+ threads$")]
    private static partial Regex LibraryPlan();
    [GeneratedRegex(@"^([0-9]+) of ([0-9]+)( in the (?:pipeline )?library)?(?:, | in )[0-9]+ s$")]
    private static partial Regex PipelineCount();
    [GeneratedRegex(@"^([0-9]+) attempted in [0-9]+ s \([0-9]+ made, ([0-9]+) have no host pipeline, ([0-9]+) ended their process\);")]
    private static partial Regex PipelineResult();
    [GeneratedRegex(@"^([0-9]+) of ([0-9]+) in the pipeline library in [0-9]+ s$")]
    private static partial Regex LibraryResult();
}
