using System.Diagnostics;
using System.IO;
using System.IO.Compression;
using System.Text.Json;
using System.Xml.Linq;
using Victory.Launcher;

internal static class LauncherWorkflowTests
{
    public static async Task RunAsync(string root)
    {
        string evidence = Path.GetFullPath(root);
        Directory.CreateDirectory(evidence);
        string temporary = Directory.CreateTempSubdirectory("vicio-workflow-").FullName;
        var suite = new Suite(evidence, temporary);
        try
        {
            await suite.CaseAsync("variable catalog and command line", suite.VariablesAndArgumentsAsync);
            await suite.CaseAsync("F1 settings", suite.GraphicsAsync);
            await suite.CaseAsync("native XML settings", suite.XmlAsync);
            await suite.CaseAsync("cache clear", suite.CacheAsync);
            await suite.CaseAsync("cache confirmation boundaries", suite.CacheBoundariesAsync);
            await suite.CaseAsync("save ZIP", suite.SavesAsync);
            await suite.CaseAsync("save destination link", suite.SaveLinkedParentAsync);
            await suite.CaseAsync("plugin toggles", suite.PluginsAsync);
            await suite.CaseAsync("run report and ZIP", suite.RunReportAsync);
            if (suite.IsStagedInstall)
            {
                await suite.CaseAsync("local plugin copy", suite.LocalPluginsAsync);
                await suite.CaseAsync("patch import", suite.PatchesAsync);
            }
            else Console.WriteLine("SKIP install-writing cases require an isolated fixture installation.");
        }
        finally
        {
            string target = Path.GetFullPath(temporary);
            if (!Path.GetDirectoryName(target)!.Equals(Path.TrimEndingDirectorySeparator(Path.GetTempPath()), StringComparison.OrdinalIgnoreCase) ||
                !Path.GetFileName(target).StartsWith("vicio-workflow-", StringComparison.Ordinal))
                throw new InvalidOperationException("Temporary test cleanup target changed.");
            Directory.Delete(target, true);
            LauncherJson.Write(Path.Combine(evidence, "workflow-result.json"), new
            {
                process = Environment.ProcessId, executable = Environment.ProcessPath, installWritingCases = suite.IsStagedInstall,
                checks = suite.Checks, failures = suite.Failures, temporary, cleanup = !Directory.Exists(target),
                gameStarted = false, recycleBinMutation = false
            });
        }
        if (suite.Failures.Count != 0) throw new Exception($"{suite.Failures.Count} launcher workflow group(s) failed.");
        Console.WriteLine($"PASS {suite.Checks.Count} launcher workflow checks");
    }

    private sealed class Suite(string evidence, string temporary)
    {
        public List<string> Checks { get; } = [];
        public List<string> Failures { get; } = [];

        public bool IsStagedInstall
        {
            get
            {
                string install = Path.GetFullPath(AppContext.BaseDirectory);
                string root = Path.TrimEndingDirectorySeparator(Path.GetTempPath()) + Path.DirectorySeparatorChar;
                return install.StartsWith(root, StringComparison.OrdinalIgnoreCase) &&
                    Path.GetFileName(Path.TrimEndingDirectorySeparator(install)).StartsWith("vicio-workflow-install-", StringComparison.Ordinal) &&
                    File.Exists(Path.Combine(install, "workflow-fixture-owner.txt"));
            }
        }

        public async Task CaseAsync(string name, Func<Fixture, Task> run)
        {
            try
            {
                var fixture = new Fixture(Path.Combine(temporary, name));
                await run(fixture);
            }
            catch (Exception error)
            {
                string failure = $"{name}: {error}";
                Failures.Add(failure);
                Console.Error.WriteLine("FAIL " + failure);
            }
        }

        private void Check(bool condition, string label)
        {
            if (!condition) throw new Exception(label);
            Checks.Add(label);
            Console.WriteLine("PASS " + label);
        }

        private async Task RejectAsync<T>(Func<Task> attempt, string label, string? expectedMessage = null) where T : Exception
        {
            try { await attempt(); }
            catch (T error)
            {
                Check(expectedMessage is null || error.Message.Contains(expectedMessage, StringComparison.OrdinalIgnoreCase), label);
                return;
            }
            throw new Exception($"Expected {typeof(T).Name}: {label}");
        }

