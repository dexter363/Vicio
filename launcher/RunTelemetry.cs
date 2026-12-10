using System.Globalization;
using System.Text.RegularExpressions;

namespace Victory.Launcher;

internal sealed class RunTelemetry
{
    private readonly Dictionary<string, Samples> metrics = new(StringComparer.Ordinal);
    private readonly Queue<RunEvent> events = new();
    public int HitchCount { get; private set; }
    private sealed class Samples { public double Min = double.PositiveInfinity, Max = double.NegativeInfinity, Sum; public int Count; }
    private static readonly Regex Values = new(@"\b([a-z][a-z0-9_]*)=(-?[0-9]+(?:\.[0-9]+)?)", RegexOptions.Compiled | RegexOptions.CultureInvariant);
    public void Add(string line, string source = "output.log")
    {
        if (line.Contains(" frame fps=", StringComparison.Ordinal))
            foreach (Match match in Values.Matches(line))
                if (double.TryParse(match.Groups[2].Value, NumberStyles.Float, CultureInfo.InvariantCulture, out double value) && double.IsFinite(value))
                {
                    string name = match.Groups[1].Value;
                    if (!metrics.TryGetValue(name, out var samples)) metrics[name] = samples = new();
                    samples.Min = Math.Min(samples.Min, value); samples.Max = Math.Max(samples.Max, value); samples.Sum += value; samples.Count++;
                }
        bool hitch = line.Contains("hitch", StringComparison.OrdinalIgnoreCase) && (line.Contains("ms=", StringComparison.Ordinal) || line.Contains("hitch snapshot saved", StringComparison.OrdinalIgnoreCase));
        string severity = line.Contains(" ERROR ", StringComparison.Ordinal) || line.StartsWith("Error:", StringComparison.OrdinalIgnoreCase) || line.Contains("panicked at", StringComparison.Ordinal) || line.Contains("unhandled exception", StringComparison.OrdinalIgnoreCase)
            ? "Error" : line.Contains(" WARN ", StringComparison.Ordinal) || line.Contains("[Warning]", StringComparison.Ordinal) ? "Warning" : hitch ? "Hitch" : source.StartsWith("failure-events", StringComparison.Ordinal) ? "Event" : "";
        if (line.Contains("[Error]", StringComparison.Ordinal)) severity = "Error";
        if (hitch) HitchCount++;
        if (severity.Length == 0) return;
        DateTime? timestamp = line.Length >= 20 && DateTime.TryParse(line.Split(' ', 2)[0], CultureInfo.InvariantCulture, DateTimeStyles.AdjustToUniversal, out DateTime parsed) ? parsed : null;
        events.Enqueue(new(timestamp, severity, line, source));
        if (events.Count > 1000) events.Dequeue();
    }
    public TelemetrySummary Snapshot() => new(metrics.Select(pair => new RunMetric(pair.Key, pair.Value.Min,
        pair.Value.Sum / pair.Value.Count, pair.Value.Max, pair.Key == "fps" ? "fps" : pair.Key == "ms" || pair.Key.EndsWith("_ms", StringComparison.Ordinal) ? "ms" : pair.Key.EndsWith("_mb", StringComparison.Ordinal) ? "MB" : "", pair.Value.Count)).ToArray(),
        events.ToArray(), HitchCount, "Statistics summarize captured runtime samples, not every frame. The event list retains the latest 1,000 matching log entries; full logs are kept.");
}
internal sealed record TelemetrySummary(IReadOnlyList<RunMetric> Metrics, IReadOnlyList<RunEvent> Events, int HitchCount, string Coverage);
