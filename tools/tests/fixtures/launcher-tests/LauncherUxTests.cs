using System.Diagnostics;
using System.IO;
using System.Reflection;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Documents;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Windows.Threading;
using Victory.Launcher;

internal static class LauncherUxTests
{
    private const BindingFlags Members = BindingFlags.Instance | BindingFlags.NonPublic;

    public static void Run(string root)
    {
        SynchronizationContext.SetSynchronizationContext(new DispatcherSynchronizationContext());
        var task = ExerciseAsync(root);
        var frame = new DispatcherFrame();
        _ = task.ContinueWith(_ => frame.Continue = false, TaskScheduler.Default);
        Dispatcher.PushFrame(frame);
        task.GetAwaiter().GetResult();
    }

    private static async Task ExerciseAsync(string root)
    {
        var app = new Application { ShutdownMode = ShutdownMode.OnExplicitShutdown };
        string configPath = Path.Combine(root, "victory.launcher.json");
        var config = new LauncherConfiguration { Home = Path.Combine(root, "home") };
        config.Profiles["Default"].Variables["VICTORY_SAVED_WITHOUT_CATALOG"] = "old";
        LauncherJson.Write(configPath, config);
        File.WriteAllText(Path.Combine(root, "MicrosoftGame.config"), "<Game><TitleId>7952987A</TitleId></Game>");
        string titleData = Path.Combine(config.Home, "data", "7952987A");
        string settings = Path.Combine(titleData, "storage", "settings");
        Directory.CreateDirectory(settings);
        File.WriteAllText(Path.Combine(settings, "settings.xml"), "<Settings><Video><MotionBlur value=\"false\" /></Video></Settings>");
        string save = Path.Combine(titleData, "saves", "fixture-user", "fixture-service", "fixture-slot");
        Directory.CreateDirectory(save);
        File.WriteAllText(Path.Combine(save, "fixture-save"), "synthetic");
        string plugins = Path.Combine(root, "plugins");
        Directory.CreateDirectory(plugins);
        File.WriteAllText(Path.Combine(plugins, "FixturePlugin.dll"), "synthetic");
        File.WriteAllText(Path.Combine(plugins, "DisabledFixture.asi.disabled"), "synthetic");
        string runFolder = Path.Combine(config.Home, "launcher", "runs", "fixture-run");
        Directory.CreateDirectory(runFolder);
        LauncherJson.Write(Path.Combine(runFolder, "run.json"), new SessionRecord
        {
            Id = "fixture-run", Directory = runFolder, Kind = "play",
            StartedUtc = DateTime.UtcNow.AddMinutes(-3), FinishedUtc = DateTime.UtcNow,
            ExitCode = 0, RuntimeSha256 = new string('b', 64)
        });
        File.WriteAllLines(Path.Combine(runFolder, "output.log"), new[]
        {
            "2026-12-04T19:00:00.000000Z  WARN 4321 fixture: Optional module skipped.",
            "Error: The captured startup error remains visible.",
            "2026-12-04T19:00:01.000000Z  INFO 4321 fixture: frame fps=28 ms=35",
            "2026-12-04T19:00:02.000000Z  INFO 4321 fixture: frame fps=34 ms=29",
            "2026-12-04T19:00:03.000000Z  INFO 4321 fixture: hitch ms=41",
            "2026-12-04T19:00:04.000000Z  INFO 4321 fixture: hitch ms=43"
        });
        var window = new LauncherWindow(new LauncherCommands(configPath)) { ShowActivated = false, ShowInTaskbar = false };
        try
        {
            T Field<T>(string name) => (T)typeof(LauncherWindow).GetField(name, Members)!.GetValue(window)!;
            object? Invoke(string name, params object?[] arguments) => typeof(LauncherWindow).GetMethod(name, Members)!.Invoke(window, arguments);
            void Set(string name, object? value) => typeof(LauncherWindow).GetField(name, Members)!.SetValue(window, value);
            async Task WaitTask(Task task, string label)
            {
                await WaitAsync(() => task.IsCompleted, label);
                await task;
            }

            async Task RenderPage(string name)
            {
                await Dispatcher.Yield(DispatcherPriority.ApplicationIdle);
                var page = (FrameworkElement)Field<ScrollViewer>("_pageHost").Content;
                await WaitAsync(() => page.IsLoaded && page.Opacity >= 0.999
                    && (page.RenderTransform is not TranslateTransform offset || Math.Abs(offset.Y) < 0.05),
                    "page entrance animation finished");
                Render(window, Path.Combine(root, name));
            }

            window.Show();
            await WaitAsync(() => !Field<bool>("_loadingConfig"), "configuration load");
            Check(Field<CheckBox>("_precacheFirst").IsChecked == true, "profile precache defaults on");
            await WaitTask((Task)Invoke("SavePrecachePreferenceAsync", false)!, "save profile precache preference");
            Check(!LauncherJson.Read<LauncherConfiguration>(configPath).Profiles["Default"].PrecacheBeforeLaunch,
                "profile precache preference persists through the command service");

            window.Navigate("Settings");
            const string titleArguments = "--fixture \"two words\"";
            Field<TextBox>("_gameCommandLine").Text = titleArguments;
            Descendants<Button>(window).Single(button => Equals(button.Content, "Save command line"))
                .RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
            await WaitAsync(() => Field<CancellationTokenSource?>("_operation") is null &&
                LauncherJson.Read<LauncherConfiguration>(configPath).Profiles["Default"].GameCommandLine == titleArguments,
                "save literal game command line");
            Console.WriteLine("PASS profile command line preserves leading flags and quotes");
            window.Navigate("Variables");
            var variables = Field<StackPanel>("_variableRows");
            Check(Descendants<TextBlock>(variables).Any(text => text.Text == "VICTORY_SAVED_WITHOUT_CATALOG"),
                "saved variables appear without catalog entries");
            VariableDefinition[] sample =
            [
                new("VICTORY_SAMPLE_GAIN", "2", "Controls adapter brightness."),
                new("VICTORY_OTHER", "on", "A separate variable.")
            ];
            Invoke("SetVariableCatalog", new object[] { sample });
            var picker = Field<ComboBox>("_variablePicker");
            picker.ApplyTemplate();
            Check(picker.Template.FindName("PART_EditableTextBox", picker) is TextBox,
                "variable picker has a real text editor");
            Invoke("FilterVariableCatalog", "brightness", false);
            Check(picker.Items.Count == 1 && picker.Items[0] is VariableDefinition match && match.Name == "VICTORY_SAMPLE_GAIN",
                "variable search matches descriptions");
            picker.SelectedIndex = 0;
            picker.Text = "VICTORY_SAMPLE_GAIN";
            Invoke("AddPickedVariable");
            var value = Descendants<TextBox>(variables).Single(input => AutomationProperties.GetName(input) == "VICTORY_SAMPLE_GAIN value");
            Check(value.Text == "2" && !LauncherJson.Read<LauncherConfiguration>(configPath).Profiles["Default"].Variables.ContainsKey("VICTORY_SAMPLE_GAIN"),
                "adding a variable creates an editable unsaved row initialized from the catalog");
            value.Text = "3";
            await WaitTask((Task)Invoke("EditVariableAsync", "VICTORY_SAMPLE_GAIN", false)!, "variable save");
            Check(LauncherJson.Read<LauncherConfiguration>(configPath).Profiles["Default"].Variables["VICTORY_SAMPLE_GAIN"] == "3",
                "saving one row persists its edited value");
            Field<HashSet<string>>("_liveVariables").Add("VICTORY_SAMPLE_GAIN");
            Invoke("UpdateVariableControls");
            Check(Descendants<Button>(variables).Single(button => AutomationProperties.GetName(button) == "Apply live VICTORY_SAMPLE_GAIN").Visibility == Visibility.Visible,
                "only advertised variables offer live apply");
            await RenderPage("variables-populated.png");
            File.Copy(Path.Combine(root, "variables-populated.png"), Path.Combine(runFolder, "fixture-preview.png"));
            await WaitTask((Task)Invoke("EditVariableAsync", "VICTORY_SAMPLE_GAIN", true)!, "variable removal");
            Check(!LauncherJson.Read<LauncherConfiguration>(configPath).Profiles["Default"].Variables.ContainsKey("VICTORY_SAMPLE_GAIN"),
                "removing a saved row removes its override");

            var original = new Dictionary<string, string> { ["VICTORY_MFG_UNLOCKER"] = "1", ["VICTORY_AMBIENT"] = "0.8" };
            var dirtyGraphics = new Dictionary<string, string>();
            var graphicsView = (StackPanel)Invoke("BuildGraphicsOptions", windowOptions(), original, dirtyGraphics, new Action(() => { }))!;
            IReadOnlyList<GraphicsOption> windowOptions() => new LauncherCommands(configPath).ReadGraphicsOptions().Where(option =>
                option.Key is "VICTORY_MFG_UNLOCKER" or "VICTORY_AMBIENT").ToArray();
            var mfgOff = Descendants<CheckBox>(graphicsView).Single(box => Equals(box.Content, "Enabled"));
            mfgOff.IsChecked = false;
            mfgOff.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
            var ambientOff = Descendants<CheckBox>(graphicsView).Single(box => Equals(box.Content, "Off"));
            ambientOff.IsChecked = true;
            ambientOff.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
            Check(dirtyGraphics.GetValueOrDefault("VICTORY_MFG_UNLOCKER") == "" &&
                dirtyGraphics.GetValueOrDefault("VICTORY_AMBIENT") == "",
                "F1 controls preserve the exact empty-string Off values from native settings");

            var graphics = (Task)Invoke("EditGraphicsAsync")!;
            await WaitAsync(() => window.OwnedWindows.OfType<Window>().Any(owned => owned.IsVisible && owned.Title.Contains("Graphics & performance")), "graphics dialog");
            var graphicsDialog = window.OwnedWindows.OfType<Window>().Single(owned => owned.IsVisible && owned.Title.Contains("Graphics & performance"));
            var graphicsScroll = Descendants<ScrollViewer>(graphicsDialog).First();
            var graphicsPane = (FrameworkElement)graphicsScroll.Content;
            Check(Descendants<ComboBox>(graphicsPane).Any() && Descendants<CheckBox>(graphicsPane).Any() &&
                Descendants<Slider>(graphicsPane).Any(), "F1 graphics options render native dropdowns, toggles and sliders");
            graphicsDialog.UpdateLayout();
            Check(VisualChildren<TextBlock>(graphicsDialog).Any(text => text.Text == "Quality") &&
                !VisualChildren<TextBlock>(graphicsDialog).Any(text => text.Text.StartsWith("GraphicsChoice {")),
                "graphics dropdowns display human labels");
            Check(Descendants<Button>(graphicsDialog).Any(button => Equals(button.Content, "Apply live changes") && !button.IsEnabled) &&
                Descendants<TextBlock>(graphicsDialog).Any(text => text.Text.Contains("does not advertise live graphics")),
                "a session without capabilities clearly disables live graphics changes");
            Render(graphicsDialog, Path.Combine(root, "graphics.png"));
            var graphicsTabs = Descendants<ListBox>(graphicsDialog).Single();
            graphicsTabs.SelectedIndex = 1;
            Check(Descendants<TextBox>(graphicsScroll).Any(input => input.Text == "false"),
                "game XML tab shows the value from the detected title settings file");
            Render(graphicsDialog, Path.Combine(root, "game-settings-xml.png"));
            graphicsDialog.Close();
            await WaitTask(graphics, "graphics dialog completion");

            window.Navigate("Plugins");
            var pluginRows = Field<StackPanel>("_pluginRows");
            await WaitAsync(() => Descendants<CheckBox>(pluginRows).Count() >= 2, "automatic plugin scan");
            Check(Descendants<CheckBox>(pluginRows).Any(toggle => toggle.IsChecked == true &&
                AutomationProperties.GetName(toggle).Contains("FixturePlugin.dll")) &&
                Descendants<CheckBox>(pluginRows).Any(toggle => toggle.IsChecked == false &&
                AutomationProperties.GetName(toggle).Contains("DisabledFixture.asi")),
                "plugin rows show discovered enabled and disabled next-launch files");
            await RenderPage("plugins-populated.png");

            window.Navigate("Saves");
            var saveList = Field<ListBox>("_saveList");
            await WaitAsync(() => saveList.Items.Count == 1, "automatic save history lookup");
            Check(saveList.SelectedItem is ListBoxItem { Tag: SaveItem selected } && selected.Path == save,
                "Saves lists the detected title container and exact path");
            await RenderPage("saves-populated.png");

            window.Navigate("Runs");
            var reportView = Field<StackPanel>("_runReport");
            await WaitAsync(() => Field<ListBox>("_runList").Items.Count == 1 &&
                Descendants<TextBlock>(reportView).Any(text => text.Text.Contains("2 recorded hitches")),
                "automatic run history and report lookup");
            Check(Descendants<TextBlock>(reportView).Any(text => text.Text.Contains("startup error")) &&
                Descendants<TextBlock>(reportView).Any(text => text.Text.Contains("avg 31")) &&
                Descendants<Button>(reportView).Any(button => Equals(button.Content, "output.log")) &&
                Descendants<Image>(reportView).Any(), "run report renders typed errors, metrics, a screenshot and artifact links");
            await RenderPage("run-report.png");
            Field<ScrollViewer>("_pageHost").ScrollToBottom();
            await Dispatcher.Yield(DispatcherPriority.ApplicationIdle);
            await RenderPage("run-report-artifacts.png");

            window.Navigate("Play");
            using var owner = new CancellationTokenSource();
            Set("_operation", owner);
            Invoke("ReportProgress", owner, new LauncherProgress("precache", "Shaders", "Counting shaders"));
            await WaitAsync(() => Field<Window?>("_progressDialog") is { IsVisible: true }, "precache progress modal");
            var modal = Field<Window>("_progressDialog");
            var bar = Field<ProgressBar>("_progressBar");
            Check(bar.IsIndeterminate && Descendants<ProgressBar>(modal).Single().IsIndeterminate,
                "unknown work total remains indeterminate in modal and launcher strip");
            Render(modal, Path.Combine(root, "precache-indeterminate.png"));
            Invoke("ReportProgress", owner, new LauncherProgress("precache", "Shaders", "Compiling shaders", 20, 100, "shaders"));
            await WaitAsync(() => !bar.IsIndeterminate && bar.Value == 20, "actual precache counters");
            Check(Descendants<ProgressBar>(modal).Single().Value == 20,
                "known counters appear identically in modal and launcher strip");
            Render(modal, Path.Combine(root, "precache-progress.png"));
            Render(window, Path.Combine(root, "launcher-progress-strip.png"));
            Invoke("ReportProgress", owner, new LauncherProgress("download", "nvidia-dlss", "Downloading Streamline", 1_000_000, 10_000_000, "bytes"));
            await WaitAsync(() => bar.Maximum == 10_000_000, "actual download counters");
            Render(modal, Path.Combine(root, "download-progress.png"));
            Invoke("QueueOutput", "Startup download consent requested: fixture");
            Invoke("QueueOutput", "SDK archive validation recovered a diagnostic.");
            Invoke("QueueOutput", "Warning: SDK warning is still visible");
            Invoke("FlushActivity");
            var output = Field<RichTextBox>("_activity").Document;
            string visible = new TextRange(output.ContentStart, output.ContentEnd).Text;
            Check(!visible.Contains("Startup download consent") && visible.Contains("SDK warning") &&
                visible.Contains("SDK archive validation recovered a diagnostic"),
                "consent chatter is hidden while SDK diagnostics remain visible");
            Invoke("ReportProgress", owner, new LauncherProgress("download", "nvidia-dlss", "Download completed", State: "completed"));
            await WaitAsync(() => bar.Value == 20 && bar.Maximum == 100, "precache resumed after download");
            Descendants<Button>(modal).Single(button => Equals(button.Content, "Cancel"))
                .RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
            await WaitAsync(() => owner.IsCancellationRequested, "modal cancel signaled the operation owner");
            Invoke("ReportProgress", owner, new LauncherProgress("precache", "Shaders", "Canceled", State: "canceled"));
            await WaitAsync(() => Field<Window?>("_progressDialog") is null, "precache modal closed");
            Set("_operation", null);
            Set("_cancelRequest", null);
            Set("_sessionOverview", new SessionOverview(true, true, "Runtime active", "", []));
            Invoke("SetControls");
            Check(!Field<Button>("_clearCache").IsEnabled && !Field<Button>("_deleteSave").IsEnabled &&
                !Field<Button>("_importSaveFile").IsEnabled, "storage mutations remain disabled in a running session");
            await VerifyGraphicsLiveAsync(window, configPath, root);
            LauncherJson.Write(Path.Combine(root, "ux-result.json"), new { passed = true, synthetic = true, destructiveActions = 0 });
        }
        finally
        {
            typeof(LauncherWindow).GetField("_operation", Members)!.SetValue(window, null);
            typeof(LauncherWindow).GetMethod("FinishProgress", Members)!.Invoke(window, null);
            foreach (var owned in window.OwnedWindows.OfType<Window>().ToArray()) owned.Close();
            window.Close();
            app.Shutdown();
        }
    }

