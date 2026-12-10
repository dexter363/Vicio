using System.IO;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using Victory.Launcher;

internal static class StartupPromptTests
{
    private const string Prefix = "VICTORY-LAUNCHER-PROMPT ";
    private const string UnicodeTitle = "SDK for Ren\u00e9";
    private const string UnicodeMessage = "Ready for adapter \u6e2c\u8a66 at C:\\Users\\\u0141ukasz.";
    private const string UnicodeSource = "https://example.invalid/\u00e9";
    private const string UnicodeDiagnostic = "Runtime diagnostic: \u00f6 \u6e2c";
    private static readonly JsonSerializerOptions Wire = new()
    {
        PropertyNamingPolicy = JsonNamingPolicy.CamelCase,
        Encoder = System.Text.Encodings.Web.JavaScriptEncoder.UnsafeRelaxedJsonEscaping
    };

    [DllImport("kernel32.dll")]
    private static extern IntPtr GetStdHandle(int identifier);

    [DllImport("kernel32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool CloseHandle(IntPtr handle);

    private static StartupPrompt Request(bool required = false) => new(1, $"{Environment.ProcessId}-1", Environment.ProcessId,
        required ? "d3d12-runtime" : "nvidia-dlss", "Fixture download", "Synthetic request. No network access.",
        "https://example.invalid/sdk", 22000000, required, true);

    public static async Task<int> ProduceAsync(string mode, string home, string[] args)
    {
        if (!args.Contains("--launcher-prompts") || Environment.GetEnvironmentVariable("VICTORY_LAUNCHER_PROMPTS") != "stdio")
            return 91;
        Console.WriteLine("Ordinary runtime output before startup consent");
        Console.Error.WriteLine("Ordinary runtime diagnostics before startup consent");
        if (mode == "legacy-eof")
        {
            Console.Out.Flush();
            if (!CloseHandle(GetStdHandle(-11))) return 92;
            if (Console.ReadLine() is not null) return 93;
            Console.Error.WriteLine("Legacy child saw EOF and completed after stdout closed");
            return 12;
        }

        var request = Request(mode == "required");
        request = mode switch
        {
            "wrong-pid" => request with { Pid = request.Pid + 1 },
            "wrong-schema" => request with { Schema = 2 },
            "wrong-kind" => request with { Kind = "unsupported" },
            "unsafe-id" => request with { Id = $"{request.Pid}-..\\bad" },
            "oversize" => request with { Message = new string('x', 9000) },
            "utf8" => request with { Title = UnicodeTitle, Message = UnicodeMessage, Source = UnicodeSource },
            _ => request
        };
        string json = JsonSerializer.Serialize(request, Wire);
        if (mode == "duplicate-field") json = json.Insert(1, "\"schema\":1,");
        if (mode == "utf8")
        {
            if (!json.Contains(UnicodeTitle) || !json.Contains(UnicodeSource)) return 96;
            await Console.OpenStandardOutput().WriteAsync(Encoding.UTF8.GetBytes(Prefix + json + "\n"));
            await Console.OpenStandardError().WriteAsync(Encoding.UTF8.GetBytes(UnicodeDiagnostic + "\n"));
        }
        else
        {
            Console.WriteLine(Prefix + json);
            Console.Out.Flush();
        }
        if (mode == "exit-while-pending")
        {
            using var deadline = new CancellationTokenSource(TimeSpan.FromSeconds(6));
            while (!File.Exists(Path.Combine(home, "decision-is-pending"))) await Task.Delay(20, deadline.Token);
            return 19;
        }

        string? reply = Console.ReadLine();
        if (reply is null) return 94;
        var replyObject = JsonNode.Parse(reply)!.AsObject();
        LauncherJson.Write(Path.Combine(home, $"child-response.{Environment.ProcessId}.json"), replyObject);
        string decision = replyObject["decision"]!.GetValue<string>();
        if (replyObject["id"]!.GetValue<string>() != request.Id || replyObject["pid"]!.GetValue<int>() != request.Pid ||
            replyObject["schema"]!.GetValue<int>() != 1 || replyObject.Count != 5) return 95;
        return decision == "cancel" ? 130 : request.Required && decision == "decline" ? 17 : 0;
    }

    private sealed record Result(int Code, string Home, string Output, SessionRecord[] Runs);

    public static async Task RunAsync(string root)
    {
        int count = 0;
        void Check(bool condition, string text)
        {
            if (!condition) throw new Exception(text);
            count++;
            Console.WriteLine("PASS " + text);
        }

        Directory.CreateDirectory(root);
        string source = Environment.ProcessPath!;
        string runtime = Path.Combine(Path.GetDirectoryName(source)!, $"LauncherTests.Prompt.{Guid.NewGuid():N}.exe");
        File.Copy(source, runtime);
        string game = Path.Combine(root, "fixture-game.exe");
        File.WriteAllText(game, "synthetic");
        string configPath = Path.Combine(root, "victory.launcher.json");
        var commands = new LauncherCommands(Path.Combine(root, "other.json"));
        string[] launch = ["launch", "--wait"];
        try
        {
            async Task<Result> Run(string name, string mode, string[] args,
                Func<StartupPrompt, CancellationToken, Task<StartupPromptChoice>>? prompt = null,
                CancellationTokenSource? cancel = null)
            {
                string home = Path.Combine(root, name);
                var config = new LauncherConfiguration { Runtime = runtime, Game = game, Home = home };
                config.Profiles["Default"].PrecacheBeforeLaunch = false;
                config.Profiles["Default"].Variables["VICTORY_TEST_STARTUP_PROMPT"] = mode;
                // Exercise the real cached helper without vendor network requests or native loading.
                string cachedSdk = Path.Combine(home, "nvidia-sdk", "Streamline", "bin", "x64");
                Directory.CreateDirectory(cachedSdk);
                foreach (string dll in new[] { "sl.interposer.dll", "sl.common.dll", "sl.dlss.dll", "sl.dlss_g.dll",
                    "sl.reflex.dll", "sl.pcl.dll", "nvngx_dlss.dll", "nvngx_dlssg.dll" })
                    File.WriteAllText(Path.Combine(cachedSdk, dll), "synthetic cached fixture; never loaded");
                LauncherJson.Write(configPath, config);
                using var timeout = CancellationTokenSource.CreateLinkedTokenSource(cancel?.Token ?? default);
                timeout.CancelAfter(TimeSpan.FromSeconds(15));
                var output = new StringBuilder();
                int code = await commands.ExecuteAsync([.. args, "--config", configPath],
                    line => { lock (output) output.AppendLine(line); }, timeout.Token, prompt);
                var store = new SessionStore(Path.Combine(home, "launcher"));
                if (!args.Contains("--wait") && args[0] == "launch" && code == 0)
                {
                    try { while (store.Current()?.FinishedUtc is null) await Task.Delay(20, timeout.Token); }
                    finally
                    {
                        if (store.Current() is { } child && SessionStore.IsRunning(child))
                            await store.StopAsync(CancellationToken.None);
                    }
                }
                var runs = Directory.GetFiles(store.Runs, "run.json", SearchOption.AllDirectories)
                    .Select(LauncherJson.Read<SessionRecord>).Where(run => !run.Kind.StartsWith("download-", StringComparison.Ordinal)).ToArray();
                File.WriteAllText(Path.Combine(home, "fixture-output.log"), output.ToString());
                return new(code, home, output.ToString(), runs);
            }

            var accepted = await Run("accept", "optional", [.. launch, "--precache"],
                (_, _) => Task.FromResult(new StartupPromptChoice(StartupDecision.Accept, true)));
            Check(accepted.Code == 0 && accepted.Runs.Length == 2 && accepted.Runs.All(run =>
                Response(run, "accept", false) && ChildSaw(accepted.Home, run, "accept", false)),
                "launch and prelaunch precache pass explicit consent through config recursion and archive exact replies");
            Check(accepted.Output.Contains("Ordinary runtime output") && accepted.Output.Contains("Ordinary runtime diagnostics") &&
                !accepted.Output.Contains(Prefix), "ordinary output and error stream while structured prompt lines stay in evidence");

            StartupPrompt? observed = null;
            var start = new LaunchSpecification { Runtime = runtime, Game = game, Home = root }.PlayStartInfo(
                new Dictionary<string, string>(), [], includeTitleArguments: false);
            bool explicitEncoding = start.StandardOutputEncoding?.CodePage == Encoding.UTF8.CodePage &&
                start.StandardErrorEncoding?.CodePage == Encoding.UTF8.CodePage;
            var unicode = await Run("utf8", "utf8", launch, (prompt, _) =>
            {
                observed = prompt;
                return Task.FromResult(new StartupPromptChoice(StartupDecision.Accept));
            });
            var unicodeRun = unicode.Runs.Single();
            Check(explicitEncoding && unicode.Code == 0 && observed is { Title: UnicodeTitle, Message: UnicodeMessage, Source: UnicodeSource } &&
                unicode.Output.Contains(UnicodeDiagnostic) && ChildSaw(unicode.Home, unicodeRun, "accept", false) &&
                LauncherJson.Read<StartupPrompt>(Path.Combine(unicodeRun.Directory, $"prompt-request.{unicodeRun.Pid}-1.json")) == observed,
                "startup streams use explicit UTF-8 and Unicode prompt fields, diagnostics and replies round-trip unchanged");

            var declined = await Run("decline", "optional", ["precache"],
                (_, _) => Task.FromResult(new StartupPromptChoice(StartupDecision.Decline, true)));
            Check(declined.Code == 0 && Response(declined.Runs.Single(), "decline", true) &&
                ChildSaw(declined.Home, declined.Runs.Single(), "decline", true), "standalone precache preserves an explicit remembered skip");

            var unattended = await Run("no-callback", "required", launch);
            Check(unattended.Code == 17 && Response(unattended.Runs.Single(), "decline", false) &&
                ChildSaw(unattended.Home, unattended.Runs.Single(), "decline", false) && unattended.Output.Contains("launch --wait"),
                "noninteractive required download declines without persistence or hanging and explains how to choose");

            var detached = await Run("detached", "optional", ["launch"],
                (_, _) => throw new Exception("A detached process must not ask its caller for consent."));
            Check(detached.Code == 0 && Response(detached.Runs.Single(), "decline", false) &&
                ChildSaw(detached.Home, detached.Runs.Single(), "decline", false), "detached startup declines without a hidden question");

            var canceled = await Run("cancel-decision", "optional", launch,
                (_, _) => Task.FromResult(new StartupPromptChoice(StartupDecision.Cancel, true)));
            Check(canceled.Code == 130 && Response(canceled.Runs.Single(), "cancel", false) && Exited(canceled.Runs.Single()),
                "cancel decision sends explicit cancel without remembering and reaps the owned process");

            using var stop = new CancellationTokenSource();
            var pending = new TaskCompletionSource<StartupPromptChoice>(TaskCreationOptions.RunContinuationsAsynchronously);
            var noResponse = await Run("cancel-wait", "optional", launch, (_, _) => { stop.Cancel(); return pending.Task; }, stop);
            Check(noResponse.Code == 130 && Exited(noResponse.Runs.Single()) && !HasReply(noResponse.Runs.Single()),
                "operation cancellation reaps the child even when an outstanding consent callback gives no response");

            bool released = false;
            var exited = await Run("exit-while-pending", "exit-while-pending", launch, (_, token) =>
            {
                token.Register(() => released = true);
                File.WriteAllText(Path.Combine(root, "exit-while-pending", "decision-is-pending"), "fixture");
                return pending.Task;
            });
            Check(exited.Code == 19 && released && Exited(exited.Runs.Single()) && !HasReply(exited.Runs.Single()),
                "child exit cancels the per-child decision lifetime before draining output");

            foreach (string mode in new[] { "wrong-pid", "wrong-schema", "wrong-kind", "unsafe-id", "oversize", "duplicate-field" })
            {
                bool asked = false;
                var invalid = await Run(mode, mode, launch, (_, _) => { asked = true; return pending.Task; });
                Check(invalid.Code == 1 && !asked && Exited(invalid.Runs.Single()) && !HasReply(invalid.Runs.Single()) &&
                    invalid.Output.Contains("startup prompt"), $"invalid {mode} prompt stops the owned child without asking or replying");
            }

            var failed = await Run("handler-failure", "optional", launch, (_, _) => throw new IOException("Synthetic decision failure"));
            Check(failed.Code == 1 && Exited(failed.Runs.Single()) && !HasReply(failed.Runs.Single()) &&
                failed.Output.Contains("Synthetic decision failure"), "decision callback failure terminates the blocked child");

            var legacy = await Run("legacy-eof", "legacy-eof", launch, (_, _) => throw new Exception("Unexpected prompt."));
            Check(legacy.Code == 12 && Exited(legacy.Runs.Single()) && legacy.Output.Contains("Legacy child saw EOF"),
                "early stdout EOF closes stdin and allows the legacy fixture to finish normally");
            LauncherJson.Write(Path.Combine(root, "result.json"), new { passed = count, noSdkDownloads = true });
        }
        finally { File.Delete(runtime); }
    }

    private static bool Exited(SessionRecord run) => run.Pid > 0 && run.FinishedUtc is not null && !SessionStore.IsRunning(run);

    private static bool HasReply(SessionRecord run) => Directory.GetFiles(run.Directory, "prompt-response.*.json").Length > 0;

    private static bool Response(SessionRecord run, string decision, bool remember) =>
        File.Exists(Path.Combine(run.Directory, $"prompt-request.{run.Pid}-1.json")) &&
        Matches(Path.Combine(run.Directory, $"prompt-response.{run.Pid}-1.json"), run.Pid, decision, remember);

    private static bool ChildSaw(string home, SessionRecord run, string decision, bool remember) =>
        Matches(Path.Combine(home, $"child-response.{run.Pid}.json"), run.Pid, decision, remember);

    private static bool Matches(string path, int pid, string decision, bool remember)
    {
        if (!File.Exists(path)) return false;
        var reply = JsonNode.Parse(File.ReadAllText(path))!;
        return reply["schema"]!.GetValue<int>() == 1 && reply["pid"]!.GetValue<int>() == pid &&
            reply["id"]!.GetValue<string>() == $"{pid}-1" && reply["decision"]!.GetValue<string>() == decision &&
            reply["remember"]!.GetValue<bool>() == remember;
    }

    public static void RunDialog(string root)
    {
        var parent = new LauncherWindow(new LauncherCommands(Path.Combine(root, "fixture.json")));
        var type = typeof(LauncherWindow).GetNestedType("StartupConsentDialog", BindingFlags.NonPublic)!;
        var choice = type.GetProperty("Choice")!;
        Window Dialog(bool required) => (Window)Activator.CreateInstance(type, parent, Request(required))!;
        StartupPromptChoice Selection(Window dialog) => (StartupPromptChoice)choice.GetValue(dialog)!;
        StackPanel Content(Window dialog) => (StackPanel)dialog.Content;
        Button[] Buttons(Window dialog) => Content(dialog).Children.OfType<WrapPanel>().Single().Children.OfType<Button>().ToArray();
        void Click(Window dialog, string label) => Buttons(dialog).Single(button => Equals(button.Content, label))
            .RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
        void Check(bool passed, string name)
        {
            if (!passed) throw new Exception(name);
            Console.WriteLine("PASS " + name);
        }

        var optional = Dialog(false);
        var details = (StackPanel)Content(optional).Children.OfType<ScrollViewer>().Single().Content;
        Check(Content(optional).Children.OfType<TextBlock>().Any(text => text.Text == Request().Title) &&
            details.Children.OfType<TextBlock>().Any(text => text.Text.Contains(Request().Source)) &&
            details.Children.OfType<TextBlock>().Any(text => text.Text == Request().Message), "modal binds the native title, message and source");
        Check(Selection(optional).Decision == StartupDecision.Cancel && !Buttons(optional).Any(button => button.IsDefault),
            "modal will not approve a download by default");
        RenderContent(optional, Path.Combine(root, "optional-download.png"));
        Content(optional).Children.OfType<CheckBox>().Single().IsChecked = true;
        Click(optional, "Skip");
        Check(Selection(optional) == new StartupPromptChoice(StartupDecision.Decline, true), "optional modal skip binds the remember checkbox");

        var required = Dialog(true);
        Check(!Content(required).Children.OfType<CheckBox>().Any() && !Buttons(required).Any(button => Equals(button.Content, "Skip")),
            "required modal offers download and cancellation");
        RenderContent(required, Path.Combine(root, "required-download.png"));
        Click(required, "Download");
        Check(Selection(required) == new StartupPromptChoice(StartupDecision.Accept), "download button binds explicit approval");

        var cancel = Dialog(false);
        Content(cancel).Children.OfType<CheckBox>().Single().IsChecked = true;
        Click(cancel, "Cancel startup");
        Check(Selection(cancel) == new StartupPromptChoice(StartupDecision.Cancel), "modal cancellation ignores the remember checkbox");
        LauncherJson.Write(Path.Combine(root, "result.json"), new { passed = 6, desktopInput = false });
    }

    public static void RenderNativeDialogs(string root, string requestFile)
    {
        var requests = LauncherJson.Read<StartupPrompt[]>(requestFile);
        var parent = new LauncherWindow(new LauncherCommands(Path.Combine(root, "fixture.json")));
        var type = typeof(LauncherWindow).GetNestedType("StartupConsentDialog", BindingFlags.NonPublic)!;
        Window Dialog(StartupPrompt request) => (Window)Activator.CreateInstance(type, parent, request)!;

        var results = new List<object>();
        foreach (string kind in new[] { "nvidia-dlss", "mfg-unlocker", "d3d12-runtime" })
        {
            var request = requests.Single(prompt => prompt.Kind == kind);
            var window = Dialog(request);
            RenderContent(window, Path.Combine(root, kind + ".png"));
            var (scroll, buttons) = CheckLayout((StackPanel)window.Content, request.Required ? 2 : 3);
            if (scroll.ScrollableHeight > 0) throw new Exception("Native-size message did not fit: " + kind);
            results.Add(new { kind, width = window.Width, scroll.ViewportHeight, scroll.ExtentHeight, buttons });
            window.Close();
        }

        var mfg = requests.Single(prompt => prompt.Kind == "mfg-unlocker");
        var stress = Dialog(mfg with { Message = string.Join("\n\n", Enumerable.Repeat(mfg.Message, 8)) });
        var content = (StackPanel)stress.Content;
        stress.Content = null;
        var host = new Border { Child = content, Background = stress.Background };
        host.Resources.MergedDictionaries.Add(stress.Resources.MergedDictionaries[0]);
        System.Windows.Documents.TextElement.SetFontFamily(host, stress.FontFamily);
        System.Windows.Documents.TextElement.SetFontSize(host, stress.FontSize);
        host.Measure(new Size(stress.Width, double.PositiveInfinity));
        host.Arrange(new Rect(new Size(stress.Width, Math.Ceiling(host.DesiredSize.Height))));
        host.UpdateLayout();
        SaveRender(host, host.RenderSize, Path.Combine(root, "mfg-scroll-top.png"));
        var (stressScroll, stressButtons) = CheckLayout(content, 3);
        if (stressScroll.ScrollableHeight <= 0) throw new Exception("Long prompt did not enable scrolling.");
        stressScroll.ScrollToBottom();
        host.UpdateLayout();
        SaveRender(host, host.RenderSize, Path.Combine(root, "mfg-scroll-bottom.png"));
        if (Math.Abs(stressScroll.VerticalOffset - stressScroll.ScrollableHeight) > 0.5)
            throw new Exception("Long prompt did not scroll to its source and size.");
        CheckLayout(content, 3);
        LauncherJson.Write(Path.Combine(root, "result.json"), new { nativeLayouts = results, stress = new
        {
            stressScroll.ViewportHeight, stressScroll.ExtentHeight, stressScroll.VerticalOffset, buttons = stressButtons
        }, desktopShown = false, downloads = 0 });
        stress.Close();
    }

    private static (ScrollViewer Scroll, string[] Buttons) CheckLayout(StackPanel content, int expectedButtons)
    {
        var actions = content.Children.OfType<WrapPanel>().Single();
        var buttons = actions.Children.OfType<Button>().Select(button => (string)button.Content).ToArray();
        var bounds = actions.TransformToAncestor(content).TransformBounds(new Rect(actions.RenderSize));
        if (buttons.Length != expectedButtons || actions.ActualHeight == 0 || bounds.Bottom > content.ActualHeight + 0.5)
            throw new Exception("Consent buttons do not fit beneath the message.");
        return (content.Children.OfType<ScrollViewer>().Single(), buttons);
    }

    private static void RenderContent(Window dialog, string path)
    {
        var content = (FrameworkElement)dialog.Content;
        double width = dialog.Width;
        content.Measure(new Size(width, double.PositiveInfinity));
        double height = Math.Ceiling(content.DesiredSize.Height);
        var bounds = new Rect(0, 0, width, height);
        content.Arrange(bounds);
        content.UpdateLayout();
        var visual = new DrawingVisual();
        using (var drawing = visual.RenderOpen())
        {
            drawing.DrawRectangle(dialog.Background, null, bounds);
            var brush = new VisualBrush(content)
            {
                ViewboxUnits = BrushMappingMode.Absolute,
                Viewbox = bounds,
                Stretch = Stretch.None
            };
            drawing.DrawRectangle(brush, null, bounds);
        }
        SaveRender(visual, bounds.Size, path);
    }

    private static void SaveRender(Visual visual, Size size, string path)
    {
        var bitmap = new RenderTargetBitmap((int)size.Width, (int)size.Height, 96, 96, PixelFormats.Pbgra32);
        bitmap.Render(visual);
        var encoder = new PngBitmapEncoder();
        encoder.Frames.Add(BitmapFrame.Create(bitmap));
        using var file = File.Create(path);
        encoder.Save(file);
    }
}
