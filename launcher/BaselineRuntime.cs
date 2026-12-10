using System.Diagnostics;
using System.Text;
using System.Text.RegularExpressions;

namespace Victory.Launcher;

internal static class BaselineRuntime
{
    internal const string Sha256 = "71B3380F9755219DA35ACA3043D4B1B0E0FDB15F799C26219C9B2E730C33F151";
    internal static bool Matches(string runtime) => File.Exists(runtime) && LauncherJson.Hash(runtime).Equals(Sha256, StringComparison.OrdinalIgnoreCase);

    internal static async Task PrepareAsync(LaunchSpecification plan, SessionStore sessions, Action<string> output,
        CancellationToken token, Func<StartupPrompt, CancellationToken, Task<StartupPromptChoice>>? prompt, Action<LauncherProgress>? progress = null)
    {
        output("Baseline: 71B3380F / d3b6c6c7. Live controls, patch sets and standalone preparation require an experimental runtime configuration.");
        if (plan.PrecacheBeforeLaunch && !plan.FullPrecache) progress?.Invoke(new("precache", "checking", "Using the baseline runtime cache checks. Exhaustive warming is a separate manual operation."));
        string here = Path.GetDirectoryName(plan.Runtime)!;
        string core = Path.Combine(here, "D3D12", "D3D12Core.dll");
        if (!File.Exists(core))
        {
            var lines = new List<string>();
            await CommandAsync("shader-model", line => { lines.Add(line); output(line); }, TimeSpan.FromSeconds(30));
            Match? model = lines.Select(line => Regex.Match(line.Trim(), @"^(\d+)\.(\d+)$")).LastOrDefault(match => match.Success);
            if (model is null) throw new InvalidOperationException("Baseline shader-model preflight did not report a model. Startup stopped before its legacy automatic download path.");
            int major = int.Parse(model.Groups[1].Value), minor = int.Parse(model.Groups[2].Value);
            if (Environment.OSVersion.Version.Build < 22000 || major < 6 || major == 6 && minor < 6)
            {
                bool accepted = await AskAsync("d3d12-runtime", "Microsoft Direct3D 12 runtime", "This baseline needs Microsoft's newer Direct3D 12 runtime. Download it beside victory.exe under Microsoft's licence?", "https://www.nuget.org/packages/Microsoft.Direct3D.D3D12", 22_000_000, true);
                if (!accepted) throw new InvalidOperationException("Baseline startup stopped: Direct3D 12 download was declined.");
                await DownloadAsync("d3d12-runtime", Path.GetDirectoryName(core)!);
                if (!File.Exists(core)) throw new IOException("Direct3D 12 setup did not produce D3D12Core.dll.");
            }
        }

        var saved = new Dictionary<string, string>(StringComparer.Ordinal);
        string menu = Path.Combine(plan.Home, "victory-settings.txt");
        if (File.Exists(menu))
            foreach (string line in File.ReadLines(menu))
                if (line.Split('=', 2) is [var key, var value]) saved[key.Trim()] = value.Trim();
        string Setting(string name, string fallback) => plan.Variables.TryGetValue(name, out var value) ? value : saved.GetValueOrDefault(name, fallback);
        string RuntimeOption(string name, string fallback)
        {
            int index = plan.RuntimeArguments.IndexOf(name);
            return index >= 0 && index + 1 < plan.RuntimeArguments.Count ? plan.RuntimeArguments[index + 1] : fallback;
        }
        string dlss = saved.GetValueOrDefault("VICTORY_MENU_DLSS", RuntimeOption("--dlss", "quality"));
        string nvidia = Path.Combine(plan.Home, "nvidia-sdk");
        string? named = plan.Variables.GetValueOrDefault("VICTORY_STREAMLINE_DIR");
        bool hasDlss = new[] { named, Path.Combine(nvidia, "Streamline", "bin", "x64"), Path.Combine(here, "nvidia-sdk", "Streamline", "bin", "x64"), here }
            .Any(dir => !string.IsNullOrEmpty(dir) && File.Exists(Path.Combine(dir, "sl.interposer.dll")));
        if (dlss != "off" && !hasDlss && !File.Exists(Path.Combine(nvidia, "declined")))
        {
            if (await AskAsync("nvidia-dlss", "NVIDIA DLSS and frame generation", "NVIDIA's optional DLSS and frame generation files are missing. Download them under NVIDIA's licences? Skip uses the game's own upscaling.", "https://github.com/NVIDIA-RTX/Streamline", 70_000_000, false, Path.Combine(nvidia, "declined")))
                await DownloadAsync("nvidia-dlss", nvidia);
        }
        if (Setting("VICTORY_MFG_UNLOCKER", "0") == "1" && !File.Exists(Path.Combine(plan.Home, "mfg-unlocker", "MFGUnlocker.dll")))
        {
            string declined = Path.Combine(plan.Home, "mfg-unlocker", "download-declined");
            if (!File.Exists(declined) && await AskAsync("mfg-unlocker", "MFG Unlocker", "MFG Unlocker is enabled but missing. Download this third-party mod under the MIT licence? NVIDIA does not support it.", "https://github.com/dashdogy/MFG-Unlocker/releases", 0, false, declined))
                await DownloadAsync("mfg-unlocker", Path.Combine(plan.Home, "mfg-unlocker"));
            else
            {
                plan.Variables["VICTORY_MFG_UNLOCKER"] = "0";
                output("MFG Unlocker skipped for this launch; saved settings were retained.");
            }
        }
        output("Baseline startup checks complete. Optional missing SDKs are skipped by the baseline when input is redirected.");
        if (plan.PrecacheBeforeLaunch && !plan.FullPrecache) progress?.Invoke(new("precache", "checking", "Baseline cache reuse is managed by the runtime. Full history warming was not requested.", State: "completed"));

        async Task DownloadAsync(string kind, string destination)
        {
            int result = await LauncherDownloads.RunAsync(kind, destination, plan, sessions, output, progress, token);
            if (result != 0) throw new IOException("SDK preparation failed. Inspect the download run report.");
        }

        async Task<bool> AskAsync(string kind, string title, string message, string source, long bytes, bool required, string? declined = null)
        {
            StartupPromptChoice choice = prompt is null ? new(StartupDecision.Decline) : await prompt(new StartupPrompt(1,
                Environment.ProcessId + "-baseline-" + kind, Environment.ProcessId, kind, title, message, source, bytes, required, false), token);
            token.ThrowIfCancellationRequested();
            if (choice.Decision == StartupDecision.Cancel) throw new OperationCanceledException(token);
            output($"Baseline startup download: {choice.Decision.ToString().ToLowerInvariant()} ({kind}).");
            if (choice.Decision == StartupDecision.Decline && choice.Remember && declined is not null)
                LauncherJson.AtomicText(declined, "Declined in Vicio.\r\n");
            return choice.Decision == StartupDecision.Accept;
        }
        async Task CommandAsync(string command, Action<string> sink, TimeSpan? timeout = null)
        {
            var start = new ProcessStartInfo(plan.Runtime) { WorkingDirectory = Path.GetDirectoryName(plan.Game)!,
                UseShellExecute = false, CreateNoWindow = true, RedirectStandardOutput = true, RedirectStandardError = true,
                StandardOutputEncoding = new UTF8Encoding(false), StandardErrorEncoding = new UTF8Encoding(false) };
            foreach (string name in start.Environment.Keys.Where(name => name.StartsWith("VICTORY_", StringComparison.OrdinalIgnoreCase)).ToArray()) start.Environment.Remove(name);
            start.Environment["VICTORY_HOME"] = plan.Home;
            start.ArgumentList.Add(command);
            var record = sessions.Create("baseline-" + command, plan);
            using var limit = CancellationTokenSource.CreateLinkedTokenSource(token);
            if (timeout is { } duration) limit.CancelAfter(duration);
            int code = await OwnedProcess.RunAsync(start, record, sessions, sink, limit.Token, false);
            if (code != 0) throw new IOException($"Baseline {command} failed with exit code {code}. See {record.Directory}.");
        }
    }
}
