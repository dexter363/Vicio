using System.Diagnostics;
using System.Globalization;
using System.Text;

namespace Victory.Launcher;

public static class LauncherDownloads
{
    private const string Helper = "sdk-download-progress.ps1";

    public static async Task<int> RunAsync(string kind, string destination, LaunchSpecification plan,
        SessionStore sessions, Action<string> output, Action<LauncherProgress>? progress, CancellationToken token)
    {
        (string scriptName, string title) = kind switch
        {
            "nvidia-dlss" => ("get-nvidia-sdks.ps1", "NVIDIA DLSS and frame generation"),
            "amd-fsr" => ("get-amd-fsr.ps1", "AMD FSR 3 frame generation"),
            "mfg-unlocker" => ("get-mfg-unlocker.ps1", "MFG Unlocker"),
            "d3d12-runtime" => ("get-d3d12.ps1", "Microsoft Direct3D 12 runtime"),
            _ => throw new ArgumentException("Unknown SDK download.", nameof(kind))
        };
        token.ThrowIfCancellationRequested();
        string target = Path.GetFullPath(destination);
        SessionRecord record = sessions.Create("download-" + kind, plan);
        string scratch = Path.Combine(target, ".vicio-download-" + record.Id);
        string script = Path.Combine(record.Directory, scriptName);
        string evidenceLine = "Evidence: " + Path.Combine(record.Directory, "index.html");
        var diagnostics = new Queue<string>();

        void Report(string message, string state = "running")
        {
            if (progress is not null) progress(new("download", kind, message, Unit: "bytes", State: state));
            else output(message);
        }

        void Line(string line)
        {
            if (OperationProgress.ParseDownload(kind, line) is { } update)
            {
                if (progress is not null) progress(update);
                else
                {
                    string complete = update.Completed!.Value.ToString("N0", CultureInfo.InvariantCulture);
                    string total = update.Total is { } size
                        ? " / " + size.ToString("N0", CultureInfo.InvariantCulture) : "";
                    output($"{update.Message} ({complete}{total} bytes)");
                }
            }
            else if (progress is null || line.Equals(evidenceLine, StringComparison.Ordinal)) output(line);
            else if (!string.IsNullOrWhiteSpace(line))
            {
                if (diagnostics.Count == 16) diagnostics.Dequeue();
                diagnostics.Enqueue(line);
            }
        }

        try
        {
            Report($"Preparing {title} download...");
            await ExtractAsync(scriptName, script, token);
            await ExtractAsync(Helper, Path.Combine(record.Directory, Helper), token);
            Directory.CreateDirectory(scratch);
            var utf8 = new UTF8Encoding(false);
            var start = new ProcessStartInfo(Path.Combine(Environment.SystemDirectory, @"WindowsPowerShell\v1.0\powershell.exe"))
            {
                WorkingDirectory = record.Directory,
                UseShellExecute = false,
                CreateNoWindow = true,
                RedirectStandardOutput = true,
                RedirectStandardError = true,
                StandardOutputEncoding = utf8,
                StandardErrorEncoding = utf8
            };
            start.Environment.Remove("PSModulePath");
            foreach (string arg in new[] { "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File",
                script, "-To", target, "-ProgressDirectory", scratch })
                start.ArgumentList.Add(arg);

            int code = await OwnedProcess.RunAsync(start, record, sessions, Line, token, false);
            if (code == 0) Report($"{title} is ready.", "completed");
            else
            {
                if (progress is not null)
                    foreach (string line in diagnostics) output(line);
                Report($"{title} download failed (exit {code}).", "failed");
            }
            return code;
        }
        catch (OperationCanceledException) when (token.IsCancellationRequested)
        {
            Report($"{title} download canceled.", "canceled");
            throw;
        }
        catch (Exception error)
        {
            if (progress is not null)
                foreach (string line in diagnostics) output(line);
            Report($"{title} download failed: {error.Message}", "failed");
            throw;
        }
        finally
        {
            try { if (Directory.Exists(scratch)) Directory.Delete(scratch, true); }
            catch (Exception error) when (error is IOException or UnauthorizedAccessException)
            {
                output($"Could not remove SDK download scratch folder {scratch}: {error.Message}");
            }
        }
    }

    private static async Task ExtractAsync(string resource, string path, CancellationToken token)
    {
        using Stream embedded = typeof(LauncherDownloads).Assembly.GetManifestResourceStream("Victory.Sdk." + resource)
            ?? throw new InvalidDataException($"The launcher package is missing {resource}.");
        await using FileStream file = new(path, FileMode.CreateNew, FileAccess.Write, FileShare.None);
        await embedded.CopyToAsync(file, token);
    }
}
