using System.Globalization;
using System.Text;
using System.Text.Json;

namespace Victory.Launcher;

public sealed record StartupPrompt(int Schema, string Id, int Pid, string Kind, string Title, string Message,
    string Source, long Bytes, bool Required, bool DefaultAccept);

public enum StartupDecision { Accept, Decline, Cancel }

public readonly record struct StartupPromptChoice(StartupDecision Decision, bool Remember = false);

internal static class StartupPrompts
{
    internal const string EnvironmentName = "VICTORY_LAUNCHER_PROMPTS";
    internal const string Prefix = "VICTORY-LAUNCHER-PROMPT ";
    private const int MaxRequestBytes = 8192;
    private static readonly JsonSerializerOptions Wire = new()
    {
        PropertyNamingPolicy = JsonNamingPolicy.CamelCase,
        UnmappedMemberHandling = System.Text.Json.Serialization.JsonUnmappedMemberHandling.Disallow,
        RespectRequiredConstructorParameters = true,
        AllowDuplicateProperties = false
    };

    internal static async Task PumpAsync(StreamReader output, Stream input, SessionRecord record,
        Action<string> lineOutput, Func<StartupPrompt, CancellationToken, Task<StartupPromptChoice>>? prompt,
        CancellationToken token)
    {
        var seen = new HashSet<string>(StringComparer.Ordinal);
        while (await output.ReadLineAsync() is { } line)
        {
            if (!line.StartsWith(Prefix, StringComparison.Ordinal))
            {
                lineOutput(line);
                continue;
            }

            var request = Parse(line.AsSpan(Prefix.Length), record.Pid);
            if (!seen.Add(request.Id)) throw new InvalidDataException("Runtime reused a startup prompt ID.");
            string requestFile = Path.Combine(record.Directory, $"prompt-request.{request.Id}.json");
            string responseFile = Path.Combine(record.Directory, $"prompt-response.{request.Id}.json");
            LauncherJson.Write(requestFile, request);
            if (token.IsCancellationRequested) continue;
            lineOutput($"Startup download consent requested: {request.Title}");

            StartupPromptChoice choice;
            if (prompt is not null)
            {
                try { choice = await prompt(request, token).WaitAsync(token); }
                catch (OperationCanceledException) when (token.IsCancellationRequested) { continue; }
            }
            else
            {
                choice = new(StartupDecision.Decline);
                lineOutput("Download declined because no interactive consent was available. Open Vicio or use launch --wait in an interactive terminal to choose.");
            }
            if (token.IsCancellationRequested) continue;

            string decision = choice.Decision switch
            {
                StartupDecision.Accept => "accept",
                StartupDecision.Decline => "decline",
                StartupDecision.Cancel => "cancel",
                _ => throw new InvalidDataException("Invalid startup consent decision.")
            };
            var reply = new { schema = 1, id = request.Id, pid = request.Pid, decision,
                remember = choice.Decision == StartupDecision.Decline && !request.Required && choice.Remember };
            try
            {
                await input.WriteAsync(Encoding.UTF8.GetBytes(JsonSerializer.Serialize(reply, Wire) + "\n"), token);
                await input.FlushAsync(token);
            }
            catch (Exception error) when (token.IsCancellationRequested &&
                error is IOException or ObjectDisposedException or OperationCanceledException) { continue; }
            LauncherJson.Write(responseFile, reply);
            lineOutput($"Startup download consent: {decision} ({request.Kind}).");
            if (choice.Decision == StartupDecision.Cancel) throw new OperationCanceledException("Startup canceled at the download prompt.");
        }
    }

    private static StartupPrompt Parse(ReadOnlySpan<char> text, int expectedPid)
    {
        if (text.Length > MaxRequestBytes || Encoding.UTF8.GetByteCount(text) > MaxRequestBytes)
            throw new InvalidDataException("Runtime startup prompt exceeds the protocol size limit.");
        StartupPrompt? request;
        try { request = JsonSerializer.Deserialize<StartupPrompt>(text, Wire); }
        catch (JsonException error) { throw new InvalidDataException("Invalid runtime startup prompt JSON.", error); }
        string pidPrefix = expectedPid.ToString(CultureInfo.InvariantCulture) + "-";
        if (request is null || request.Schema != 1 || request.Pid != expectedPid || !ValidId(request.Id, pidPrefix) ||
            request.Kind is not ("nvidia-dlss" or "amd-fsr" or "mfg-unlocker" or "d3d12-runtime") ||
            !ValidText(request.Title, 160) || !ValidText(request.Message, 4096, multiline: true) ||
            !ValidText(request.Source, 2048) || request.Bytes < 0)
            throw new InvalidDataException("Runtime startup prompt has invalid fields or does not match the owned child.");
        return request;
    }

    private static bool ValidId(string? id, string pidPrefix) => id is not null &&
        id.Length > pidPrefix.Length && id.Length <= pidPrefix.Length + 20 &&
        id.StartsWith(pidPrefix, StringComparison.Ordinal) && id.AsSpan(pidPrefix.Length).IndexOfAnyExceptInRange('0', '9') < 0;

    private static bool ValidText(string? value, int limit, bool multiline = false) =>
        !string.IsNullOrWhiteSpace(value) && value.Length <= limit &&
        value.All(ch => !char.IsControl(ch) || (multiline && ch is '\r' or '\n' or '\t'));

    internal static async Task<StartupPromptChoice> ReadConsoleAsync(StartupPrompt prompt, CancellationToken token)
    {
        Console.WriteLine($"{prompt.Title}\n{prompt.Message}\nSource: {prompt.Source}");
        if (prompt.Bytes > 0) Console.WriteLine($"Approximate download size: {prompt.Bytes:N0} bytes");
        Console.WriteLine(prompt.Required ? "This download is required to continue startup." : "This download is optional.");
        Console.WriteLine("Press Y to download, N to decline, or Esc to cancel startup.");
        while (true)
        {
            token.ThrowIfCancellationRequested();
            if (!Console.KeyAvailable)
            {
                await Task.Delay(50, token);
                continue;
            }
            switch (Console.ReadKey(intercept: true).Key)
            {
                case ConsoleKey.Y: return new(StartupDecision.Accept);
                case ConsoleKey.N: return new(StartupDecision.Decline);
                case ConsoleKey.Escape: return new(StartupDecision.Cancel);
            }
        }
    }
}