        public async Task VariablesAndArgumentsAsync(Fixture f)
        {
            Check(VariableCatalog.Load(f.Root).Count == 0, "Missing variables.txt is optional");
            string catalog = Path.Combine(f.Root, VariableCatalog.FileName);
            await File.WriteAllTextAsync(catalog,
                "# First explanation\n# second line\nVICTORY_ALPHA = first=literal\n\n# Empty default\nVICTORY_BETA\nVICTORY_ALPHA=last\n");
            var definitions = VariableCatalog.Load(f.Root);
            Check(definitions.Count == 2 && definitions[0] is { Name: "VICTORY_ALPHA", DefaultValue: "last" } &&
                definitions[1] is { Name: "VICTORY_BETA", DefaultValue: "", Description: "Empty default" },
                "Catalog resolves duplicates, comments and optional defaults");
            await File.AppendAllTextAsync(catalog, "# Launcher transport\nVICTORY_CONTROL_TOKEN=separate\n");
            await RejectAsync<InvalidDataException>(() => Task.Run(() => VariableCatalog.Load(f.Root)),
                "Catalog rejects managed variables with line context", "variables.txt, line 9");
            var managed = await f.ExecuteAsync("settings", "set", "VICTORY_LAUNCHER_PROMPTS=stdio");
            Check(managed.Code != 0 && managed.Output.Contains("managed by the launcher", StringComparison.Ordinal),
                "CLI settings reject managed transport variables");

            var config = f.ReadConfig();
            config.Profiles["Default"].Arguments.Add("legacy-token");
            f.SaveConfig(config);
            var legacy = await f.ResolveAsync();
            Check(legacy.Arguments.SequenceEqual(["legacy-token"]), "Existing argument list still resolves when raw text is unset");
            const string raw = """
"two words" "say \"hello\"" "C:\folder with space\\" "" & | > < * %TEMP%
""";
            string[] expected = ["two words", "say \"hello\"", "C:\\folder with space\\", "", "&", "|", ">", "<", "*", "%TEMP%"];
            var saved = await f.ExecuteAsync("profile", "arguments", "Default", "--command-line", raw);
            Check(saved.Code == 0, "Save raw Windows command line");
            var resolved = await f.ResolveAsync("--", "+literalCli");
            Check(resolved.Arguments.SequenceEqual(expected.Append("+literalCli")), "Quoted paths, empty argument and metacharacters remain literal");
            var start = resolved.PlayStartInfo(resolved.Variables, [], includeTitleArguments: true);
            Check(!start.UseShellExecute && start.ArgumentList.Skip(start.ArgumentList.IndexOf("--") + 1).SequenceEqual(resolved.Arguments),
                "Runtime receives original argument vector without shell interpretation");

            var refused = await f.ExecuteAsync("profile", "arguments", "Default", "--command-line", "bad\nanother");
            Check(refused.Code != 0 && f.ReadConfig().Profiles["Default"].GameCommandLine == raw, "Invalid argument text preserves saved profile");
            foreach (string literal in new[] { "--config", "--", "&" })
            {
                var rawResult = await f.ExecuteProgramAsync("profile", "arguments", "Default", "--command-line", literal);
                Check(rawResult.Code == 0 && (await f.ResolveAsync()).Arguments.SequenceEqual([literal]),
                    "Product CLI retains command-line literal " + literal);
            }
            var cleared = await f.ExecuteProgramAsync("profile", "arguments", "Default", "--command-line", "");
            Check(cleared.Code == 0 && (await f.ResolveAsync()).Arguments.Count == 0 &&
                f.ReadConfig().Profiles["Default"].Arguments.Count == 0, "Clearing raw command line cannot resurrect legacy arguments");
        }

        public async Task GraphicsAsync(Fixture f)
        {
            string file = Path.Combine(f.Home, "victory-settings.txt");
            const string original = "# retained comment\r\nVICTORY_FPS_LINE=1\r\n future raw text \r\nVICTORY_UNKNOWN=unparsed=keep\r\nVICTORY_PERF_GRAPH=1\r\n";
            await File.WriteAllTextAsync(file, original);
            var config = f.ReadConfig();
            config.Profiles["Default"].Variables["VICTORY_FPS_LINE"] = "0";
            config.Profiles["Default"].Variables["VICTORY_PANEL"] = "1";
            f.SaveConfig(config);
            Check(f.Commands.ReadGraphicsSettings()["VICTORY_FPS_LINE"] == "0", "Graphics reads the effective profile override");
            await f.Commands.SaveGraphicsSettingsAsync(new Dictionary<string, string> { ["VICTORY_FPS_LINE"] = "1" }, CancellationToken.None);
            Check(await File.ReadAllTextAsync(file) == original, "F1 dirty save preserves unknown lines, comments and line endings");
            var profile = f.ReadConfig().Profiles["Default"];
            Check(!profile.Variables.ContainsKey("VICTORY_FPS_LINE") && profile.Variables["VICTORY_PANEL"] == "1" &&
                f.Commands.ReadGraphicsSettings()["VICTORY_FPS_LINE"] == "1", "F1 dirty save clears only the saved key's override");
            await RejectAsync<InvalidDataException>(() => f.Commands.SaveGraphicsSettingsAsync(
                new Dictionary<string, string> { ["VICTORY_FPS_LINE"] = "7" }, CancellationToken.None), "Invalid F1 value rejected");
            Check(await File.ReadAllTextAsync(file) == original, "Rejected F1 value preserves settings file");
        }

