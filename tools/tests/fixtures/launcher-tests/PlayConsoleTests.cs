using System.Diagnostics;
using System.IO;
using System.Reflection;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Documents;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Windows.Threading;
using Victory.Launcher;

internal static class PlayConsoleTests
{
    private const BindingFlags Members = BindingFlags.Instance | BindingFlags.NonPublic;

    public static void Run(string root)
    {
        var app = new Application { ShutdownMode = ShutdownMode.OnExplicitShutdown };
        string config = Path.Combine(root, "victory.launcher.json");
        LauncherJson.Write(config, new LauncherConfiguration());
        var window = new LauncherWindow(new LauncherCommands(config))
        {
            ShowActivated = false,
            ShowInTaskbar = false
        };
        try
        {
            T Field<T>(string name) => (T)typeof(LauncherWindow).GetField(name, Members)!.GetValue(window)!;
            var console = Field<RichTextBox>("_activity");
            var queue = typeof(LauncherWindow).GetMethod("QueueOutput", Members)!;
            var flush = typeof(LauncherWindow).GetMethod("FlushActivity", Members)!;
            var jump = Field<Button>("_jumpToLatest");
            bool Following() => Field<bool>("_followConsole");
            bool AtBottom() => console.ExtentHeight - console.ViewportHeight - console.VerticalOffset <= 1;
            void Stream(params string[] lines)
            {
                foreach (string line in lines) queue.Invoke(window, [line]);
                flush.Invoke(window, null);
            }

            window.Show();
            var profiles = Field<ComboBox>("_playProfiles");
            WaitFor(() => console.IsVisible && console.ActualHeight > 360 &&
                profiles.SelectedItem is "Default" && profiles.IsEnabled, "Play console and profile loaded");
            Stream("[12:42:18] Launch",
                "Log: C:\\Victory\\logs\\victory-play.log",
                "display        2560x1440 SDR, scene 2560x1440",
                "2026-12-04T18:42:19.130381Z  INFO 25220 victory_loader::windows: image mapped path=C:\\Game\\plugins\\ScriptHookV.dll",
                "[OpenVHook] startup: discovered scripts in C:\\Game\\plugins\\scripts",
                "2026-12-04T18:42:19.130382Z TRACE 25220 victory_gpu::texture: routine trace",
                "[DEBUG] routine shader trace",
                "2026-12-04T18:42:19.130383Z  WARN 25220 victory_loader::windows: Optional overlay module could not be initialized.",
                "Error: Could not open the shader cache. Verify the selected home is writable.");
            WaitFor(() => console.ExtentHeight > 0 && AtBottom(), "initial launch output followed newest line");
            var lines = console.Document.Blocks.OfType<Paragraph>().ToDictionary(
                block => new TextRange(block.ContentStart, block.ContentEnd).Text,
                block => ((SolidColorBrush)block.Foreground).Color.ToString());
            Check(lines.Keys.All(line => !line.Contains("routine")), "routine trace hidden in the Play console");
            Check(lines.Any(line => line.Key.Contains("ScriptHookV.dll") && line.Value == "#FF85EFBE") &&
                lines.Any(line => line.Key.StartsWith("[OpenVHook]") && line.Value == "#FF85EFBE"),
                "ScriptHookV mapping and OpenVHook startup are visible in mint");
            Check(lines.Any(line => line.Key.Contains("Optional overlay") && line.Value == "#FFFF9500") &&
                lines.Any(line => line.Key.StartsWith("Error:") && line.Value == "#FFFF6464"),
                "runtime warnings and errors are visually distinct");

            var failureBrush = console.Document.Blocks.OfType<Paragraph>()
                .Single(block => new TextRange(block.ContentStart, block.ContentEnd).Text.StartsWith("Error:")).Foreground;
            typeof(LauncherWindow).GetMethod("SetSession", Members)!.Invoke(window, ["Launch failed (1)", failureBrush]);
            var play = (FrameworkElement)Field<ScrollViewer>("_pageHost").Content;
            WaitFor(() => play.IsLoaded && play.Opacity >= 0.999 &&
                (play.RenderTransform is not TranslateTransform transform || Math.Abs(transform.Y) < 0.05),
                "Play entrance animation finished");
            var sizes = new List<object>();
            foreach (var size in new[] { (Width: 1110, Height: 800), (Width: 760, Height: 620) })
            {
                window.Width = size.Width;
                window.Height = size.Height;
                WaitFor(() => Math.Abs(window.ActualWidth - size.Width) < 1 &&
                    Math.Abs(window.ActualHeight - size.Height) < 1 && console.ViewportHeight > 0,
                    "Play layout reached its target size");
                // Allow the extra launch space in the accepted larger-Play layout.
                double minimumConsole = size.Width == 760 ? 170 : 340;
                Check(console.ActualHeight >= minimumConsole, "Play console remains tall at " + size.Width);
                sizes.Add(new { size.Width, size.Height, consoleHeight = console.ActualHeight });
                Render(window, Path.Combine(root, $"Play-console-{size.Width}.png"));
            }

            Stream(Enumerable.Range(1, 55).Select(i => $"Startup line {i}").ToArray());
            WaitFor(() => console.ExtentHeight > console.ViewportHeight + 50 && AtBottom() && Following(),
                "new batches follow tail");
            console.ScrollToVerticalOffset(Math.Max(0, console.VerticalOffset / 2));
            WaitFor(() => !Following() && jump.IsVisible && !AtBottom(), "scrolling up pauses tail");
            double paused = console.VerticalOffset;
            double extent = console.ExtentHeight;
            Stream("Error: Startup canceled by fixture.", "New output while paused.");
            WaitFor(() => console.ExtentHeight > extent, "paused output still appends");
            Check(Math.Abs(console.VerticalOffset - paused) <= 1 && !Following() && jump.IsVisible,
                "new output preserves the paused reading position");
            Render(window, Path.Combine(root, "Play-console-paused-760.png"));
            console.ScrollToEnd();
            WaitFor(() => Following() && AtBottom() && !jump.IsVisible, "scrolling to bottom resumes tail");
            extent = console.ExtentHeight;
            Stream("Newest line after resume.");
            WaitFor(() => console.ExtentHeight > extent && AtBottom() && Following(), "new output follows after resume");
            Console.WriteLine("PASS auto-scroll, pause, and resume via actual WPF scroll changes");
            LauncherJson.Write(Path.Combine(root, "result.json"), new { sizes, pausedOffset = paused,
                latestOffset = console.VerticalOffset, traceFiltered = true, failureStyles = true, passed = true });
        }
        finally
        {
            window.Close();
            app.Shutdown();
        }
    }

    private static void Check(bool passed, string message)
    {
        if (!passed) throw new Exception(message);
        Console.WriteLine("PASS " + message);
    }

    private static void WaitFor(Func<bool> ready, string message)
    {
        if (ready()) return;
        var elapsed = Stopwatch.StartNew();
        var frame = new DispatcherFrame();
        var timer = new DispatcherTimer(DispatcherPriority.ApplicationIdle) { Interval = TimeSpan.FromMilliseconds(20) };
        timer.Tick += (_, _) => frame.Continue = !ready() && elapsed.Elapsed < TimeSpan.FromSeconds(5);
        timer.Start();
        try { Dispatcher.PushFrame(frame); }
        finally { timer.Stop(); }
        if (!ready()) throw new TimeoutException(message);
    }

    private static void Render(Window window, string path)
    {
        window.UpdateLayout();
        var image = new RenderTargetBitmap((int)window.ActualWidth, (int)window.ActualHeight, 96, 96, PixelFormats.Pbgra32);
        image.Render(window);
        var encoder = new PngBitmapEncoder();
        encoder.Frames.Add(BitmapFrame.Create(image));
        using var output = File.Create(path);
        encoder.Save(output);
    }
}
