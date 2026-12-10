using System.Collections.Concurrent;
using System.Diagnostics;

namespace Victory.Launcher;

internal static class RuntimeFeatures
{
    private static readonly ConcurrentDictionary<string, bool> Library = new(StringComparer.Ordinal);
    internal static async Task<bool> HasLibraryPreparationAsync(string runtime, CancellationToken token)
    {
        string key = LauncherJson.Hash(runtime);
        if (Library.TryGetValue(key, out bool supported)) return supported;
        var start = new ProcessStartInfo(runtime) { UseShellExecute = false, CreateNoWindow = true,
            RedirectStandardOutput = true, RedirectStandardError = true };
        start.ArgumentList.Add("play"); start.ArgumentList.Add("--help");
        using var process = new Process { StartInfo = start };
        token.ThrowIfCancellationRequested();
        if (!process.Start()) throw new IOException("Runtime capability check did not start.");
        var stdout = process.StandardOutput.ReadToEndAsync();
        var stderr = process.StandardError.ReadToEndAsync();
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(token);
        timeout.CancelAfter(TimeSpan.FromSeconds(15));
        try
        {
            await process.WaitForExitAsync(timeout.Token);
            string help = await stdout + await stderr;
            supported = process.ExitCode == 0 && help.Contains("--precache-library-only", StringComparison.Ordinal);
            Library[key] = supported;
            return supported;
        }
        finally { await OwnedProcess.StopTreeAsync(process); await Task.WhenAll(stdout, stderr); }
    }
}