        public async Task XmlAsync(Fixture f)
        {
            const string original = """
<?xml version="1.0" encoding="utf-8"?>
<Settings xmlns="urn:fixture">
  <!--keep this comment-->
  <Video><Resolution value="1080" unit="p" /><Quality>low</Quality></Video>
  <Extension extra="alpha"><Unknown>retain</Unknown></Extension>
</Settings>
""";
            Directory.CreateDirectory(Path.GetDirectoryName(f.SettingsXml)!);
            await File.WriteAllTextAsync(f.SettingsXml, original);
            Check(f.Commands.ReadStorageLocations().SettingsXml == f.SettingsXml, "Native XML discovered under parsed TitleId storage");
            var values = f.Commands.ReadGameSettingsXml();
            string resolution = values.Single(value => value.Name == "Resolution").Key;
            string quality = values.Single(value => value.Name == "Quality").Key;
            await f.Commands.SaveGameSettingsXmlAsync(new Dictionary<string, string>
            {
                [resolution] = "1440", [quality] = "high<&"
            }, CancellationToken.None);
            XDocument result = XDocument.Load(f.SettingsXml, LoadOptions.PreserveWhitespace);
            XElement Find(string name) => result.Descendants().Single(element => element.Name.LocalName == name);
            Check(Find("Resolution").Attribute("value")!.Value == "1440" && Find("Resolution").Attribute("unit")!.Value == "p" &&
                Find("Quality").Value == "high<&", "Native XML attribute and text updates preserve sibling values");
            Check(Find("Unknown").Value == "retain" && Find("Extension").Attribute("extra")!.Value == "alpha" &&
                result.DescendantNodes().OfType<XComment>().Any(comment => comment.Value == "keep this comment"), "Native XML saves preserve unknown structure, namespace and comments");
            string backup = Directory.GetFiles(Path.GetDirectoryName(f.SettingsXml)!, "settings.xml.vicio-backup-*").Single();
            Check(await File.ReadAllTextAsync(backup) == original, "Native XML backup contains exact original text");
            await RejectAsync<InvalidDataException>(() => f.Commands.SaveGameSettingsXmlAsync(
                new Dictionary<string, string> { [quality + "-stale"] = "unsafe" }, CancellationToken.None), "Stale XML key rejected");
            Check(f.Commands.ReadGameSettingsXml().Single(value => value.Key == quality).Value == "high<&", "Rejected XML edit preserves saved values");
        }

