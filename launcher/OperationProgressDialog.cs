using System.ComponentModel;
using System.Globalization;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;

namespace Victory.Launcher;

internal sealed class OperationProgressDialog : Window
{
    private readonly TextBlock _heading = new() { FontSize = 21, FontWeight = FontWeights.SemiBold };
    private readonly TextBlock _stage = new() { Foreground = LauncherTheme.Primary, TextWrapping = TextWrapping.Wrap };
    private readonly TextBlock _message = new() { Foreground = LauncherTheme.Muted, TextWrapping = TextWrapping.Wrap };
    private readonly TextBlock _amount = new() { Foreground = LauncherTheme.Muted, FontSize = 12 };
    private readonly ProgressBar _bar = new()
    {
        Height = 9, Minimum = 0, Maximum = 100, IsIndeterminate = true,
        Foreground = LauncherTheme.Primary, Background = LauncherTheme.Glass
    };
    private readonly Button _cancel;
    private readonly Button _playAnyway;
    private readonly Action _requestCancel;
    private readonly Action? _requestPlay;
    private bool _dismissing;
    private bool _canceling;

    internal OperationProgressDialog(Window launcher, Action requestCancel, Action? requestPlay = null)
    {
        _requestCancel = requestCancel;
        _requestPlay = requestPlay;
        Title = "Vicio - Startup progress";
        Width = 500;
        SizeToContent = SizeToContent.Height;
        ResizeMode = ResizeMode.NoResize;
        WindowStartupLocation = WindowStartupLocation.CenterOwner;
        ShowInTaskbar = false;
        Background = (Brush)launcher.FindResource("Surface");
        Foreground = Brushes.White;
        FontFamily = LauncherTheme.Sans;
        FontSize = 14;
        Resources.MergedDictionaries.Add(launcher.Resources.MergedDictionaries[0]);

        var content = new StackPanel { Margin = new Thickness(22) };
        content.Children.Add(_heading);
        _stage.Margin = new Thickness(0, 7, 0, 8);
        content.Children.Add(_stage);
        content.Children.Add(new ScrollViewer
        {
            Content = _message, MaxHeight = 140,
            HorizontalScrollBarVisibility = ScrollBarVisibility.Disabled,
            VerticalScrollBarVisibility = ScrollBarVisibility.Auto
        });
        _bar.Margin = new Thickness(0, 16, 0, 6);
        content.Children.Add(_bar);
        content.Children.Add(_amount);
        AutomationProperties.SetName(_bar, "Current startup step progress");
        AutomationProperties.SetLiveSetting(_message, AutomationLiveSetting.Polite);

        _cancel = new Button
        {
            Content = "Cancel",
            Style = (Style)launcher.FindResource("GhostButton")
        };
        _cancel.Click += (_, _) => Cancel();
        _playAnyway = new Button
        {
            Content = "Play anyway",
            Style = (Style)launcher.FindResource("GhostButton"),
            Margin = new Thickness(8, 0, 0, 0),
            Visibility = Visibility.Collapsed,
            ToolTip = "Stop preparation and start the game. Published cache work is retained; unfinished work may repeat."
        };
        _playAnyway.Click += (_, _) => PlayAnyway();
        var buttons = new StackPanel { Orientation = Orientation.Horizontal, Margin = new Thickness(0, 16, 0, 0) };
        buttons.Children.Add(_cancel);
        buttons.Children.Add(_playAnyway);
        content.Children.Add(buttons);
        Content = content;
        PreviewKeyDown += (_, e) =>
        {
            if (e.Key != Key.Escape) return;
            e.Handled = true;
            Cancel();
        };
        Closing += OnClosing;
    }

    internal void Report(LauncherProgress progress)
    {
        bool download = progress.Operation == "download";
        _heading.Text = download ? "Downloading startup components" : "Preparing shader and pipeline caches";
        _stage.Text = progress.Stage switch
        {
            "nvidia-dlss" => "NVIDIA DLSS and frame generation",
            "amd-fsr" => "AMD FidelityFX Super Resolution",
            "mfg-unlocker" => "MFG Unlocker",
            "d3d12-runtime" => "Microsoft Direct3D 12 runtime",
            _ => progress.Stage
        };
        _playAnyway.Visibility = !download && _requestPlay is not null ? Visibility.Visible : Visibility.Collapsed;
        if (_canceling) return;
        _message.Text = progress.Message;
        _amount.Text = UpdateBar(_bar, progress);
        _amount.Visibility = _amount.Text.Length == 0 ? Visibility.Collapsed : Visibility.Visible;
    }

    internal static string UpdateBar(ProgressBar bar, LauncherProgress progress)
    {
        bool knownCompleted = progress.Completed is double done && double.IsFinite(done) && done >= 0;
        bool knownTotal = progress.Total is double count && double.IsFinite(count) && count > 0;
        if (knownCompleted && knownTotal)
        {
            double total = progress.Total!.Value;
            bar.Maximum = total;
            bar.Value = Math.Min(progress.Completed!.Value, total);
            bar.IsIndeterminate = false;
            return $"{Format(progress.Completed.Value, progress.Unit)} / {Format(total, progress.Unit)}";
        }
        bar.Value = 0;
        bar.IsIndeterminate = progress.State == "running";
        return knownCompleted ? Format(progress.Completed!.Value, progress.Unit) : "";
    }

    internal void Dismiss()
    {
        _dismissing = true;
        Close();
    }

    private static string Format(double count, string unit)
    {
        if (unit == "bytes")
        {
            if (count >= 1_000_000) return $"{count / 1_000_000:N1} MB";
            if (count >= 1_000) return $"{count / 1_000:N1} kB";
        }
        return count.ToString("N0", CultureInfo.CurrentCulture) + (unit.Length > 0 ? " " + unit : "");
    }

    private void Cancel()
    {
        if (_canceling) return;
        _canceling = true;
        _cancel.IsEnabled = false;
        _bar.IsIndeterminate = true;
        _message.Text = "Canceling. Waiting for the owned process to stop.";
        _requestCancel();
    }

    private void PlayAnyway()
    {

        if (_canceling || _requestPlay is null) return;
        _canceling = true;
        _cancel.IsEnabled = false;
        _playAnyway.IsEnabled = false;
        _bar.IsIndeterminate = true;
        _message.Text = "Pausing the precache, then starting the game.";
        _requestPlay();
    }

    private void OnClosing(object? sender, CancelEventArgs e)
    {
        if (_dismissing) return;
        e.Cancel = true;
        Cancel();
    }
}
