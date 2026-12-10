using System.Diagnostics;
using System.IO;
using System.Reflection;
using System.Text;
using System.Windows.Controls;
using System.Windows.Threading;
using Victory.Launcher;

internal static class PatchPathTests
{
    public static async Task Run(string root)
    {
        string prior = Environment.CurrentDirectory;
        string folder = Path.Combine(root, "explicit-patch-paths");
        string configFolder = Path.Combine(folder, "settings");
        string package = Path.Combine(folder, "patch");
        Directory.CreateDirectory(configFolder);
        WritePackage(package);
        string config = Path.Combine(configFolder, "victory.launcher.json");
        var commands = new LauncherCommands(config);
        var output = new StringBuilder();
        async Task Check(string[] args)
        {
            output.Clear();
            int code = await commands.ExecuteAsync(args, line => output.AppendLine(line), CancellationToken.None);
            if (code != 0) throw new Exception("Patch path check failed: " + output);
        }
        try
        {
            Environment.CurrentDirectory = folder;
            await Check(["patch", "enable", "patch"]);
            var saved = LauncherJson.Read<LauncherConfiguration>(config);
            string imported = Path.Combine(AppContext.BaseDirectory, "bin", "caller-relative", "caller-relative", "manifest.json");
            if (saved.Profiles["Default"].Patches.Single() != imported || !File.Exists(imported) ||
                LauncherJson.Hash(Path.Combine(Path.GetDirectoryName(imported)!, "image.dll")) != LauncherJson.Hash(Path.Combine(package, "image.dll")))
                throw new Exception("Caller-relative patch did not import into bin/name/id with identical image bytes.");
            await Check(["patch", "disable", "patch"]);
            saved = LauncherJson.Read<LauncherConfiguration>(config);
            if (saved.Profiles["Default"].Patches.Count != 0) throw new Exception("Caller-relative disable did not remove the selected patch.");
            saved.Profiles["Default"].Patches.Add(Path.Combine("..", "patch"));
            LauncherJson.Write(config, saved);
            await Check(["patch", "list"]);
            if (!output.ToString().Contains("caller-relative")) throw new Exception("Saved patch path did not resolve against configuration directory.");
            LauncherJson.Write(Path.Combine(folder, "result.json"), new { passed = 3, checks = new[] { "caller-relative enable", "caller-relative disable", "config-relative saved path" } });
            Console.WriteLine("PASS 3 explicit and saved patch-path checks");
        }
        finally { Environment.CurrentDirectory = prior; }
    }

    public static void RunGui(string root)
    {
        const BindingFlags Members = BindingFlags.Instance | BindingFlags.NonPublic;
        string configFolder = Path.Combine(root, "settings");
        string callerFolder = Path.Combine(root, "foreign-working-directory");
        string relativePatch = Path.Combine("patches", "A");
        string package = Path.Combine(configFolder, relativePatch);
        WritePackage(package);
        Directory.CreateDirectory(callerFolder);
        string config = Path.Combine(configFolder, "victory.launcher.json");
        var initial = new LauncherConfiguration();
        initial.Profiles["Default"].Patches.Add(relativePatch);
        LauncherJson.Write(config, initial);

        string prior = Environment.CurrentDirectory;
        var context = SynchronizationContext.Current;
        SynchronizationContext.SetSynchronizationContext(new DispatcherSynchronizationContext());
        try
        {
            Environment.CurrentDirectory = callerFolder;
            WaitFor(CheckSelectionAsync());
        }
        finally
        {
            Environment.CurrentDirectory = prior;
            SynchronizationContext.SetSynchronizationContext(context);
        }

        async Task CheckSelectionAsync()
        {
            var window = new LauncherWindow(new LauncherCommands(config));
            window.Navigate("Patches");
            await (Task)typeof(LauncherWindow).GetMethod("ReloadConfigAsync", Members)!.Invoke(window, null)!;
            var list = (ListBox)typeof(LauncherWindow).GetField("_patches", Members)!.GetValue(window)!;
            var editor = (TextBox)typeof(LauncherWindow).GetField("_patchPath", Members)!.GetValue(window)!;
            if (list.Items.Count != 1) throw new Exception("Expected one saved patch in the Patches page.");
            list.SelectedIndex = 0;
            if (list.SelectedItem is not ListBoxItem { Content: TextBlock label } || label.Text != relativePatch)
                throw new Exception("Saved patch label did not retain its configured relative path.");
            string selectedPath = editor.Text;
            await (Task)typeof(LauncherWindow).GetMethod("EditPatchAsync", Members)!.Invoke(window, ["disable"])!;
            if (LauncherJson.Read<LauncherConfiguration>(config).Profiles["Default"].Patches.Count != 0 ||
                list.Items.Count != 0 || selectedPath != package)
                throw new Exception("Selected config-relative patch was not disabled from the foreign working directory. Editor path: " + selectedPath);
            LauncherJson.Write(Path.Combine(root, "result.json"), new { passed = 1, config, callerFolder, relativePatch, selectedPath });
            Console.WriteLine("PASS WPF saved patch selection and disable from a foreign working directory");
        }
    }

    private static void WaitFor(Task test)
    {
        var elapsed = Stopwatch.StartNew();
        var frame = new DispatcherFrame();
        var timer = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(20) };
        timer.Tick += (_, _) => frame.Continue = !test.IsCompleted && elapsed.Elapsed < TimeSpan.FromSeconds(5);
        timer.Start();
        try { Dispatcher.PushFrame(frame); }
        finally { timer.Stop(); }
        if (!test.IsCompleted) throw new TimeoutException("WPF patch test did not finish within five seconds.");
        test.GetAwaiter().GetResult();
    }

    private static void WritePackage(string package)
    {
        Directory.CreateDirectory(package);
        File.WriteAllText(Path.Combine(package, "image.dll"), "path-resolution-fixture");
        LauncherJson.Write(Path.Combine(package, "manifest.json"), new PatchManifest
        {
            Id = "caller-relative", Kind = "image", BaseIdentity = "0123456789abcdef",
            RuntimeSha256 = new string('a', 64), Image = "image.dll",
            ImageSha256 = LauncherJson.Hash(Path.Combine(package, "image.dll"))
        });
    }
}