        public async Task CacheAsync(Fixture f)
        {
            string defaultCache = Path.Combine(f.Home, "cache");
            string configured = Path.Combine(f.Game, "chosen cache");
            string marker = Path.Combine(configured, "nested", "shader.bin");
            string unrelated = Path.Combine(defaultCache, "default.bin");
            Directory.CreateDirectory(Path.GetDirectoryName(marker)!);
            Directory.CreateDirectory(defaultCache);
            await File.WriteAllTextAsync(marker, "configured");
            await File.WriteAllTextAsync(unrelated, "retain");
            var config = f.ReadConfig();
            config.Profiles["Default"].Variables["VICTORY_CACHE_DIR"] = "chosen cache";
            f.SaveConfig(config);
            Check(f.Commands.ReadStorageLocations().CacheDirectory == configured, "Cache path resolves from configured profile relative to game");
            await RejectAsync<InvalidOperationException>(() => f.Commands.ClearCacheAsync(CancellationToken.None, defaultCache),
                "Cache clear rechecks the confirmed path", "path changed");
            Check(File.Exists(marker) && File.Exists(unrelated), "Stale cache confirmation preserves both trees");

            using (f.Sessions.AcquireRun())
            {
                await RejectAsync<IOException>(() => f.Commands.ClearCacheAsync(CancellationToken.None, configured),
                    "Cache clear rejects a preparation owner");
            }
            using var process = Process.GetCurrentProcess();
            var owned = f.Sessions.Create("fixture-running-guard", new LaunchSpecification { Runtime = process.MainModule!.FileName });
            owned.Pid = process.Id;
            owned.ProcessStartedUtc = process.StartTime.ToUniversalTime();
            f.Sessions.Save(owned);
            f.Sessions.SetCurrent(owned);
            await RejectAsync<InvalidOperationException>(() => f.Commands.ClearCacheAsync(CancellationToken.None, configured),
                "Cache clear rejects its running session", "running game");
            File.Delete(Path.Combine(f.Sessions.Root, "current.json"));
            Check(File.Exists(marker), "Cache ownership guard preserves selected bytes");
            string ownRuntime = config.Runtime;
            config.Runtime = process.MainModule.FileName;
            f.SaveConfig(config);
            await RejectAsync<InvalidOperationException>(() => f.Commands.ClearCacheAsync(CancellationToken.None, configured),
                "Cache clear detects running runtime without a launcher record", "running runtime");
            config.Runtime = ownRuntime;
            f.SaveConfig(config);
            await f.Commands.ClearCacheAsync(CancellationToken.None, configured);
            Check(Directory.Exists(configured) && !Directory.EnumerateFileSystemEntries(configured).Any() &&
                await File.ReadAllTextAsync(unrelated) == "retain", "Cache clear removes only configured cache contents");

            config.Profiles["Default"].Variables["VICTORY_CACHE_DIR"] = f.Home;
            f.SaveConfig(config);
            await RejectAsync<InvalidOperationException>(() => f.Commands.ClearCacheAsync(CancellationToken.None, f.Home),
                "Cache clear rejects launcher home overlap", "overlaps");
            Check(File.Exists(unrelated), "Home overlap guard retains persistent data");
        }

        public async Task CacheBoundariesAsync(Fixture f)
        {
            var config = f.ReadConfig();
            string settingsDirectory = Path.GetDirectoryName(f.SettingsXml)!;
            Directory.CreateDirectory(settingsDirectory);
            const string originalSettings = "<game><quality>high</quality></game>";
            await File.WriteAllTextAsync(f.SettingsXml, originalSettings);
            string homeWithSeparator = f.Home + Path.DirectorySeparatorChar;
            config.Profiles["Default"].Variables["VICTORY_CACHE_DIR"] = homeWithSeparator;
            f.SaveConfig(config);
            await RejectAsync<InvalidOperationException>(() => f.Commands.ClearCacheAsync(CancellationToken.None, homeWithSeparator),
                "Cache clear rejects launcher home with a trailing separator");
            Check(await File.ReadAllTextAsync(f.SettingsXml) == originalSettings, "Trailing separator overlap preserves settings");

            config.Profiles["Default"].Variables["VICTORY_CACHE_DIR"] = settingsDirectory;
            f.SaveConfig(config);
            await RejectAsync<InvalidOperationException>(() => f.Commands.ClearCacheAsync(CancellationToken.None, settingsDirectory),
                "Cache clear rejects a directory containing native settings");
            Check(await File.ReadAllTextAsync(f.SettingsXml) == originalSettings, "Cache overlap guard retains native settings bytes");
        }