    private static async Task VerifyGraphicsLiveAsync(LauncherWindow window, string configPath, string root)
    {
        object? Call(string name, params object?[] args) => typeof(LauncherWindow).GetMethod(name, Members)!.Invoke(window, args);
        T Field<T>(string name) => (T)typeof(LauncherWindow).GetField(name, Members)!.GetValue(window)!;
        string launcher = Environment.ProcessPath!;
        string runtime = Path.Combine(Path.GetDirectoryName(launcher)!, $"LauncherTests.Graphics.{Guid.NewGuid():N}.exe");
        File.Copy(launcher, runtime);
        string gameRoot = Path.Combine(root, "graphics-fixture-game");
        Directory.CreateDirectory(gameRoot);
        string game = Path.Combine(gameRoot, "game.exe");
        File.WriteAllText(game, "synthetic");
        var config = LauncherJson.Read<LauncherConfiguration>(configPath);
        config.Runtime = runtime;
        config.Game = game;
        config.Home = Path.Combine(root, "graphics-fixture-home");
        var profile = config.Profiles["Default"];
        profile.PrecacheBeforeLaunch = false;
        profile.GameCommandLine = null;
        profile.Variables["VICTORY_TEST_DURATION_MS"] = "60000";
        profile.Variables["VICTORY_TEST_NO_PRESENT"] = "1";
        LauncherJson.Write(configPath, config);
        string savedConfig = File.ReadAllText(configPath);
        string settings = Path.Combine(config.Home, "victory-settings.txt");
        Task? playing = null;
        Task? graphics = null;
        Window? dialog = null;
        CheckBox? fps = null;
        CheckBox? graph = null;
        ComboBox? dlss = null;
        try
        {
            await (Task)Call("ReloadConfigAsync")!;
            playing = (Task)Call("RunAsync", "Launch", new[] { "launch", "--wait" }, false, null)!;
            var store = new SessionStore(Path.Combine(config.Home, "launcher"));
            await WaitAsync(() => store.Current() is { Pid: > 0 } run && File.Exists(Path.Combine(run.Control, "capabilities.txt")),
                "launcher-owned fixture runtime and capabilities");
            var record = store.Current()!;
            string header = $"schema=1\npid={record.Pid}\ntoken={record.Token}\n";
            LauncherJson.AtomicText(Path.Combine(record.Control, "capabilities.txt"),
                header + "live=VICTORY_FPS_LINE\nlive=VICTORY_PERF_GRAPH\n");
            await WaitAsync(() => Field<HashSet<string>>("_liveVariables").Contains("VICTORY_PERF_GRAPH"),
                "active fixture live graphics status");
            Check(Field<bool>("_ownsLaunch") && Field<Button>("_graphicsButton").IsEnabled,
                "Graphics & performance remains available during launcher-owned Play");

            graphics = (Task)Call("EditGraphicsAsync")!;
            await WaitAsync(() => window.OwnedWindows.OfType<Window>().Any(owned => owned.IsVisible &&
                owned.Title.Contains("Graphics & performance")), "live graphics dialog");
            dialog = window.OwnedWindows.OfType<Window>().Single(owned => owned.IsVisible && owned.Title.Contains("Graphics & performance"));
            var options = new LauncherCommands(configPath).ReadGraphicsOptions();
            string Label(string key) => options.Single(option => option.Key == key).Name;
            fps = Descendants<CheckBox>(dialog).Single(box => AutomationProperties.GetName(box) == Label("VICTORY_FPS_LINE"));
            graph = Descendants<CheckBox>(dialog).Single(box => AutomationProperties.GetName(box) == Label("VICTORY_PERF_GRAPH"));
            dlss = Descendants<ComboBox>(dialog).Single(box => AutomationProperties.GetName(box) == Label("VICTORY_MENU_DLSS"));
            var apply = Descendants<Button>(dialog).Single(button => Equals(button.Content, "Apply live changes"));
            var save = Descendants<Button>(dialog).Single(button => Equals(button.Content, "Save for next launch"));
            fps.IsChecked = graph.IsChecked = false;
            fps.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
            graph.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
            dlss.SelectedValue = "balanced";
            Check(apply.IsEnabled && !save.IsEnabled && Descendants<TextBlock>(dialog).Any(text =>
                text.Text.Contains("Next launch only:", StringComparison.Ordinal) && text.Text.Contains(Label("VICTORY_MENU_DLSS"), StringComparison.Ordinal)),
                "mixed graphics edits advertise only the runtime-supported batch as live");
            string request = Path.Combine(record.Control, "request.txt");
            string receipt = Path.Combine(record.Control, "receipt.txt");
            async Task<string> Submit(string? prior = null, string expected = "0")
            {
                apply.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
                await WaitAsync(() => SessionStore.ReadFields(request).GetValueOrDefault("id", []).FirstOrDefault() is { } id && id != prior,
                    "live graphics request published");
                var fields = SessionStore.ReadFields(request);
                Check(SessionStore.Match(fields, "set:VICTORY_FPS_LINE", expected) &&
                    SessionStore.Match(fields, "set:VICTORY_PERF_GRAPH", expected) &&
                    !fields.ContainsKey("set:VICTORY_MENU_DLSS"), "graphics request contains exactly the advertised changed values");
                return fields["id"].Single();
            }
            bool HasFeedback(string text) => Descendants<TextBlock>(dialog).Any(line => line.Text.Contains(text, StringComparison.Ordinal));

            string id = await Submit();
            dialog.Close();
            Check(dialog.IsVisible && !apply.IsEnabled, "closing the modal cannot abandon an in-flight graphics request");
            LauncherJson.AtomicText(receipt, header + $"id={id}\nstatus=applied\neffective:VICTORY_FPS_LINE=0\neffective:VICTORY_PERF_GRAPH=0\n");
            await WaitAsync(() => !Field<bool>("_submittingControl") && HasFeedback("Applied 2 live changes."), "applied graphics acknowledgment");
            Check(!apply.IsEnabled, "Acknowledged live values become the live baseline without clearing saved edits");
            Render(dialog, Path.Combine(root, "graphics-live-applied.png"));

            void ToggleLive(bool enabled)
            {
                fps.IsChecked = graph.IsChecked = enabled;
                fps.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
                graph.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
            }
            ToggleLive(true);
            Check(apply.IsEnabled, "Live values can return to saved defaults after applying different values");
            id = await Submit(id, "1");
            LauncherJson.AtomicText(receipt, header + $"id={id}\nstatus=applied\neffective:VICTORY_FPS_LINE=1\neffective:VICTORY_PERF_GRAPH=1\n");
            await WaitAsync(() => !Field<bool>("_submittingControl") && HasFeedback("Applied 2 live changes."), "reversed live graphics acknowledgment");
            Check(!apply.IsEnabled && File.ReadAllText(configPath) == savedConfig && !File.Exists(settings),
                "Off then on acknowledgments update live baseline without saving or restarting");
            ToggleLive(false);
            id = await Submit(id);
            LauncherJson.AtomicText(receipt, header + $"id={id}\nstatus=rejected\nerror=Fixture refused the change.\n");
            await WaitAsync(() => apply.IsEnabled && HasFeedback("Fixture refused the change."), "rejected graphics acknowledgment");
            Check(!HasFeedback("Runtime rejected request: {"), "graphics modal shows a human rejection reason");
            Render(dialog, Path.Combine(root, "graphics-live-rejected.png"));
            ToggleLive(true);
            Check(!apply.IsEnabled, "Rejected receipt does not advance the acknowledged live baseline");
            ToggleLive(false);

            await Submit(id);
            var pending = Stopwatch.StartNew();
            while (!HasFeedback("Request pending."))
            {
                if (pending.Elapsed >= TimeSpan.FromSeconds(19)) throw new TimeoutException("Expected a pending graphics receipt.");
                await Task.Delay(50);
            }
            Check(dialog.IsVisible && File.ReadAllText(configPath) == savedConfig && !File.Exists(settings),
                "pending graphics request stays in the modal without saving settings");
            Render(dialog, Path.Combine(root, "graphics-live-pending.png"));
            ToggleLive(true);
            Check(!apply.IsEnabled, "Pending receipt does not advance the acknowledged live baseline");
        }
        finally
        {
            if (playing is not null && !playing.IsCompleted)
            {
                Call("RequestCancellation");
                await playing.WaitAsync(TimeSpan.FromSeconds(8));
            }
            await WaitAsync(() => !Field<bool>("_submittingControl"), "graphics request cleanup");
            if (dialog is { IsVisible: true })
            {
                if (fps is not null)
                {
                    fps.IsChecked = true;
                    fps.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
                }
                if (graph is not null)
                {
                    graph.IsChecked = true;
                    graph.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
                }
                if (dlss is not null) dlss.SelectedValue = "quality";
                dialog.Close();
            }
            if (graphics is not null) await graphics.WaitAsync(TimeSpan.FromSeconds(5));
            File.Delete(runtime);
        }
    }

