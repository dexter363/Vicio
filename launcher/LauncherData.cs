namespace Victory.Launcher;

public sealed record VariableDefinition(string Name, string DefaultValue, string Description);
public sealed record SessionOverview(bool Running, bool Busy, string Description, string Runtime, IReadOnlyList<string> LiveVariables);
public sealed record RunSummary(string Id, string Directory, string Kind, DateTime StartedUtc, DateTime? FinishedUtc,
    int? ExitCode, string RuntimeSha256, string? Error);
public sealed record RunEvent(DateTime? Timestamp, string Severity, string Message, string Source);
public sealed record RunMetric(string Name, double Minimum, double Average, double Maximum, string Unit, int Samples);
public sealed record RunArtifact(string Name, string Path, string Kind, long Bytes);
public sealed record RunReport(RunSummary Summary, IReadOnlyList<RunEvent> Events, IReadOnlyList<RunMetric> Metrics,
    IReadOnlyList<RunArtifact> Artifacts, IReadOnlyList<string> Screenshots, int HitchCount, string Coverage);
public sealed record GraphicsChoice(string Value, string Label);
public sealed record GraphicsOption(string Key, string Name, string Group, string Editor,
    IReadOnlyList<GraphicsChoice> Choices, double? Minimum = null, double? Maximum = null, double? Step = null,
    string Unit = "", bool Live = false);
public sealed record StorageLocations(string CacheDirectory, string SettingsXml, string SavesDirectory, string PersistentStorageDirectory = "");
public sealed record SaveItem(string Name, string Path, DateTime LastWriteUtc, long Bytes, bool IsDirectory);
public sealed record XmlSetting(string Key, string Group, string Name, string Value);