        public async Task SavesAsync(Fixture f)
        {
            string container = Path.Combine(f.Saves, "uid", "scid", "container");
            string first = Path.Combine(container, "storage.bin");
            string nested = Path.Combine(container, "nested", "record.dat");
            Directory.CreateDirectory(Path.GetDirectoryName(nested)!);
            byte[] a = [0, 1, 255, 13, 10, 128], b = [16, 0, 32, 64];
            await File.WriteAllBytesAsync(first, a);
            await File.WriteAllBytesAsync(nested, b);
            var save = f.Commands.ReadSaveGames().Single();
            Check(save.Path == container && save.Bytes == a.Length + b.Length, "Save enumeration groups UID, SCID and container");

            string zip = Path.Combine(evidence, "save-roundtrip.zip");
            Check(await f.Commands.ExportSaveAsync(container, zip, CancellationToken.None) == zip, "Export save ZIP with its container identity");
            await RejectAsync<IOException>(() => f.Commands.ImportSaveAsync(zip, CancellationToken.None),
                "Save import rejects an existing container", "already exists");
            Check((await File.ReadAllBytesAsync(first)).SequenceEqual(a), "Save collision leaves existing bytes intact");

            var config = f.ReadConfig();
            config.SavesDirectory = Path.Combine(f.Root, "imported saves");
            f.SaveConfig(config);
            await f.Commands.ImportSaveAsync(zip, CancellationToken.None);
            string imported = Path.Combine(config.SavesDirectory, "uid", "scid", "container");
            Check((await File.ReadAllBytesAsync(Path.Combine(imported, "storage.bin"))).SequenceEqual(a) &&
                (await File.ReadAllBytesAsync(Path.Combine(imported, "nested", "record.dat"))).SequenceEqual(b), "Imported save payloads match original bytes");

            string escapedManifest = Path.Combine(evidence, "save-bad-manifest.zip");
            SaveArchive(escapedManifest, "../outside/container", ("save/test.bin", a));
            await RejectAsync<InvalidDataException>(() => f.Commands.ImportSaveAsync(escapedManifest, CancellationToken.None),
                "Save import rejects traversal in manifest");
            string escapedEntry = Path.Combine(evidence, "save-bad-entry.zip");
            SaveArchive(escapedEntry, "uid/scid/separate", ("save/first.bin", a), ("save/../escaped.bin", b));
            await RejectAsync<InvalidDataException>(() => f.Commands.ImportSaveAsync(escapedEntry, CancellationToken.None),
                "Save import rejects traversal in ZIP entries");
            Check(!File.Exists(Path.Combine(config.SavesDirectory, "escaped.bin")) &&
                !Directory.Exists(Path.Combine(config.SavesDirectory, "uid", "scid", "separate")) &&
                !Directory.EnumerateDirectories(config.SavesDirectory, ".vicio-import-*").Any(), "Rejected import clears owned staging and publishes nothing");
            string foreignTitle = Path.Combine(evidence, "save-other-title.zip");
            SaveArchive(foreignTitle, "uid/scid/foreign", "0000FFFF", ("save/test.bin", b));
            await RejectAsync<InvalidDataException>(() => f.Commands.ImportSaveAsync(foreignTitle, CancellationToken.None),
                "Save archive rejects a different title ID", "title");
            Check(!Directory.Exists(Path.Combine(config.SavesDirectory, "uid", "scid", "foreign")),
                "Wrong-title ZIP publishes nothing");

            string duplicate = Path.Combine(evidence, "save-duplicate-entry.zip");
            SaveArchive(duplicate, "uid/scid/duplicate", ("save/collision.bin", a), ("save/collision.bin", b));
            await RejectAsync<IOException>(() => f.Commands.ImportSaveAsync(duplicate, CancellationToken.None),
                "Save archive rejects duplicate payload paths");
            Check(!Directory.Exists(Path.Combine(config.SavesDirectory, "uid", "scid", "duplicate")) &&
                !Directory.EnumerateDirectories(config.SavesDirectory, ".vicio-import-*").Any(),
                "Duplicate ZIP payload rejection leaves no container or staging");
            string badDelete = Path.Combine(f.Root, "nonexistent container");
            await RejectAsync<InvalidDataException>(() => f.Commands.DeleteSaveAsync(badDelete, CancellationToken.None),
                "Save Delete refuses a nonexistent path outside the configured save root");
        }

        public async Task SaveLinkedParentAsync(Fixture f)
        {
            string outside = Path.Combine(f.Root, "outside saves");
            string link = Path.Combine(f.Saves, "uid");
            Directory.CreateDirectory(outside);
            Directory.CreateDirectory(f.Saves);
            try { Directory.CreateSymbolicLink(link, outside); }
            catch (IOException error) when ((error.HResult & 0xFFFF) is 5 or 1314)
            {
                Console.WriteLine("SKIP save destination link requires directory-link permission.");
                return;
            }

            try
            {
                string source = Path.Combine(evidence, "save-linked-parent.zip");
                SaveArchive(source, "uid/scid/container", ("save/fixture.bin", new byte[] { 1, 2, 3 }));
                await RejectAsync<IOException>(() => f.Commands.ImportSaveAsync(source, CancellationToken.None),
                    "Save import rejects a linked destination parent", "Linked filesystem");
                Check(!Directory.EnumerateFileSystemEntries(outside).Any() &&
                    !Directory.EnumerateDirectories(f.Saves, ".vicio-import-*").Any(), "Rejected linked import creates no payload outside the save root");
            }
            finally { Directory.Delete(link); }
        }