    private static IEnumerable<T> VisualChildren<T>(DependencyObject element) where T : DependencyObject
    {
        if (element is T match) yield return match;
        for (int i = 0; i < VisualTreeHelper.GetChildrenCount(element); i++)
            foreach (var item in VisualChildren<T>(VisualTreeHelper.GetChild(element, i))) yield return item;
    }

    private static IEnumerable<T> Descendants<T>(DependencyObject element) where T : DependencyObject
    {
        if (element is T match) yield return match;
        foreach (var child in LogicalTreeHelper.GetChildren(element).OfType<DependencyObject>())
            foreach (var item in Descendants<T>(child)) yield return item;
    }

    private static async Task WaitAsync(Func<bool> ready, string label)
    {
        var elapsed = Stopwatch.StartNew();
        while (!ready())
        {
            if (elapsed.Elapsed >= TimeSpan.FromSeconds(5)) throw new TimeoutException(label);
            await Task.Delay(20);
        }
    }

    private static void Check(bool passed, string label)
    {
        if (!passed) throw new Exception(label);
        Console.WriteLine("PASS " + label);
    }

    private static void Render(Window window, string path)
    {
        window.UpdateLayout();
        var bitmap = new RenderTargetBitmap((int)window.ActualWidth, (int)window.ActualHeight, 96, 96, PixelFormats.Pbgra32);
        bitmap.Render(window);
        var encoder = new PngBitmapEncoder();
        encoder.Frames.Add(BitmapFrame.Create(bitmap));
        using var output = File.Create(path);
        encoder.Save(output);
    }
}
