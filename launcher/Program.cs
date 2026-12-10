using System.Runtime.InteropServices;
using System.Windows;

namespace Victory.Launcher;

public static class Program
{
    [DllImport("kernel32.dll")] private static extern bool AttachConsole(uint processId);
    [DllImport("kernel32.dll")] private static extern IntPtr GetStdHandle(int handle);
    [DllImport("kernel32.dll")] private static extern uint GetFileType(IntPtr handle);

    private const int StandardInput = -10;
    private const int StandardOutput = -11;
    private const uint FileTypeDisk = 1;
    private const uint FileTypePipe = 3;

    [STAThread]
    public static int Main(string[] args)
    {
        // The detached owner and F1 handoff use a private session receipt as transport.
        // Neither opens the desktop launcher or attaches to the caller's console.
        if (args.FirstOrDefault() is "__run-session" or "__restart-session")
        {
            if (args.Length != 2) return 1;
            return args[0] == "__run-session"
                ? LauncherCommands.RunBackgroundAsync(args[1]).GetAwaiter().GetResult()
                : LauncherCommands.RestartBackgroundAsync(args[1], Environment.GetEnvironmentVariable("VICTORY_PRELOAD") == "1").GetAwaiter().GetResult();
        }
        bool gui = args.Length == 0 || args[0] == "gui";
        // A GUI-subsystem process can start without console handles. Attach before .NET
        // queries them, while preserving file and pipe redirection supplied by the caller.
        if (!gui && !IsRedirected(StandardInput) && !IsRedirected(StandardOutput)) AttachConsole(uint.MaxValue);
        try
        {
            string? config = Option(args, "--config");
            var commands = new LauncherCommands(config);
            if (gui)
            {
                var app = new Application { ShutdownMode = ShutdownMode.OnMainWindowClose };
                app.DispatcherUnhandledException += (_, e) =>
                {
                    MessageBox.Show(e.Exception.Message, "Vicio", MessageBoxButton.OK, MessageBoxImage.Error);
                    e.Handled = true;
                };
                return app.Run(new LauncherWindow(commands));
            }
            using var cancellation = new CancellationTokenSource();
            Console.CancelKeyPress += (_, e) => { e.Cancel = true; cancellation.Cancel(); };
            Func<StartupPrompt, CancellationToken, Task<StartupPromptChoice>>? prompt =
                !Console.IsInputRedirected && !Console.IsOutputRedirected ? StartupPrompts.ReadConsoleAsync : null;
            return commands.ExecuteAsync(args, Console.WriteLine, cancellation.Token, prompt).GetAwaiter().GetResult();
        }
        catch (Exception error)
        {
            if (gui) MessageBox.Show(error.Message, "Vicio", MessageBoxButton.OK, MessageBoxImage.Error);
            else Console.Error.WriteLine(error.Message);
            return 1;
        }
    }

    private static bool IsRedirected(int handle) => GetFileType(GetStdHandle(handle)) is FileTypeDisk or FileTypePipe;

    private static string? Option(string[] args, string name)
    {
        int end = Array.IndexOf(args, "--");
        for (int at = 0; at < (end < 0 ? args.Length : end); at++)
        {
            if (args[at] == "--command-line") { at++; continue; }
            if (args[at] == name) return at + 1 < args.Length ? args[at + 1] : throw new ArgumentException($"{name} needs a value.");
        }
        return null;
    }
}