        private static void SaveArchive(string path, string save, params (string Name, byte[] Data)[] entries) =>
            SaveArchive(path, save, "0000ABCD", entries);

        private static void SaveArchive(string path, string save, string titleId, params (string Name, byte[] Data)[] entries)
        {
            using var archive = ZipFile.Open(path, ZipArchiveMode.Create);
            using (Stream metadata = archive.CreateEntry("vicio-save.json").Open())
                JsonSerializer.Serialize(metadata, new { schema = 1, relativePath = save, titleId });
            foreach (var (name, data) in entries)
            {
                using Stream item = archive.CreateEntry(name).Open();
                item.Write(data);
            }
        }

        public async Task PluginsAsync(Fixture f)
        {
            string folder = Path.Combine(f.Game, "plugins");
            Directory.CreateDirectory(folder);
            foreach (string name in new[] { "workflow-dll.dll", "workflow-asi.asi" })
            {
                string path = Path.Combine(folder, name);
                string disabled = path + ".disabled";
                await File.WriteAllTextAsync(path, "original " + name);
                Check(f.Commands.ReadPlugins().Any(plugin => plugin.Path == path && plugin.Enabled), $"List current {name}");
                await f.Commands.SetPluginEnabledAsync(path, false, CancellationToken.None);
                Check(!File.Exists(path) && File.Exists(disabled) && !f.Commands.ReadPlugins().Single(plugin => plugin.Key == path).Enabled,
                    $"Disable {name} using its disabled suffix");
                await f.Commands.SetPluginEnabledAsync(disabled, true, CancellationToken.None);
                Check(!File.Exists(disabled) && await File.ReadAllTextAsync(path) == "original " + name,
                    $"Re-enable {name} without changing payload bytes");
                await File.WriteAllTextAsync(disabled, "colliding " + name);
                await RejectAsync<IOException>(() => f.Commands.SetPluginEnabledAsync(path, false, CancellationToken.None),
                    $"Reject disabled target collision for {name}", "No file was overwritten");
                Check(await File.ReadAllTextAsync(path) == "original " + name && await File.ReadAllTextAsync(disabled) == "colliding " + name &&
                    f.ReadConfig().PluginStates[path], $"Conflicting {name} keeps both files and prior setting");
            }
        }

        public async Task RunReportAsync(Fixture f)
        {
            var record = f.Sessions.Create("workflow-run", new LaunchSpecification { Runtime = f.Runtime });
            record.ExitCode = 9;
            record.Error = "fixture failure";
            record.FinishedUtc = DateTime.UtcNow;
            f.Sessions.Save(record);
            string output = Path.Combine(record.Directory, "output.log");
            await File.WriteAllTextAsync(output, """
2026-12-04T12:00:00.000Z  INFO 99 victory_gpu::host: frame fps=60 ms=16.7 gpu_ms=10.3
2026-12-04T12:00:01.000Z  INFO 99 victory_gpu::host: frame fps=30 ms=33.3 gpu_ms=20.1
2026-12-04T12:00:02.000Z ERROR 99 fixture runtime fault
[OpenVHook] [Warning] [12:00:03] fixture plugin warning
2026-12-04T12:00:04.000Z  INFO 99 fixture hitch ms=72
""");
            await File.WriteAllTextAsync(Path.Combine(record.Directory, "failure-events-fixture.log"), "fixture failure parcel event\n");
            byte[] screenshot = [0x89, 0x50, 0x4e, 0x47];
            string shot = Path.Combine(record.Directory, "pictures", "shot.png");
            Directory.CreateDirectory(Path.GetDirectoryName(shot)!);
            await File.WriteAllBytesAsync(shot, screenshot);
            await File.WriteAllTextAsync(Path.Combine(record.Directory, "fixture.dmp"), "synthetic dump");
            await File.WriteAllTextAsync(Path.Combine(record.Directory, "crash.log"), "synthetic crash log");
            var history = f.Commands.ReadRunHistory().Single();
            Check(history.ExitCode == 9 && history.Error == "fixture failure", "Run history retains failure and exit code");
            var report = await f.Commands.ReadRunReportAsync(record.Directory, CancellationToken.None);
            var fps = report.Metrics.Single(metric => metric.Name == "fps");
            Check(fps is { Minimum: 30, Average: 45, Maximum: 60, Samples: 2, Unit: "fps" } &&
                report.Metrics.Single(metric => metric.Name == "gpu_ms").Unit == "ms", "Run metrics retain sample bounds, average and units");
            Check(report.HitchCount == 1 && report.Events.Any(item => item.Severity == "Error" && item.Timestamp.HasValue) &&
                report.Events.Any(item => item.Severity == "Warning" && item.Message.Contains("OpenVHook", StringComparison.Ordinal)) &&
                report.Events.Any(item => item.Source == "failure-events-fixture.log"), "Run report includes timestamped errors, plugin warnings, hitch and failure parcel");
            Check(report.Screenshots.SequenceEqual([shot]) && report.Artifacts.Any(item => item.Kind == "Crash dump") &&
                report.Artifacts.Any(item => item.Kind == "Crash log") &&
                report.Coverage.Contains("captured runtime samples", StringComparison.Ordinal), "Run report classifies artifacts and explains sample coverage");
            string zip = Path.Combine(evidence, "run-report.zip");
            Check(await f.Commands.ExportRunAsync(record.Directory, zip, CancellationToken.None) == zip, "Run ZIP exported outside recorded folder");
            using var archive = ZipFile.OpenRead(zip);
            var entry = archive.GetEntry("pictures/shot.png") ?? throw new Exception("Missing nested screenshot in run ZIP.");
            using var bytes = new MemoryStream();
            using (Stream input = entry.Open()) await input.CopyToAsync(bytes);
            Check(bytes.ToArray().SequenceEqual(screenshot) && archive.GetEntry("run.json") is not null &&
                archive.GetEntry("failure-events-fixture.log") is not null, "Run ZIP preserves nested artifact bytes and receipts");
            await RejectAsync<InvalidDataException>(() => f.Commands.ExportRunAsync(record.Directory, Path.Combine(record.Directory, "nested.zip"),
                CancellationToken.None), "Run ZIP rejects output inside the recorded folder");
        }

        public async Task LocalPluginsAsync(Fixture f)
        {
            string install = AppContext.BaseDirectory;
            string local = Path.Combine(install, "plugins");
            Directory.CreateDirectory(local);
            const string name = "workflow-local-only.asi";
            string source = Path.Combine(local, name);
            string game = Path.Combine(f.Game, "plugins");
            string target = Path.Combine(game, name);
            await File.WriteAllTextAsync(source, "launcher side");
            Directory.CreateDirectory(game);
            await File.WriteAllTextAsync(target, "separate game side");
            var refused = await f.ExecuteAsync("launch", "--wait", "--no-precache");
            Check(refused.Code != 0 && refused.Output.Contains("Different plugins", StringComparison.Ordinal) &&
                await File.ReadAllTextAsync(target) == "separate game side", "Local plugin never overwrites an unowned game filename");
            File.Delete(target);
            await f.ExecuteAsync("launch", "--wait", "--no-precache");
            string ownership = Path.Combine(game, ".vicio-managed-plugins.json");
            Check(File.Exists(ownership) && await File.ReadAllTextAsync(target) == "launcher side" &&
                (await File.ReadAllTextAsync(ownership)).Contains(name, StringComparison.Ordinal), "Launcher local plugin gets an owned copy receipt");
            await f.Commands.SetPluginEnabledAsync(source, false, CancellationToken.None);
            await File.WriteAllTextAsync(target, "user replaced owned copy");
            await f.ExecuteAsync("launch", "--wait", "--no-precache");
            Check(await File.ReadAllTextAsync(target) == "user replaced owned copy", "Disabling local plugin preserves a game file whose ownership bytes changed");
        }

        public async Task PatchesAsync(Fixture f)
        {
            string first = WritePatch(f.Root, "source one", "workflow fixture", "fixture-id", "original patch payload");
            string other = WritePatch(f.Root, "source two", "workflow fixture", "fixture-id", "different patch payload");
            string target = Path.Combine(AppContext.BaseDirectory, "bin", "workflow fixture", "fixture-id", "manifest.json");
            var enabled = await f.ExecuteAsync("patch", "enable", first);
            Check(enabled.Code == 0 && File.Exists(target) && f.ReadConfig().Profiles["Default"].Patches.SequenceEqual([target]),
                "Patch imported under bin/name/id and profile selects managed manifest");
            string bytes = Path.Combine(Path.GetDirectoryName(target)!, "image.dll");
            Check(await File.ReadAllTextAsync(bytes) == "original patch payload", "Patch import keeps the verified package member");
            var duplicate = await f.ExecuteAsync("patch", "enable", other);
            Check(duplicate.Code != 0 && duplicate.Output.Contains("same", StringComparison.OrdinalIgnoreCase) ||
                duplicate.Code != 0 && duplicate.Output.Contains("already uses", StringComparison.OrdinalIgnoreCase),
                "Patch import rejects conflicting package under the same name and ID");
            Check(await File.ReadAllTextAsync(bytes) == "original patch payload" &&
                f.ReadConfig().Profiles["Default"].Patches.SequenceEqual([target]), "Conflicting patch import preserves the existing payload and selection");
        }

        private static string WritePatch(string root, string folder, string name, string id, string contents)
        {
            string package = Path.Combine(root, folder);
            Directory.CreateDirectory(package);
            string image = Path.Combine(package, "image.dll");
            File.WriteAllText(image, contents);
            LauncherJson.Write(Path.Combine(package, "manifest.json"), new PatchManifest
            {
                Name = name, Id = id, Kind = "image", BaseIdentity = new string('1', 16), RuntimeSha256 = new string('2', 64),
                Image = "image.dll", ImageSha256 = LauncherJson.Hash(image)
            });
            return package;
        }
    }

    private sealed class Fixture
    {
        public string Root { get; }
        public string Game { get; }
        public string Home { get; }
        public string Runtime { get; }
        public string SettingsXml => Path.Combine(Home, "data", "0000ABCD", "storage", "settings", "settings.xml");
        public string Saves => Path.Combine(Home, "data", "0000ABCD", "saves");
        public SessionStore Sessions => new(Path.Combine(Home, "launcher"));
        public LauncherCommands Commands { get; }
        private ConfigurationStore Configuration { get; }

        public Fixture(string root)
        {
            Root = root;
            Game = Path.Combine(root, "game");
            Home = Path.Combine(root, "home");
            Runtime = Path.Combine(root, "workflow-inert-" + Guid.NewGuid().ToString("N") + ".exe");
            Directory.CreateDirectory(Game);
            Directory.CreateDirectory(Home);
            File.WriteAllText(Runtime, "inert runtime");
            string title = Path.Combine(Game, "game_scarlett_master.exe");
            File.WriteAllText(title, "inert title");
            File.WriteAllText(Path.Combine(Game, "MicrosoftGame.config"), "<Game><TitleId>abcd</TitleId></Game>");
            string file = Path.Combine(root, "victory.launcher.json");
            Configuration = new(file);
            Configuration.Save(new LauncherConfiguration { Home = Home, Runtime = Runtime, Game = title });
            Commands = new LauncherCommands(file);
        }

        public LauncherConfiguration ReadConfig() => Configuration.Load();
        public void SaveConfig(LauncherConfiguration config) => Configuration.Save(config);

        public async Task<(int Code, string Output)> ExecuteAsync(params string[] args)
        {
            var messages = new List<string>();
            int code = await Commands.ExecuteAsync(args, line => { lock (messages) messages.Add(line); }, CancellationToken.None);
            return (code, string.Join('\n', messages));
        }

        public async Task<(int Code, string Output)> ExecuteProgramAsync(params string[] args)
        {
            var start = new ProcessStartInfo(Path.Combine(AppContext.BaseDirectory, "Vicio.exe"))
            {
                UseShellExecute = false, CreateNoWindow = true, WorkingDirectory = Root,
                RedirectStandardOutput = true, RedirectStandardError = true
            };
            foreach (string value in args) start.ArgumentList.Add(value);
            start.ArgumentList.Add("--config");
            start.ArgumentList.Add(Path.Combine(Root, "victory.launcher.json"));
            using var process = Process.Start(start) ?? throw new InvalidOperationException("Launcher fixture could not start.");
            var output = process.StandardOutput.ReadToEndAsync();
            var errors = process.StandardError.ReadToEndAsync();
            using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(10));
            try { await process.WaitForExitAsync(timeout.Token); }
            catch (OperationCanceledException) { process.Kill(entireProcessTree: true); throw; }
            return (process.ExitCode, await output + await errors);
        }

        public async Task<LaunchSpecification> ResolveAsync(params string[] rest)
        {
            var result = await ExecuteAsync(["launch", "--dry-run", .. rest]);
            if (result.Code != 0) throw new Exception(result.Output);
            return JsonSerializer.Deserialize<LaunchSpecification>(result.Output, LauncherJson.Options)
                ?? throw new Exception("Missing dry-run plan.");
        }
    }
}
