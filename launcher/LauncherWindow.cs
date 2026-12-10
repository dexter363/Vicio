using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Text;
using System.Text.Json.Nodes;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Automation.Peers;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Data;
using System.Windows.Documents;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Windows.Shell;
using System.Windows.Threading;
using Microsoft.Win32;

namespace Victory.Launcher;

public sealed class LauncherWindow : Window
{
    private const int ActivityLimit = 96 * 1024;
    private readonly LauncherCommands _commands;
    private readonly Dictionary<string, FrameworkElement> _pages = new(StringComparer.OrdinalIgnoreCase);
    private readonly List<Control> _commandControls = new();
    private readonly ListBox _navigation = new() { BorderThickness = new Thickness(0), Padding = new Thickness(0) };
    private readonly ScrollViewer _pageHost = new()
    {
        VerticalScrollBarVisibility = ScrollBarVisibility.Auto,
        HorizontalScrollBarVisibility = ScrollBarVisibility.Disabled
    };
    private readonly ComboBox _profiles = new() { Width = 160, MaxDropDownHeight = 260 };
    private readonly ComboBox _playProfiles = new() { Width = 190, MaxDropDownHeight = 260 };
    private readonly TextBlock _playStatus = Text("Ready to play", 13, LauncherTheme.Muted);
    private Grid? _workspace;
    private UIElement? _stripView;
    private Border? _consoleView;
    private Button? _jumpToLatest;
    private bool _playVisible;
    private bool _advancedActivityExpanded;
    private Expander? _activityExpander;
    private FrameworkElement? _progressStrip;
    private TextBlock? _progressName;
    private TextBlock? _progressAmount;
    private ProgressBar? _progressBar;
    private OperationProgressDialog? _progressDialog;
    private LauncherProgress? _precacheProgress;
    private LauncherProgress? _downloadProgress;
    private Button? _playStart;
    private Button? _precacheStart;
    private Button? _playStop;
    private Button? _playPrecache;
    private readonly Border _playLight = new()
    {
        Width = 12, Height = 12, CornerRadius = new CornerRadius(6), Background = LauncherTheme.Muted,
        Margin = new Thickness(0, 0, 8, 0), VerticalAlignment = VerticalAlignment.Center, Cursor = System.Windows.Input.Cursors.Hand
    };
    private enum Readiness { Checking, Ready, NotFound, Error }
    private Readiness _readiness = Readiness.Checking;
    private bool _precached;
    private bool _findingGame;
    private bool _playAfterCancel;
    private readonly TextBlock _session = Text("Reading configuration", 12, LauncherTheme.Muted);
    private readonly TextBlock _liveSummary = Text("Start a game session to apply live variables.", 12, LauncherTheme.Muted);
    private readonly TextBlock _patchResult = Text("", 12, LauncherTheme.Muted);
    private readonly RichTextBox _activity = new()
    {
        IsReadOnly = true,
        IsUndoEnabled = false,
        FontFamily = LauncherTheme.Mono,
        FontSize = 12,
        Foreground = Brushes.White,
        Background = Brushes.Transparent,
        BorderThickness = new Thickness(0),
        Padding = new Thickness(0),
        Document = new FlowDocument { PagePadding = new Thickness(0), LineHeight = 17 },
        VerticalScrollBarVisibility = ScrollBarVisibility.Auto,
        HorizontalScrollBarVisibility = ScrollBarVisibility.Disabled
    };
    private readonly TextBlock _emptyConsole = Text("Startup output appears here.", 13, LauncherTheme.Muted);
    private bool _followConsole = true;
    private int _consoleCharacters;
    private readonly ListBox _runList = new() { MaxHeight = 214 };
    private readonly StackPanel _runReport = new();
    private readonly TextBlock _runFeedback = Text("", 13, LauncherTheme.Muted);
    private readonly DispatcherTimer _statusTimer = new(DispatcherPriority.Background) { Interval = TimeSpan.FromSeconds(2) };
    private CancellationTokenSource? _reportRead;
    private SessionOverview? _sessionOverview;
    private bool _readingRuns;
    private bool _readingSaves;
    private bool _readingPlugins;
    private bool _changingPlugin;
    private readonly StackPanel _pluginRows = new();
    private readonly TextBlock _pluginFeedback = Text("", 13, LauncherTheme.Muted);
    private readonly List<CheckBox> _pluginToggles = new();
    private StorageLocations? _storageLocations;
    private readonly ListBox _saveList = new() { MaxHeight = 330 };
    private readonly TextBlock _saveLocation = Text("", 13, LauncherTheme.Muted, mono: true);
    private readonly TextBlock _saveFeedback = Text("", 13, LauncherTheme.Muted);
    private readonly TextBlock _cacheLocation = Text("", 13, LauncherTheme.Muted, mono: true);
    private readonly TextBlock _cacheFeedback = Text("", 13, LauncherTheme.Muted);
    private Button? _browseSaves;
    private Button? _importSaveFile;
    private Button? _deleteSave;
    private Button? _exportSave;
    private Button? _clearCache;
    private bool _closed;
    private readonly HashSet<string> _liveVariables = new(StringComparer.Ordinal);
    private readonly Button _cancel;
    private readonly Border _sessionIndicator = new()
    {
        Width = 8, Height = 8, CornerRadius = new CornerRadius(4),
        Background = LauncherTheme.Muted, Margin = new Thickness(0, 0, 7, 0),
        VerticalAlignment = VerticalAlignment.Center
    };
    private readonly DispatcherTimer _outputTimer = new(DispatcherPriority.Background)
    {
        Interval = TimeSpan.FromMilliseconds(100)
    };
    private readonly object _outputLock = new();
    private readonly StringBuilder _pendingOutput = new();
    private readonly StackPanel _variableRows = new();
    private readonly Dictionary<string, VariableEditor> _variableEditors = new(StringComparer.Ordinal);
    private readonly ComboBox _variablePicker = new()
    {
        IsEditable = true, IsTextSearchEnabled = false, MaxDropDownHeight = 252
    };
    private readonly TextBlock _catalogHint = Text("", 12, LauncherTheme.Muted);
    private IReadOnlyList<VariableDefinition> _variableCatalog = [];
    private ICollectionView? _variableView;
    private string _variableSearch = "";
    private Button? _addVariable;
    private readonly ListBox _patches = new() { MaxHeight = 165 };
    private readonly TextBlock _variableSummary = Text("", 13, LauncherTheme.Muted);
    private readonly TextBlock _patchSummary = Text("", 13, LauncherTheme.Muted);
    private readonly TextBlock _game = Text("", 13, mono: true);
    private readonly TextBlock _runtime = Text("", 13, mono: true);
    private readonly TextBlock _overrides = Text("", 13, mono: true);
    private readonly TextBox _gameCommandLine = new() { FontFamily = LauncherTheme.Mono };
    private string _savedGameCommandLine = "";
    private Action? _graphicsAvailabilityChanged;
    private Button? _graphicsButton;
    private bool _editingGraphics;
    private readonly TextBox _patchPath = new() { FontFamily = LauncherTheme.Mono };
    private readonly CheckBox _precacheFirst = new() { Content = "Precache before launching" };
    private JsonObject _config = new();
    private CancellationTokenSource? _operation;
    private Task? _cancelRequest;
    private Button? _initializeConfig;
    private Button? _patchApplyButton;
    private Button? _patchRestoreButton;
    private Button? _openRunFolderButton;
    private Button? _exportRunButton;
    private string? _displayedProfile;
    private bool _configExists;
    private bool _loadingConfig = true;
    private bool _checkingStatus;
    private bool _changingPrecachePreference;
    private bool _submittingControl;
    private bool _ownsLaunch;
    private bool _changingProfiles;
    private bool _closeAfterOperation;

    public LauncherWindow(LauncherCommands commands)
    {
        _commands = commands;
        Title = "Vicio";
        Width = 1110;
        Height = 800;
        MinWidth = 760;
        MinHeight = 620;
        WindowStartupLocation = WindowStartupLocation.CenterScreen;
        WindowStyle = WindowStyle.None;
        ResizeMode = ResizeMode.CanResize;
        UseLayoutRounding = true;
        SnapsToDevicePixels = true;
        Background = LauncherTheme.ColorBrush("#FF000000");
        Foreground = Brushes.White;
        FontFamily = LauncherTheme.Sans;
        FontSize = 14;
        Resources.MergedDictionaries.Add(LauncherTheme.Load());
        WindowChrome.SetWindowChrome(this, new WindowChrome
        {
            CaptionHeight = 36,
            ResizeBorderThickness = new Thickness(6),
            GlassFrameThickness = new Thickness(0),
            CornerRadius = new CornerRadius(8),
            UseAeroCaptionButtons = false
        });
        AutomationProperties.SetLiveSetting(_session, AutomationLiveSetting.Polite);
        AutomationProperties.SetLiveSetting(_liveSummary, AutomationLiveSetting.Polite);
        AutomationProperties.SetLiveSetting(_patchResult, AutomationLiveSetting.Polite);

        _cancel = Button("Cancel", RequestCancellation);
        AutomationProperties.SetName(_cancel, "Cancel current command");
        AutomationProperties.SetName(_profiles, "Active profile");
        AutomationProperties.SetName(_navigation, "Launcher pages");
        AutomationProperties.SetLiveSetting(_session, AutomationLiveSetting.Polite);
        _profiles.SelectionChanged += (_, _) =>
        {
            if (!_changingProfiles)
            {
                UpdateProfileDetails();
                if (IsLoaded)
                {
                    if (ReferenceEquals(_pageHost.Content, _pages["Saves"])) _ = RefreshSavesAsync();
                    else _ = RefreshStorageLocationsAsync();
                }
            }
            _playProfiles.ItemsSource = _profiles.ItemsSource;
            _playProfiles.SelectedItem = _profiles.SelectedItem;
        };
        _playProfiles.SelectionChanged += (_, _) =>
        {
            if (!_changingProfiles && !Equals(_profiles.SelectedItem, _playProfiles.SelectedItem))
                _profiles.SelectedItem = _playProfiles.SelectedItem;
        };
        _outputTimer.Tick += (_, _) => FlushActivity();
        _statusTimer.Tick += async (_, _) => await RefreshSessionStatusAsync();
        Closed += (_, _) =>
        {
            _closed = true;
            _statusTimer.Stop();
            _reportRead?.Cancel();
        };

        AddPage("Play", "\uE768", BuildPlay());
        AddPage("Precache", "\uE895", BuildPrecache());
        AddPage("Variables", "\uE713", BuildVariables());
        AddPage("Patches", "\uE8F1", BuildPatches());
        AddPage("Plugins", "\uE74C", BuildPlugins());
        AddPage("Runs", "\uE81C", BuildRuns());
        AddPage("Saves", "\uE74E", BuildSaves());
        AddPage("Settings", "\uE115", BuildSettings());
        _navigation.SelectionChanged += (_, _) =>
        {
            if (_navigation.SelectedItem is ListBoxItem { Tag: string name })
                ShowPage(name);
        };

        Content = BuildShell();
        UpdateProfileDetails();
        SetControls();
        Navigate("Play");
        Loaded += OnLoaded;
        Closing += OnClosing;
    }

    public void Navigate(string name)
    {
        foreach (ListBoxItem item in _navigation.Items)
        {
            if (string.Equals((string)item.Tag, name, StringComparison.OrdinalIgnoreCase))
            {
                _navigation.SelectedItem = item;
                return;
            }
        }
    }

    private string Profile => _profiles.SelectedItem as string ?? "Default";
    private JsonObject? ProfileData => (_config["profiles"] as JsonObject)?[Profile] as JsonObject;
    private JsonObject? Variables => ProfileData?["variables"] as JsonObject;
    private JsonArray? Patches => ProfileData?["patches"] as JsonArray;

    private static string StringValue(JsonNode? value, string fallback = "") =>
        value is JsonValue scalar && scalar.TryGetValue<string>(out var text) ? text ?? fallback : fallback;

    private void AddPage(string name, string glyph, FrameworkElement view)
    {
        _pages.Add(name, view);
        var contents = new StackPanel { Orientation = Orientation.Horizontal };
        contents.Children.Add(IconTile(glyph, 24));
        var label = Text(name, 14, weight: FontWeights.SemiBold);
        label.Margin = new Thickness(9, 0, 0, 0);
        label.VerticalAlignment = VerticalAlignment.Center;
        contents.Children.Add(label);
        var item = new ListBoxItem { Content = contents, Tag = name };
        AutomationProperties.SetName(item, name);
        _navigation.Items.Add(item);
    }

    private void ShowPage(string name)
    {
        bool simple = name.Equals("Play", StringComparison.OrdinalIgnoreCase);
        if (_stripView is not null) _stripView.Visibility = simple ? Visibility.Collapsed : Visibility.Visible;
        if (_workspace is not null && _activityExpander is not null && _consoleView is not null && simple != _playVisible)
        {
            if (simple)
            {
                _advancedActivityExpanded = _activityExpander.IsExpanded;
                _activityExpander.Template = (ControlTemplate)FindResource("PlayConsoleTemplate");
                _activityExpander.IsExpanded = true;
            }
            else
            {
                _activityExpander.ClearValue(Control.TemplateProperty);
                _activityExpander.IsExpanded = _advancedActivityExpanded || _operation is not null;
            }
            _consoleView.Height = simple ? double.NaN : 152;
            _consoleView.Margin = simple ? new Thickness(0, 12, 0, 0) : new Thickness(0);
            _workspace.RowDefinitions[1].Height = simple ? GridLength.Auto : new GridLength(1, GridUnitType.Star);
            _workspace.RowDefinitions[2].Height = simple ? new GridLength(1, GridUnitType.Star) : GridLength.Auto;
            _pageHost.VerticalScrollBarVisibility = simple ? ScrollBarVisibility.Disabled : ScrollBarVisibility.Auto;
            _playVisible = simple;
        }
        _pageHost.Margin = simple ? new Thickness(0) : new Thickness(0, 14, 0, 12);
        var page = _pages[name];
        _pageHost.Content = page;
        _pageHost.ScrollToTop();
        if (name == "Runs") _ = RefreshRunsAsync();
        if (name == "Saves") _ = RefreshSavesAsync();
        if (name == "Plugins") _ = RefreshPluginsAsync();
        Dispatcher.BeginInvoke(DispatcherPriority.Loaded, new Action(() =>
        {
            if (ReferenceEquals(_pageHost.Content, page))
                LauncherTheme.Enter(page);
        }));
    }

    private UIElement BuildShell()
    {
        var shell = new Grid
        {
            Background = new LinearGradientBrush(
                Color.FromRgb(29, 18, 45), Color.FromRgb(15, 13, 28), 54)
        };
        shell.RowDefinitions.Add(new RowDefinition { Height = new GridLength(36) });
        shell.RowDefinitions.Add(new RowDefinition());
        shell.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        shell.Children.Add(BuildTitleBar());
        _progressStrip = BuildProgressStrip();
        Grid.SetRow(_progressStrip, 2);
        shell.Children.Add(_progressStrip);

        var body = new Grid();
        body.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(174) });
        body.ColumnDefinitions.Add(new ColumnDefinition());
        Grid.SetRow(body, 1);
        shell.Children.Add(body);
        body.Children.Add(BuildNavigationRail());

        var workspace = new Grid { Margin = new Thickness(22, 12, 20, 16) };
        _workspace = workspace;
        workspace.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        workspace.RowDefinitions.Add(new RowDefinition());
        workspace.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        Grid.SetColumn(workspace, 1);
        body.Children.Add(workspace);
        _stripView = BuildSessionStrip();
        workspace.Children.Add(_stripView);
        _pageHost.Margin = new Thickness(0, 14, 0, 12);
        Grid.SetRow(_pageHost, 1);
        workspace.Children.Add(_pageHost);
        _consoleView = BuildConsole();
        var activity = new Expander { Header = "Activity", IsExpanded = false, Content = _consoleView,
            Foreground = LauncherTheme.Muted, HorizontalContentAlignment = HorizontalAlignment.Stretch,
            VerticalContentAlignment = VerticalAlignment.Stretch };
        _activityExpander = activity;
        Grid.SetRow(activity, 2);
        workspace.Children.Add(activity);
        return shell;
    }

    private UIElement BuildTitleBar()
    {
        var titleBar = new DockPanel { LastChildFill = true };
        var controls = new StackPanel { Orientation = Orientation.Horizontal };
        DockPanel.SetDock(controls, Dock.Right);
        titleBar.Children.Add(controls);
        controls.Children.Add(CaptionButton("\uE921", "Minimize", () => SystemCommands.MinimizeWindow(this)));
        var maximize = CaptionButton("\uE922", "Maximize", () =>
        {
            if (WindowState == WindowState.Maximized)
                SystemCommands.RestoreWindow(this);
            else
                SystemCommands.MaximizeWindow(this);
        });
        StateChanged += (_, _) =>
        {
            bool maximized = WindowState == WindowState.Maximized;
            string caption = maximized ? "Restore down" : "Maximize";
            maximize.Content = maximized ? "\uE923" : "\uE922";
            maximize.ToolTip = caption;
            AutomationProperties.SetName(maximize, caption);
        };
        controls.Children.Add(maximize);
        controls.Children.Add(CaptionButton("\uE8BB", "Close", () => SystemCommands.CloseWindow(this)));
        var brand = new StackPanel { Orientation = Orientation.Horizontal, Margin = new Thickness(13, 0, 0, 0) };
        brand.Children.Add(IconTile("\uE7FC", 22));
        var wordmark = Text(Title, 13, weight: FontWeights.SemiBold);
        wordmark.Margin = new Thickness(8, 0, 0, 0);
        wordmark.VerticalAlignment = VerticalAlignment.Center;
        brand.Children.Add(wordmark);
        titleBar.Children.Add(brand);
        return new Border
        {
            Background = LauncherTheme.ColorBrush("#88000000"),
            BorderBrush = LauncherTheme.Divider,
            BorderThickness = new Thickness(0, 0, 0, 1),
            Child = titleBar
        };
    }

    private UIElement BuildNavigationRail()
    {
        var rail = new DockPanel { LastChildFill = true };
        var install = new StackPanel { Margin = new Thickness(2, 12, 2, 0) };
        DockPanel.SetDock(install, Dock.Bottom);
        rail.Children.Add(install);
        install.Children.Add(Text("V I C I O", 12, LauncherTheme.Primary, weight: FontWeights.SemiBold));
        rail.Children.Add(_navigation);
        return new Border
        {
            Child = rail,
            Padding = new Thickness(12, 15, 12, 16),
            BorderThickness = new Thickness(0, 0, 1, 0),
            BorderBrush = LauncherTheme.Divider,
            Background = LauncherTheme.ColorBrush("#26000000")
        };
    }

    private UIElement BuildSessionStrip()
    {
        var strip = new WrapPanel { VerticalAlignment = VerticalAlignment.Center };
        var profileGroup = new StackPanel
        {
            Orientation = Orientation.Horizontal,
            Margin = new Thickness(0, 0, 16, 0),
            VerticalAlignment = VerticalAlignment.Center
        };
        var profileLabel = Text("Profile", 12, LauncherTheme.Muted);
        profileLabel.Margin = new Thickness(0, 0, 7, 0);
        profileLabel.VerticalAlignment = VerticalAlignment.Center;
        profileGroup.Children.Add(profileLabel);
        profileGroup.Children.Add(_profiles);
        var manage = CommandButton("Manage profiles", ManageProfilesAsync);
        manage.Margin = new Thickness(6, 0, 0, 0);
        profileGroup.Children.Add(manage);
        strip.Children.Add(profileGroup);

        var actions = new WrapPanel { VerticalAlignment = VerticalAlignment.Center };
        var badgeContents = new StackPanel { Orientation = Orientation.Horizontal };
        badgeContents.Children.Add(_sessionIndicator);
        badgeContents.Children.Add(_session);
        actions.Children.Add(new Border
        {
            Background = LauncherTheme.ColorBrush("#26000000"),
            BorderBrush = LauncherTheme.Divider,
            BorderThickness = new Thickness(1),
            CornerRadius = new CornerRadius(8),
            Padding = new Thickness(8, 5, 8, 5),
            Margin = new Thickness(0, 3, 6, 3),
            VerticalAlignment = VerticalAlignment.Center,
            Child = badgeContents
        });
        _cancel.Margin = new Thickness(6, 0, 0, 0);
        _cancel.Visibility = Visibility.Collapsed;
        actions.Children.Add(_cancel);
        strip.Children.Add(actions);
        return new Border
        {
            Child = strip,
            Padding = new Thickness(10, 6, 10, 6),
            Background = LauncherTheme.Glass,
            BorderBrush = LauncherTheme.Divider,
            BorderThickness = new Thickness(1),
            CornerRadius = new CornerRadius(8)
        };
    }

    private Border BuildProgressStrip()
    {
        var content = new Grid();
        content.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(230) });
        content.ColumnDefinitions.Add(new ColumnDefinition());
        content.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
        _progressName = Text("", 12, LauncherTheme.Muted);
        _progressName.TextWrapping = TextWrapping.NoWrap;
        _progressName.TextTrimming = TextTrimming.CharacterEllipsis;
        content.Children.Add(_progressName);
        _progressBar = new ProgressBar
        {
            Height = 6, Foreground = LauncherTheme.Primary, Background = LauncherTheme.Glass,
            Margin = new Thickness(12, 0, 12, 0), VerticalAlignment = VerticalAlignment.Center
        };
        Grid.SetColumn(_progressBar, 1);
        content.Children.Add(_progressBar);
        AutomationProperties.SetName(_progressBar, "Startup progress");
        _progressAmount = Text("", 12, LauncherTheme.Muted);
        Grid.SetColumn(_progressAmount, 2);
        content.Children.Add(_progressAmount);
        return new Border
        {
            Visibility = Visibility.Collapsed, Child = content,
            Padding = new Thickness(15, 5, 15, 5), BorderThickness = new Thickness(0, 1, 0, 0),
            BorderBrush = LauncherTheme.Divider, Background = LauncherTheme.Glass
        };
    }

    private void ReportProgress(CancellationTokenSource owner, LauncherProgress progress)
    {
        Dispatcher.BeginInvoke(new Action(() =>
        {
            if (!ReferenceEquals(_operation, owner)) return;
            if (progress.Operation == "download") _downloadProgress = progress.State == "running" ? progress : null;
            if (progress.Operation == "precache") _precacheProgress = progress.State == "running" ? progress : null;
            if (progress.State == "failed")
                AppendActivity(progress.Message + Environment.NewLine, LauncherTheme.Danger);
            var active = _downloadProgress ?? _precacheProgress;
            UpdateProgressStrip(active ?? progress);
            if (active is null)
            {
                CloseProgressDialog();
                return;
            }
            if (_progressDialog is { } open)
            {
                open.Report(active);
                return;
            }
            var dialog = new OperationProgressDialog(this, RequestCancellation, PlayAnyway) { Owner = this };
            _progressDialog = dialog;
            dialog.Report(active);
            dialog.ShowDialog();
            if (ReferenceEquals(_progressDialog, dialog)) _progressDialog = null;
        }));
    }

    private void UpdateProgressStrip(LauncherProgress progress)
    {
        if (_progressStrip is null || _progressName is null || _progressBar is null || _progressAmount is null) return;
        _progressStrip.Visibility = Visibility.Visible;
        string operation = progress.Operation == "download" ? "Download" : "Precache";
        string state = progress.State switch
        {
            "completed" or "complete" => " - complete",
            "failed" => " - failed",
            "canceled" or "cancelled" => " - canceled",
            _ => ""
        };
        _progressName.Text = $"{operation} / {progress.Stage}{state}";
        _progressName.ToolTip = progress.Message;
        _progressAmount.Text = OperationProgressDialog.UpdateBar(_progressBar, progress);
    }

    private void FinishProgress()
    {
        var active = _downloadProgress ?? _precacheProgress;
        if (active is not null)
        {
            string state = ReferenceEquals(_session.Foreground, LauncherTheme.Danger) ? "failed" :
                ReferenceEquals(_session.Foreground, LauncherTheme.Warning) ? "canceled" : "completed";
            UpdateProgressStrip(active with { State = state });
        }
        _precacheProgress = null;
        _downloadProgress = null;
        CloseProgressDialog();
    }

    private void CloseProgressDialog()
    {
        if (_progressDialog is not { } dialog) return;
        _progressDialog = null;
        dialog.Dismiss();
    }

    private Border BuildConsole()
    {
        var panel = new DockPanel { LastChildFill = true };
        var header = new DockPanel { Margin = new Thickness(0, 0, 0, 9) };
        var actions = new StackPanel { Orientation = Orientation.Horizontal };
        DockPanel.SetDock(actions, Dock.Right);
        header.Children.Add(actions);
        _jumpToLatest = Button("Jump to latest", FollowConsole);
        _jumpToLatest.Visibility = Visibility.Collapsed;
        var copy = Button("Copy", () => CopyText(new TextRange(_activity.Document.ContentStart,
            _activity.Document.ContentEnd).Text));
        AutomationProperties.SetName(copy, "Copy console text");
        var clear = Button("Clear", () =>
        {
            _activity.Document.Blocks.Clear();
            _consoleCharacters = 0;
            _emptyConsole.Visibility = Visibility.Visible;
            FollowConsole();
        });
        AutomationProperties.SetName(clear, "Clear displayed console text");
        AddButtons(actions, _jumpToLatest, copy, clear);
        var heading = Text("Console", 15, weight: FontWeights.SemiBold);
        heading.VerticalAlignment = VerticalAlignment.Center;
        header.Children.Add(heading);
        DockPanel.SetDock(header, Dock.Top);
        panel.Children.Add(header);

        AutomationProperties.SetName(_activity, "Startup console output");
        _activity.AddHandler(ScrollViewer.ScrollChangedEvent, new ScrollChangedEventHandler(ConsoleScrolled));
        var body = new Grid();
        body.Children.Add(_activity);
        _emptyConsole.IsHitTestVisible = false;
        _emptyConsole.VerticalAlignment = VerticalAlignment.Top;
        body.Children.Add(_emptyConsole);
        panel.Children.Add(new Border
        {
            Background = LauncherTheme.ColorBrush("#FF141021"),
            BorderBrush = LauncherTheme.Divider,
            BorderThickness = new Thickness(1),
            CornerRadius = new CornerRadius(8),
            Padding = new Thickness(10, 9, 10, 9),
            Child = body
        });
        return new Border { Height = 152, Child = panel };
    }

    private FrameworkElement BuildPlay()
    {
        var hero = new Grid { MinHeight = 264, ClipToBounds = true };
        hero.Children.Add(new VaporScene());
        var launch = new StackPanel { Margin = new Thickness(26, 20, 20, 20), MaxWidth = 470,
            HorizontalAlignment = HorizontalAlignment.Left, VerticalAlignment = VerticalAlignment.Center };
        launch.Children.Add(Text("Vicio", 34, weight: FontWeights.Bold));
        var label = Text("Profile", 12, LauncherTheme.Muted);
        label.Margin = new Thickness(0, 13, 0, 5);
        launch.Children.Add(label);
        var actions = new WrapPanel();
        launch.Children.Add(actions);
        _playProfiles.Margin = new Thickness(0, 0, 8, 0);
        AutomationProperties.SetName(_playProfiles, "Play profile");
        actions.Children.Add(_playProfiles);
        _commandControls.Add(_playProfiles);
        var start = CommandButton("_Play", () => RunProfileAsync("Launch", ["launch", "--wait"]), "PrimaryButton");
        _playStart = start;
        start.Width = 172;
        start.Height = 52;
        start.FontSize = 18;
        _playProfiles.VerticalAlignment = VerticalAlignment.Center;
        actions.Children.Add(start);
        _playStop = Button("Stop session", RequestCancellation);
        _playStop.Margin = new Thickness(8, 0, 0, 0);
        _playStop.Visibility = Visibility.Collapsed;
        actions.Children.Add(_playStop);

        var status = new WrapPanel { Margin = new Thickness(0, 9, 0, 0) };
        AutomationProperties.SetName(_playLight, "Launch readiness");
        _playLight.MouseLeftButtonUp += async (_, _) => { if (_readiness == Readiness.NotFound) await ChooseExecutableAsync("game"); };
        status.Children.Add(_playLight);
        _playStatus.VerticalAlignment = VerticalAlignment.Center;
        status.Children.Add(_playStatus);
        _playPrecache = Button("Precache", () => _ = PrecacheAllAsync());
        _playPrecache.Margin = new Thickness(12, 0, 0, 0);
        _playPrecache.ToolTip = "Prepare every recorded shader and pipeline now. Only needed once per runtime.";
        status.Children.Add(_playPrecache);
        launch.Children.Add(status);
        hero.Children.Add(launch);
        return hero;
    }

    private FrameworkElement BuildSettings()
    {
        var page = Page("Settings", "Installation files, profiles and launch details.");
        var config = new StackPanel();
        var executables = new UniformGrid { Columns = 2, Margin = new Thickness(0, 8, 0, 12) };
        executables.Children.Add(Field("Runtime executable", _runtime));
        executables.Children.Add(Field("Game executable", _game));
        config.Children.Add(Text("Installation settings", 18, weight: FontWeights.SemiBold));
        config.Children.Add(executables);
        var configActions = new WrapPanel();
        AddButtons(configActions,
            CommandButton("Open configuration", () =>
            {
                if (_configExists)
                    OpenPath(_commands.ConfigPath);
                else
                    SetSession("Create configuration first", LauncherTheme.Warning);
                return Task.CompletedTask;
            }),
            CommandButton("Reload configuration", ReloadConfigAsync));
        _initializeConfig = CommandButton("Create configuration", () =>
            RunAsync("Create configuration", new[] { "config", "init" }, refreshConfig: true));
        configActions.Children.Add(_initializeConfig);
        configActions.Children.Add(CommandButton("Choose game", () => ChooseExecutableAsync("game")));
        configActions.Children.Add(CommandButton("Choose runtime", () => ChooseExecutableAsync("runtime")));
        configActions.Children.Add(CommandButton("Manage profiles", ManageProfilesAsync));
        configActions.Children.Add(Button("Open folder", () => OpenPath(_commands.InstallDirectory)));
        config.Children.Add(configActions);
        page.Children.Add(LauncherTheme.Card(config));
        var arguments = new StackPanel();
        AutomationProperties.SetName(_gameCommandLine, "Game command line");
        arguments.Children.Add(Field("Game command line", _gameCommandLine));
        arguments.Children.Add(Text("Arguments for the game. The selected runtime must support title arguments.", 12, LauncherTheme.Muted));
        var saveArguments = CommandButton("Save command line", () =>
            RunAsync("Save game command line", ["profile", "arguments", Profile, "--command-line", _gameCommandLine.Text], refreshConfig: true));
        saveArguments.HorizontalAlignment = HorizontalAlignment.Left;
        saveArguments.Margin = new Thickness(0, 8, 0, 0);
        arguments.Children.Add(saveArguments);
        page.Children.Add(WithGap(LauncherTheme.Card(arguments), top: true));
        var details = Field("Profile overrides", _overrides);
        details.Margin = new Thickness(0, 14, 0, 0);
        page.Children.Add(details);
        return page;
    }

    private void UpdateGameCommandLine(bool profileChanged)
    {
        string value = ProfileData?["gameCommandLine"] is JsonValue commandLine && commandLine.TryGetValue<string>(out var raw)
            ? raw ?? "" : ProfileData?["arguments"] is JsonArray previous
                ? string.Join(" ", previous.Select(entry => QuoteTitleArgument(StringValue(entry))))
                : "";
        if (profileChanged || _gameCommandLine.Text == _savedGameCommandLine) _gameCommandLine.Text = value;
        _savedGameCommandLine = value;
    }

    private static string QuoteTitleArgument(string argument)
    {
        if (argument.Length > 0 && !argument.Any(char.IsWhiteSpace) && !argument.Contains('"')) return argument;
        var text = new StringBuilder().Append('"');
        int backslashes = 0;
        foreach (char character in argument)
        {
            if (character == '\\')
            {
                backslashes++;
                continue;
            }
            text.Append('\\', character == '"' ? backslashes * 2 + 1 : backslashes).Append(character);
            backslashes = 0;
        }
        return text.Append('\\', backslashes * 2).Append('"').ToString();
    }

    private async Task ChooseExecutableAsync(string field)
    {
        var picker = new OpenFileDialog { Title = field == "game" ? "Choose the game executable" : "Choose the VIctory runtime",
            Filter = "Executables (*.exe)|*.exe", CheckFileExists = true };
        if (picker.ShowDialog(this) == true)
        {
            await RunAsync("Update installation", new[] { "config", "set", field, picker.FileName }, refreshConfig: true);
            if (!_closed) await UpdateReadinessAsync();
        }
    }

    private FrameworkElement BuildPrecache()
    {
        var page = Page("Precache", "Compile shader and pipeline caches before a game session.");
        var card = new StackPanel();
        card.Children.Add(Text("Compile caches", 18, weight: FontWeights.SemiBold));
        var inputs = new UniformGrid { Columns = 2, Margin = new Thickness(0, 14, 0, 6) };
        var stage = new ComboBox { ItemsSource = new[] { "Shaders and pipelines", "Shaders", "Pipelines" }, SelectedIndex = 0 };
        AutomationProperties.SetName(stage, "Precache stage");
        var jobs = new TextBox { FontFamily = LauncherTheme.Mono };
        AutomationProperties.SetName(jobs, "Parallel jobs");
        inputs.Children.Add(Field("Stage", stage));
        inputs.Children.Add(Field("Parallel jobs (optional)", jobs));
        card.Children.Add(inputs);
        var hint = Text("Leave jobs blank to use the runtime default.", 13, LauncherTheme.Muted);
        hint.Margin = new Thickness(0, 0, 0, 14);
        card.Children.Add(hint);
        _precacheFirst.Content = "Precache before launching this profile";
        _precacheFirst.Margin = new Thickness(0, 0, 0, 16);
        _precacheFirst.Checked += async (_, _) => await SavePrecachePreferenceAsync(true);
        _precacheFirst.Unchecked += async (_, _) => await SavePrecachePreferenceAsync(false);
        _commandControls.Add(_precacheFirst);
        card.Children.Add(_precacheFirst);
        var compile = CommandButton("_Start precache", () =>
        {
            var args = new List<string> { "precache", "--stage", stage.SelectedIndex switch
            {
                1 => "shaders",
                2 => "pipelines",
                _ => "all"
            } };
            string count = jobs.Text.Trim();
            if (count.Length != 0)
            {
                if (!int.TryParse(count, NumberStyles.None, CultureInfo.InvariantCulture, out int workers) || workers < 1)
                {
                    SetSession("Enter a positive job count", LauncherTheme.Warning);
                    jobs.Focus();
                    return Task.CompletedTask;
                }
                args.Add("--jobs");
                args.Add(workers.ToString(CultureInfo.InvariantCulture));
            }
            return RunProfileAsync("Precache", args.ToArray());
        }, "PrimaryButton");
        _precacheStart = compile;
        compile.HorizontalAlignment = HorizontalAlignment.Left;
        card.Children.Add(compile);
        page.Children.Add(LauncherTheme.Card(card, emphasized: true));
        page.Children.Add(WithGap(BuildCacheControls(), top: true));
        return page;
    }

    private async Task SavePrecachePreferenceAsync(bool enabled)
    {
        if (_changingPrecachePreference || _loadingConfig || _operation is not null) return;
        await RunAsync("Save precache preference", ["profile", "precache", Profile, enabled ? "on" : "off"], refreshConfig: true);
        UpdatePrecachePreference();
    }

    private void UpdatePrecachePreference()
    {
        _changingPrecachePreference = true;
        _precacheFirst.IsChecked = ProfileData?["precacheBeforeLaunch"]?.GetValue<bool>() ?? true;
        _changingPrecachePreference = false;
    }

    private FrameworkElement BuildVariables()
    {
        var page = Page("Variables", "Edit saved environment overrides and apply supported values to the current session.");
        var catalog = new StackPanel();
        var picker = new DockPanel { LastChildFill = true };
        _addVariable = Button("Add variable", AddPickedVariable, "PrimaryButton");
        _addVariable.Margin = new Thickness(8, 0, 0, 0);
        DockPanel.SetDock(_addVariable, Dock.Right);
        picker.Children.Add(_addVariable);
        _variablePicker.DisplayMemberPath = nameof(VariableDefinition.Name);
        TextSearch.SetTextPath(_variablePicker, nameof(VariableDefinition.Name));
        AutomationProperties.SetName(_variablePicker, "Search available variables");
        _variablePicker.AddHandler(TextBoxBase.TextChangedEvent, new TextChangedEventHandler(SearchVariables));
        _variablePicker.SelectionChanged += (_, _) => UpdateVariableControls();
        _variablePicker.DropDownOpened += (_, _) =>
        {
            if (!_variablePicker.IsKeyboardFocusWithin) _variableSearch = "";
            _variableView?.Refresh();
        };
        picker.Children.Add(_variablePicker);
        catalog.Children.Add(Field("Search available variables", picker));
        catalog.Children.Add(_catalogHint);
        _graphicsButton = NewButton("Graphics & performance", "GhostButton");
        _graphicsButton.Click += async (_, _) => await EditGraphicsAsync();
        _graphicsButton.HorizontalAlignment = HorizontalAlignment.Left;
        _graphicsButton.Margin = new Thickness(0, 11, 0, 0);
        catalog.Children.Add(_graphicsButton);
        page.Children.Add(LauncherTheme.Card(catalog, emphasized: true));

        var saved = new StackPanel();
        saved.Children.Add(Text("Profile overrides", 17, weight: FontWeights.SemiBold));
        _liveSummary.Margin = new Thickness(0, 5, 0, 8);
        saved.Children.Add(_liveSummary);
        saved.Children.Add(_variableSummary);
        saved.Children.Add(_variableRows);
        page.Children.Add(WithGap(LauncherTheme.Card(saved), top: true));
        return page;
    }

    private sealed record VariableEditor(TextBox Value, Button Save, Button Remove, Button Apply, TextBlock Feedback, FrameworkElement View)
    {
        internal string? Saved { get; set; }
    }

    private async Task EditGraphicsAsync()
    {
        if (_editingGraphics) return;
        _editingGraphics = true;
        SetControls();
        try
        {
            string profile = Profile;
            var graphics = await Task.Run(() => (_commands.ReadGraphicsOptions(), _commands.ReadGraphicsSettings(profile)));
            var original = new Dictionary<string, string>(graphics.Item2, StringComparer.Ordinal);
            var changed = new Dictionary<string, string>(StringComparer.Ordinal);
            var liveBaseline = new Dictionary<string, string>(original, StringComparer.Ordinal);
            IReadOnlyList<XmlSetting> xml = [];
            string xmlPath = "", xmlError = "";
            try
            {
                var settings = await Task.Run(() => (_commands.ReadStorageLocations(profile), _commands.ReadGameSettingsXml(profile)));
                xmlPath = settings.Item1.SettingsXml;
                xml = settings.Item2;
            }
            catch (Exception error) { xmlError = error.Message; }

            if (_closed) return;
            var savedXml = xml.ToDictionary(setting => setting.Key, setting => setting.Value, StringComparer.Ordinal);
            var changedXml = new Dictionary<string, string>(StringComparer.Ordinal);
            var dialog = new Window
            {
                Owner = this, WindowStartupLocation = WindowStartupLocation.CenterOwner,
                Title = "Vicio - Graphics & performance",
                Width = Math.Min(720, SystemParameters.WorkArea.Width),
                Height = Math.Min(680, SystemParameters.WorkArea.Height),
                MinWidth = 524, MinHeight = 420, ShowInTaskbar = false,
                Background = (Brush)FindResource("Surface"), Foreground = Brushes.White, FontFamily = LauncherTheme.Sans
            };
            dialog.Resources.MergedDictionaries.Add(Resources.MergedDictionaries[0]);
            var panel = new DockPanel { Margin = new Thickness(20), LastChildFill = true };
            var heading = Text("Graphics & performance", 23, weight: FontWeights.SemiBold);
            heading.Margin = new Thickness(0, 0, 0, 13);
            DockPanel.SetDock(heading, Dock.Top);
            panel.Children.Add(heading);

            var tabs = new ListBox();
            AddListRow(tabs, "graphics", "F1 settings");
            AddListRow(tabs, "xml", "Game settings");
            AutomationProperties.SetName(tabs, "Settings categories");
            var body = new ScrollViewer { VerticalScrollBarVisibility = ScrollBarVisibility.Auto,
                HorizontalScrollBarVisibility = ScrollBarVisibility.Disabled, Margin = new Thickness(12, 0, 0, 0) };
            var sides = new Grid();
            sides.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(148) });
            sides.ColumnDefinitions.Add(new ColumnDefinition());
            sides.Children.Add(tabs);
            Grid.SetColumn(body, 1);
            sides.Children.Add(body);

            var feedback = Text("", 13, LauncherTheme.Muted);
            AutomationProperties.SetLiveSetting(feedback, AutomationLiveSetting.Polite);
            var liveHint = Text("", 12, LauncherTheme.Muted);
            var actions = new WrapPanel { Margin = new Thickness(0, 8, 0, 0) };
            var save = NewButton("Save for next launch", "PrimaryButton");
            var apply = NewButton("Apply live changes", "GhostButton");
            var close = Button("Close", dialog.Close);
            AddButtons(actions, save, apply, close);
            var footer = new StackPanel { Margin = new Thickness(0, 14, 0, 0) };
            footer.Children.Add(liveHint);
            footer.Children.Add(feedback);
            footer.Children.Add(actions);
            DockPanel.SetDock(footer, Dock.Bottom);
            panel.Children.Add(footer);
            panel.Children.Add(sides);
            dialog.Content = panel;

            bool working = false;
            bool XmlSelected() => tabs.SelectedIndex == 1;
            bool HasLiveSettings() => _sessionOverview is { Running: true } && _liveVariables.Count > 0;
            bool IsLive(string key) => HasLiveSettings() && _liveVariables.Contains(key);
            Dictionary<string, string> SelectedChanges() => XmlSelected() ? changedXml : changed;
            Dictionary<string, string> LiveChanges()
            {
                var draft = new Dictionary<string, string>(original, StringComparer.Ordinal);
                foreach (var (key, value) in changed) draft[key] = value;
                return draft.Where(pair => IsLive(pair.Key) && (!liveBaseline.TryGetValue(pair.Key, out var value) || value != pair.Value))
                    .ToDictionary(pair => pair.Key, pair => pair.Value, StringComparer.Ordinal);
            }
            void UpdateButtons()
            {
                bool xmlTab = XmlSelected();
                bool hasLive = HasLiveSettings();
                int liveEdits = LiveChanges().Count;
                string[] nextLaunch = graphics.Item1.Where(option => changed.ContainsKey(option.Key) && !IsLive(option.Key))
                    .Select(option => option.Name).ToArray();
                liveHint.Visibility = apply.Visibility = xmlTab ? Visibility.Collapsed : Visibility.Visible;
                liveHint.Text = !hasLive ? "This session does not advertise live graphics settings."
                    : liveEdits == 0 ? "Edit a supported setting to apply it to this session."
                    : $"{liveEdits} changed settings can apply live.";
                if (nextLaunch.Length > 0)
                {
                    string names = string.Join(", ", nextLaunch.Take(4));
                    if (nextLaunch.Length > 4) names += $" and {nextLaunch.Length - 4} more";
                    liveHint.Text += $" Next launch only: {names}.";
                    if (!StorageIdle) liveHint.Text += " Save for the next launch after the current session stops.";
                    liveHint.ToolTip = "Next launch only: " + string.Join(", ", nextLaunch);
                }
                else liveHint.ToolTip = null;
                save.IsEnabled = !working && SelectedChanges().Count > 0 && StorageIdle;
                apply.IsEnabled = !working && !xmlTab && liveEdits > 0 && !_submittingControl &&
                    _cancelRequest is null && (_operation is null || _ownsLaunch);
                close.IsEnabled = !working;
            }
            var graphicsView = BuildGraphicsOptions(graphics.Item1, original, changed, UpdateButtons);
            var xmlView = BuildXmlOptions(xml, xmlPath, xmlError, savedXml, changedXml, UpdateButtons);
            tabs.SelectionChanged += (_, _) =>
            {
                save.Content = XmlSelected() ? "Save game settings" : "Save for next launch";
                body.Content = XmlSelected() ? xmlView : graphicsView;
                body.ScrollToTop();
                feedback.Text = "";
                UpdateButtons();
            };
            tabs.SelectedIndex = 0;
            save.Click += async (_, _) =>
            {
                if (working || !StorageIdle || SelectedChanges().Count == 0) return;
                bool saveXml = XmlSelected();
                var draft = SelectedChanges();
                var submitted = new Dictionary<string, string>(draft, StringComparer.Ordinal);
                working = true;
                tabs.IsEnabled = body.IsEnabled = false;
                UpdateButtons();
                feedback.Foreground = LauncherTheme.Muted;
                feedback.Text = "Saving settings...";
                try
                {
                    await Task.Run(() => saveXml
                        ? _commands.SaveGameSettingsXmlAsync(submitted, CancellationToken.None, profile)
                        : _commands.SaveGraphicsSettingsAsync(submitted, CancellationToken.None, profile));
                    var baseline = saveXml ? savedXml : original;
                    foreach (var (key, value) in submitted) baseline[key] = value;
                    draft.Clear();
                    feedback.Foreground = LauncherTheme.Success;
                    feedback.Text = saveXml ? "Saved game settings." : "Saved F1 settings for the next launch.";
                }
                catch (Exception error)
                {
                    feedback.Foreground = LauncherTheme.Danger;
                    feedback.Text = "Could not save settings: " + error.Message;
                }
                finally
                {
                    working = false;
                    tabs.IsEnabled = body.IsEnabled = true;
                    UpdateButtons();
                }
            };
            apply.Click += async (_, _) =>
            {
                if (!apply.IsEnabled) return;
                var liveChanges = LiveChanges().ToArray();
                if (liveChanges.Length == 0) return;
                var args = new List<string> { "settings", "apply" };
                foreach (var (key, value) in liveChanges)
                {
                    args.Add("--set");
                    args.Add($"{key}={value}");
                }
                working = true;
                tabs.IsEnabled = body.IsEnabled = false;
                UpdateButtons();
                try
                {
                    int result = await SubmitControlAsync("Apply graphics settings live", args.ToArray(), feedback);
                    if (result == 0)
                    {
                        foreach (var (key, value) in liveChanges) liveBaseline[key] = value;
                        SetLiveText(feedback, liveChanges.Length == 1
                            ? "Applied 1 live change. Save separately for the next launch."
                            : $"Applied {liveChanges.Length} live changes. Save separately for the next launch.");
                    }
                }
                finally
                {
                    working = false;
                    tabs.IsEnabled = body.IsEnabled = true;
                    UpdateButtons();
                }
            };
            dialog.Closing += (_, args) =>
            {
                if (working) args.Cancel = true;
                else if (changed.Count + changedXml.Count > 0)
                    args.Cancel = MessageBox.Show(dialog, "Discard unsaved changes?", "Unsaved settings",
                        MessageBoxButton.OKCancel, MessageBoxImage.Warning, MessageBoxResult.Cancel) != MessageBoxResult.OK;
            };
            _graphicsAvailabilityChanged = UpdateButtons;
            try { dialog.ShowDialog(); }
            finally { _graphicsAvailabilityChanged = null; }
        }
        catch (Exception error)
        {
            SetSession("Could not open graphics settings", LauncherTheme.Danger);
            AppendActivity($"Graphics settings: {error.Message}{Environment.NewLine}", LauncherTheme.Danger);
        }
        finally
        {
            _editingGraphics = false;
            if (!_closed) SetControls();
        }
    }

    private StackPanel BuildGraphicsOptions(IReadOnlyList<GraphicsOption> options, Dictionary<string, string> original,
        Dictionary<string, string> changed, Action update)
    {
        var pane = new StackPanel();
        foreach (var group in options.GroupBy(option => option.Group))
        {
            var title = Text(group.Key, 17, weight: FontWeights.SemiBold);
            title.Margin = new Thickness(0, 8, 0, 5);
            pane.Children.Add(title);
            foreach (var option in group)
            {
                original.TryGetValue(option.Key, out var saved);
                void SetValue(string value)
                {
                    TrackSetting(original, changed, option.Key, value);
                    update();
                }

                FrameworkElement input;
                if (option.Editor == "toggle")
                {
                    var toggle = new CheckBox
                    {
                        IsChecked = saved is null ? null : ToggleEnabled(saved),
                        Content = "Enabled",
                        Foreground = Brushes.White
                    };
                    toggle.Click += (_, _) =>
                    {
                        if (option.Choices.FirstOrDefault(choice => ToggleEnabled(choice.Value) == (toggle.IsChecked == true)) is { } choice)
                            SetValue(choice.Value);
                    };
                    input = toggle;
                }
                else if (option.Editor == "slider" && option.Minimum is double minimum && option.Maximum is double maximum)
                {
                    bool present = double.TryParse(saved, NumberStyles.Float, CultureInfo.InvariantCulture, out double value);
                    double initial = present ? Math.Clamp(value, minimum, maximum) : minimum;
                    var slider = new Slider
                    {
                        Minimum = minimum, Maximum = maximum, Value = initial,
                        TickFrequency = option.Step ?? 1, IsSnapToTickEnabled = true
                    };
                    AutomationProperties.SetName(slider, option.Name);
                    var amount = Text(present ? DisplaySliderValue(initial, option.Unit) : "Runtime default", 12, LauncherTheme.Muted);
                    slider.ValueChanged += (_, _) =>
                    {
                        amount.Text = DisplaySliderValue(slider.Value, option.Unit);
                        SetValue(slider.Value.ToString("0.######", CultureInfo.InvariantCulture));
                    };
                    var scale = new StackPanel();
                    scale.Children.Add(slider);
                    scale.Children.Add(amount);
                    var alternative = option.Choices.FirstOrDefault(choice =>
                        !double.TryParse(choice.Value, NumberStyles.Float, CultureInfo.InvariantCulture, out _));
                    if (alternative is not null)
                    {
                        var useAlternative = new CheckBox
                        {
                            Content = alternative.Label, IsChecked = alternative.Value == saved,
                            Foreground = Brushes.White, Margin = new Thickness(0, 5, 0, 0)
                        };
                        AutomationProperties.SetName(useAlternative, $"{option.Name} {alternative.Label}");
                        slider.IsEnabled = useAlternative.IsChecked != true;
                        if (!slider.IsEnabled) amount.Text = alternative.Label;
                        useAlternative.Click += (_, _) =>
                        {
                            slider.IsEnabled = useAlternative.IsChecked != true;
                            amount.Text = slider.IsEnabled ? DisplaySliderValue(slider.Value, option.Unit) : alternative.Label;
                            SetValue(slider.IsEnabled ? slider.Value.ToString("0.######", CultureInfo.InvariantCulture) : alternative.Value);
                        };
                        scale.Children.Add(useAlternative);
                    }
                    input = scale;
                }
                else
                {
                    var choices = new ComboBox
                    {
                        ItemsSource = option.Choices, DisplayMemberPath = nameof(GraphicsChoice.Label),
                        SelectedValuePath = nameof(GraphicsChoice.Value), SelectedValue = saved
                    };
                    choices.SelectionChanged += (_, _) =>
                    {
                        if (choices.SelectedValue is string value) SetValue(value);
                    };
                    input = choices;
                }
                AutomationProperties.SetName(input, option.Name);
                pane.Children.Add(Field(option.Name, input));
            }
        }
        return pane;
    }

    private static string DisplaySliderValue(double value, string unit)
        => value.ToString("0.##", CultureInfo.CurrentCulture) + (unit.Length == 0 ? "" : " " + unit);

    private static bool ToggleEnabled(string value) => value is "1" or "on" or "true";

    private static void TrackSetting(IReadOnlyDictionary<string, string> original, IDictionary<string, string> changed,
        string key, string value)
    {
        if (original.TryGetValue(key, out var saved) && saved == value) changed.Remove(key);
        else changed[key] = value;
    }

    private static StackPanel BuildXmlOptions(IReadOnlyList<XmlSetting> settings, string path, string error,
        Dictionary<string, string> original, Dictionary<string, string> changed, Action update)
    {
        var pane = new StackPanel();
        if (error.Length > 0)
        {
            pane.Children.Add(Text("Could not read game settings XML: " + error, 13, LauncherTheme.Warning));
            return pane;
        }
        pane.Children.Add(Text(path.Length == 0 ? "No game settings XML found for this home." : path, 12, LauncherTheme.Muted, mono: true));
        foreach (var group in settings.GroupBy(setting => setting.Group))
        {
            var title = Text(group.Key, 17, weight: FontWeights.SemiBold);
            title.Margin = new Thickness(0, 8, 0, 5);
            pane.Children.Add(title);
            foreach (var setting in group)
            {
                var input = new TextBox { Text = setting.Value, FontFamily = LauncherTheme.Mono };
                AutomationProperties.SetName(input, $"{setting.Group} {setting.Name}");
                input.TextChanged += (_, _) =>
                {
                    TrackSetting(original, changed, setting.Key, input.Text);
                    update();
                };
                pane.Children.Add(Field(setting.Name, input));
            }
        }
        return pane;
    }

    private async Task RefreshVariableCatalogAsync()
    {
        try
        {
            SetVariableCatalog(await Task.Run(() => VariableCatalog.Load(_commands.InstallDirectory)));
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException)
        {
            _catalogHint.Text = "Could not read variables.txt: " + error.Message;
        }
    }

    private void SetVariableCatalog(IReadOnlyList<VariableDefinition> catalog)
    {
        _variableCatalog = catalog;
        var view = CollectionViewSource.GetDefaultView(catalog.ToArray());
        view.Filter = item => item is VariableDefinition definition &&
            !_variableEditors.ContainsKey(definition.Name) && (definition.Name.Contains(_variableSearch, StringComparison.OrdinalIgnoreCase)
                || definition.Description.Contains(_variableSearch, StringComparison.OrdinalIgnoreCase));
        _variableView = view;
        _variablePicker.ItemsSource = view;
        UpdateVariableControls();
    }

    private void FilterVariableCatalog(string text, bool open)
    {
        _variableSearch = text.Trim();
        _variableView?.Refresh();
        if (open) _variablePicker.IsDropDownOpen = _variablePicker.HasItems;
    }

    private void SearchVariables(object sender, TextChangedEventArgs e)
    {
        if (e.OriginalSource is not TextBox editor) return;
        if (editor.IsKeyboardFocusWithin && (_variablePicker.SelectedItem is not VariableDefinition selected ||
            !string.Equals(selected.Name, editor.Text, StringComparison.Ordinal)))
        {
            FilterVariableCatalog(editor.Text, open: true);
        }
        UpdateVariableControls();
    }

    private VariableDefinition? PickedVariable()
    {
        string name = _variablePicker.Text.Trim();
        return _variableCatalog.FirstOrDefault(option => string.Equals(name, option.Name, StringComparison.OrdinalIgnoreCase)
            && !_variableEditors.ContainsKey(option.Name));
    }

    private void AddPickedVariable()
    {
        if (PickedVariable() is not { } definition) return;
        AddVariableEditor(definition.Name, definition.DefaultValue, saved: null);
        _variableSearch = "";
        _variablePicker.SelectedIndex = -1;
        _variablePicker.Text = "";
        _variableView?.Refresh();
        UpdateVariableControls();
        _variableEditors[definition.Name].Value.Focus();
    }

    private void AddVariableEditor(string name, string value, string? saved)
    {
        var content = new StackPanel();
        content.Children.Add(Text(name, 13, mono: true, weight: FontWeights.SemiBold));
        var description = _variableCatalog.FirstOrDefault(option => option.Name == name)?.Description;
        if (!string.IsNullOrWhiteSpace(description)) content.Children.Add(Text(description, 12, LauncherTheme.Muted));
        var controls = new DockPanel { LastChildFill = true, Margin = new Thickness(0, 8, 0, 0) };
        var actions = new StackPanel { Orientation = Orientation.Horizontal };
        DockPanel.SetDock(actions, Dock.Right);
        controls.Children.Add(actions);
        var input = new TextBox { Text = value, FontFamily = LauncherTheme.Mono };
        AutomationProperties.SetName(input, $"{name} value");
        var save = NewButton("Save", "PrimaryButton");
        var remove = NewButton("Remove", "GhostButton");
        var apply = NewButton("Apply live", "GhostButton");
        save.Click += async (_, _) => await EditVariableAsync(name, remove: false);
        remove.Click += async (_, _) => await EditVariableAsync(name, remove: true);
        apply.Click += async (_, _) => await ApplyLiveAsync(name);
        foreach (var button in new[] { save, remove, apply })
        {
            AutomationProperties.SetName(button, $"{button.Content} {name}");
            button.Margin = new Thickness(6, 0, 0, 0);
            actions.Children.Add(button);
        }
        controls.Children.Add(input);
        content.Children.Add(controls);
        var feedback = Text("", 12, LauncherTheme.Muted);
        feedback.Visibility = Visibility.Collapsed;
        AutomationProperties.SetLiveSetting(feedback, AutomationLiveSetting.Polite);
        content.Children.Add(feedback);
        var border = LauncherTheme.Card(content);
        border.Margin = new Thickness(0, 0, 0, 7);
        var row = new VariableEditor(input, save, remove, apply, feedback, border) { Saved = saved };
        _variableEditors.Add(name, row);
        _variableRows.Children.Add(row.View);
        input.TextChanged += (_, _) => UpdateVariableControls();
    }

    private void RefreshVariableRows()
    {
        foreach (var (name, row) in _variableEditors.ToArray())
        {
            if (row.Saved is not null && Variables?[name] is null)
            {
                _variableEditors.Remove(name);
                _variableRows.Children.Remove(row.View);
            }
        }
        if (Variables is { } saved)
        {
            foreach (var entry in saved.OrderBy(row => row.Key, StringComparer.OrdinalIgnoreCase))
            {
                string value = StringValue(entry.Value);
                if (_variableEditors.TryGetValue(entry.Key, out var existing))
                {
                    if (existing.Value.Text == existing.Saved) existing.Value.Text = value;
                    existing.Saved = value;
                }
                else AddVariableEditor(entry.Key, value, value);
            }
        }
        _variableView?.Refresh();
        UpdateVariableControls();
    }

    private void UpdateVariableControls()
    {
        bool idle = !_loadingConfig && _operation is null && !_submittingControl;
        var picked = PickedVariable();
        _variablePicker.IsEnabled = idle && _variableCatalog.Count > 0;
        if (_addVariable is not null) _addVariable.IsEnabled = idle && picked is not null;
        _catalogHint.Text = _variableCatalog.Count == 0 ? "Place variables.txt beside Vicio.exe to add variables."
            : picked?.Description ?? "";
        _catalogHint.Visibility = _catalogHint.Text.Length == 0 ? Visibility.Collapsed : Visibility.Visible;
        _variableSummary.Text = _variableEditors.Count == 0 ? "No variables saved for this profile." : "";
        _variableSummary.Visibility = _variableEditors.Count == 0 ? Visibility.Visible : Visibility.Collapsed;
        foreach (var (name, row) in _variableEditors)
        {
            row.Value.IsEnabled = idle || (_liveVariables.Contains(name) && _ownsLaunch && !_submittingControl);
            row.Save.IsEnabled = idle && row.Value.Text != row.Saved;
            row.Remove.IsEnabled = idle;
            bool live = _liveVariables.Contains(name) && (_operation is null || _ownsLaunch);
            row.Apply.Visibility = live ? Visibility.Visible : Visibility.Collapsed;
            row.Apply.IsEnabled = live && !_submittingControl && _cancelRequest is null;
        }
    }

    private FrameworkElement BuildPatches()
    {
        var page = Page("Patches", "Select patch packages for this profile, then build and apply them.");
        var packages = new StackPanel();
        packages.Children.Add(_patchSummary);
        AutomationProperties.SetName(_patches, "Enabled patch packages");
        _patches.SelectionChanged += (_, _) =>
        {
            if (_patches.SelectedItem is ListBoxItem { Tag: string path })
                _patchPath.Text = path;
        };
        packages.Children.Add(_patches);
        AutomationProperties.SetName(_patchPath, "Patch manifest or package folder");
        var pathRow = new DockPanel { LastChildFill = true };
        var browse = Button("Browse...", BrowsePatch);
        browse.Margin = new Thickness(6, 0, 0, 0);
        DockPanel.SetDock(browse, Dock.Right);
        pathRow.Children.Add(browse);
        pathRow.Children.Add(_patchPath);
        var pathField = Field("Path to manifest.json or package folder", pathRow);
        pathField.Margin = new Thickness(0, 8, 0, 10);
        packages.Children.Add(pathField);
        var selection = new WrapPanel();
        AddButtons(selection,
            CommandButton("_Enable package", () => EditPatchAsync("enable"), "PrimaryButton"),
            CommandButton("Disable package", () => EditPatchAsync("disable")),
            CommandButton("List patches", () => RunProfileAsync("Patch list", new[] { "patch", "list" })));
        packages.Children.Add(selection);
        page.Children.Add(WithGap(LauncherTheme.Card(packages)));

        var install = new StackPanel();
        install.Children.Add(Text("Patch build and application", 18, weight: FontWeights.SemiBold));
        var actions = new WrapPanel { Margin = new Thickness(0, 10, 0, 0) };
        _patchApplyButton = NewButton("Apply patches", "PrimaryButton");
        _patchApplyButton.Click += async (_, _) => await ConfirmPatchAsync("apply");
        _patchRestoreButton = NewButton("Restore previous set", "GhostButton");
        _patchRestoreButton.Click += async (_, _) => await ConfirmPatchAsync("restore");
        AddButtons(actions,
            CommandButton("_Build patches", () => RunProfileAsync("Build patches", new[] { "patch", "build" })),
            _patchApplyButton,
            _patchRestoreButton);
        install.Children.Add(actions);
        _patchResult.Visibility = Visibility.Collapsed;
        _patchResult.Margin = new Thickness(0, 4, 0, 0);
        install.Children.Add(_patchResult);
        page.Children.Add(LauncherTheme.Card(install, emphasized: true));
        return page;
    }

    private bool StorageIdle => _operation is null && !_loadingConfig && !_submittingControl &&
        _sessionOverview is { Running: false, Busy: false };

    private FrameworkElement BuildCacheControls()
    {
        var card = new StackPanel();
        card.Children.Add(Text("Cache files", 17, weight: FontWeights.SemiBold));
        _cacheLocation.Margin = new Thickness(0, 5, 0, 8);
        card.Children.Add(_cacheLocation);
        _clearCache = CommandButton("Clear cache...", ClearCacheAsync);
        _clearCache.HorizontalAlignment = HorizontalAlignment.Left;
        card.Children.Add(_clearCache);
        card.Children.Add(_cacheFeedback);
        return LauncherTheme.Card(card);
    }

    private FrameworkElement BuildPlugins()
    {
        var page = Page("Plugins", "Manage plugin files from the launcher and game folders.");
        var header = new StackPanel();
        var refresh = Button("Refresh", () => _ = RefreshPluginsAsync());
        refresh.HorizontalAlignment = HorizontalAlignment.Left;
        header.Children.Add(refresh);
        _pluginFeedback.Margin = new Thickness(0, 8, 0, 0);
        header.Children.Add(_pluginFeedback);
        page.Children.Add(LauncherTheme.Card(header));
        _pluginRows.Margin = new Thickness(0, 12, 0, 0);
        page.Children.Add(_pluginRows);
        return page;
    }

    private async Task RefreshPluginsAsync()
    {
        if (_readingPlugins || _closed) return;
        _readingPlugins = true;
        try
        {
            var plugins = await Task.Run(() => _commands.ReadPlugins());
            if (_closed) return;
            _pluginRows.Children.Clear();
            _pluginToggles.Clear();
            foreach (var plugin in plugins)
            {
                var content = new StackPanel();
                content.Children.Add(Text(plugin.Name, 16, weight: FontWeights.SemiBold));
                content.Children.Add(Text($"{plugin.Location}  {plugin.Path}", 12, LauncherTheme.Muted, mono: true));
                var receipt = Text(plugin.Status, 13, plugin.Loaded == true ? LauncherTheme.Success : LauncherTheme.Muted);
                receipt.Margin = new Thickness(0, 5, 0, 6);
                content.Children.Add(receipt);
                var toggle = new CheckBox
                {
                    IsChecked = plugin.Enabled, Content = "Enabled for next launch",
                    Foreground = Brushes.White
                };
                AutomationProperties.SetName(toggle, $"Enable {plugin.Name} for next launch");
                toggle.Click += async (_, _) => await TogglePluginAsync(plugin, toggle);
                content.Children.Add(toggle);
                _pluginToggles.Add(toggle);
                var card = LauncherTheme.Card(content);
                card.Margin = new Thickness(0, 0, 0, 8);
                _pluginRows.Children.Add(card);
            }
            _pluginFeedback.Text = plugins.Count == 0
                ? "No plugins found in the launcher or game plugins folders."
                : "Changes apply to the next launch.";
            _pluginFeedback.Foreground = LauncherTheme.Muted;
        }
        catch (Exception error)
        {
            if (!_closed)
            {
                _pluginFeedback.Text = "Could not read plugins: " + error.Message;
                _pluginFeedback.Foreground = LauncherTheme.Warning;
            }
        }
        finally
        {
            _readingPlugins = false;
            SetStorageControls();
        }
    }

    private async Task TogglePluginAsync(PluginInfo plugin, CheckBox toggle)
    {
        if (_changingPlugin || (_operation is not null && !_ownsLaunch))
        {
            toggle.IsChecked = plugin.Enabled;
            return;
        }
        bool enabled = toggle.IsChecked == true;
        _changingPlugin = true;
        SetStorageControls();
        string message;
        Brush state;
        try
        {
            await Task.Run(() => _commands.SetPluginEnabledAsync(plugin.Path, enabled, CancellationToken.None));
            message = plugin.Name + (enabled ? " enabled for next launch." : " disabled for next launch.");
            state = LauncherTheme.Success;
            await RefreshPluginsAsync();
        }
        catch (Exception error)
        {
            toggle.IsChecked = plugin.Enabled;
            message = $"Could not change {plugin.Name}: {error.Message}";
            state = LauncherTheme.Danger;
        }
        finally
        {
            _changingPlugin = false;
            SetStorageControls();
        }
        if (_closed) return;
        _pluginFeedback.Text = message;
        _pluginFeedback.Foreground = state;
    }

    private FrameworkElement BuildSaves()
    {
        var page = Page("Saves", "Browse, import, export or delete saves from the configured game home.");
        var card = new StackPanel();
        _saveLocation.Margin = new Thickness(0, 0, 0, 8);
        card.Children.Add(_saveLocation);
        var actions = new WrapPanel();
        _browseSaves = Button("Browse folder", () =>
        {
            if (_storageLocations is { SavesDirectory.Length: > 0 } locations) OpenPath(locations.SavesDirectory);
        });
        _importSaveFile = Button("Import save zip...", () => _ = ImportSaveAsync());
        _exportSave = Button("Export zip...", () => _ = ExportSaveAsync());
        _deleteSave = Button("Delete...", () => _ = DeleteSaveAsync());
        AddButtons(actions, _browseSaves, _importSaveFile, _exportSave, _deleteSave,
            Button("Refresh", () => _ = RefreshSavesAsync()));
        card.Children.Add(actions);
        AutomationProperties.SetName(_saveList, "Saved games");
        _saveList.SelectionChanged += (_, _) => SetStorageControls();
        card.Children.Add(_saveList);
        card.Children.Add(_saveFeedback);
        page.Children.Add(LauncherTheme.Card(card));
        return page;
    }

    private SaveItem? SelectedSave() => (_saveList.SelectedItem as ListBoxItem)?.Tag as SaveItem;

    private void SetStorageControls()
    {
        bool savesAvailable = _storageLocations is { SavesDirectory.Length: > 0 };
        bool cacheAvailable = _storageLocations is { CacheDirectory.Length: > 0 };
        bool saveSelected = SelectedSave() is not null;
        if (_clearCache is not null) _clearCache.IsEnabled = StorageIdle && cacheAvailable;
        if (_browseSaves is not null) _browseSaves.IsEnabled = savesAvailable;
        if (_importSaveFile is not null) _importSaveFile.IsEnabled = StorageIdle && savesAvailable;
        if (_deleteSave is not null) _deleteSave.IsEnabled = StorageIdle && saveSelected;
        if (_exportSave is not null) _exportSave.IsEnabled = StorageIdle && saveSelected;
        if (_exportRunButton is not null) _exportRunButton.IsEnabled = _operation is null && SelectedRun() is not null;
        foreach (var toggle in _pluginToggles)
            toggle.IsEnabled = !_changingPlugin && !_loadingConfig && (_operation is null || _ownsLaunch);
    }

    private async Task RefreshStorageLocationsAsync()
    {
        try
        {
            string profile = Profile;
            var locations = await Task.Run(() => _commands.ReadStorageLocations(profile));
            if (_closed || profile != Profile) return;
            _storageLocations = locations;
            _cacheLocation.Text = _storageLocations.CacheDirectory.Length > 0
                ? _storageLocations.CacheDirectory : "No cache directory resolved.";
            _saveLocation.Text = _storageLocations.SavesDirectory.Length > 0
                ? _storageLocations.SavesDirectory : "No saves directory resolved.";
        }
        catch (Exception error)
        {
            _storageLocations = null;
            _cacheLocation.Text = $"Cache path unavailable: {error.Message}";
            _saveLocation.Text = $"Save path unavailable: {error.Message}";
        }
        SetStorageControls();
    }

    private async Task RefreshSavesAsync()
    {
        if (_readingSaves || _closed) return;
        _readingSaves = true;
        try
        {
            string? selected = SelectedSave()?.Path;
            await RefreshStorageLocationsAsync();
            string profile = Profile;
            var saves = await Task.Run(() => _commands.ReadSaveGames(profile));
            if (_closed || profile != Profile) return;
            _saveList.Items.Clear();
            foreach (var save in saves)
            {
                var label = Text($"{save.Name}   {save.LastWriteUtc.ToLocalTime():g}   {save.Bytes:N0} bytes", 13, mono: true);
                var item = new ListBoxItem { Content = label, Tag = save, ToolTip = save.Path };
                _saveList.Items.Add(item);
                if (save.Path == selected) _saveList.SelectedItem = item;
            }
            if (_saveList.SelectedItem is null && _saveList.Items.Count > 0) _saveList.SelectedIndex = 0;
            _saveFeedback.Text = saves.Count == 0 ? "No saved games found." : "";
        }
        catch (Exception error)
        {
            if (!_closed) _saveFeedback.Text = "Could not load saves: " + error.Message;
        }
        finally
        {
            _readingSaves = false;
            SetStorageControls();
        }
    }

    private async Task ClearCacheAsync()
    {
        if (!StorageIdle) return;
        await RefreshStorageLocationsAsync();
        if (!StorageIdle || _storageLocations is not { CacheDirectory.Length: > 0 } locations) return;
        string path = locations.CacheDirectory;
        string profile = Profile;
        if (!ConfirmStorage("Clear cache files", $"Permanently remove generated cache contents from this directory?\n\n{path}")) return;
        await RunStorageActionAsync("Clear cache", _cacheFeedback, async token =>
        {
            await _commands.ClearCacheAsync(token, path, profile);
            return "Cleared cache files from " + path;
        });
    }

    private async Task ImportSaveAsync()
    {
        if (!StorageIdle || _storageLocations is not { SavesDirectory.Length: > 0 } locations) return;
        var picker = new OpenFileDialog
        {
            Title = "Choose an exported Victory save archive",
            Filter = "Victory save zip (*.zip)|*.zip",
            CheckFileExists = true
        };
        if (picker.ShowDialog(this) != true) return;
        string source = picker.FileName;
        string profile = Profile;
        if (!ConfirmStorage("Import save", $"Import this Victory save archive?\n\n{source}\n\nInto:\n{locations.SavesDirectory}")) return;
        await RunStorageActionAsync("Import save", _saveFeedback, async token =>
        {
            await _commands.ImportSaveAsync(source, token, profile);
            return $"Imported {Path.GetFileName(source)}.";
        }, RefreshSavesAsync);
    }

    private async Task DeleteSaveAsync()
    {
        if (!StorageIdle || SelectedSave() is not { } save) return;
        string profile = Profile;
        if (!ConfirmStorage("Delete save", $"Move this save to the Recycle Bin?\n\n{save.Path}")) return;
        await RunStorageActionAsync("Delete save", _saveFeedback, async token =>
        {
            await _commands.DeleteSaveAsync(save.Path, token, profile);
            return $"Moved {save.Name} to the Recycle Bin.";
        }, RefreshSavesAsync);
    }

    private async Task ExportSaveAsync()
    {
        if (!StorageIdle || SelectedSave() is not { } save) return;
        var picker = new SaveFileDialog { Title = "Export saved game", Filter = "Zip archive (*.zip)|*.zip", FileName = save.Name + ".zip" };
        if (picker.ShowDialog(this) != true) return;
        string profile = Profile;
        await RunStorageActionAsync("Export save", _saveFeedback, async token =>
            "Exported " + await _commands.ExportSaveAsync(save.Path, picker.FileName, token, profile));
    }

    private bool ConfirmStorage(string caption, string message) => MessageBox.Show(this, message, caption,
        MessageBoxButton.OKCancel, MessageBoxImage.Warning, MessageBoxResult.Cancel) == MessageBoxResult.OK;

    private async Task RunStorageActionAsync(string name, TextBlock feedback, Func<CancellationToken, Task<string>> action,
        Func<Task>? refresh = null)
    {
        if (_operation is not null || _loadingConfig) return;
        using var operation = new CancellationTokenSource();
        _operation = operation;
        SetControls();
        SetLiveText(feedback, $"{name} in progress.");
        feedback.Foreground = LauncherTheme.Muted;
        try
        {
            string result = await Task.Run(() => action(operation.Token), operation.Token);
            if (refresh is not null) await refresh();
            SetLiveText(feedback, result);
            feedback.Foreground = LauncherTheme.Success;
        }
        catch (OperationCanceledException) when (operation.IsCancellationRequested)
        {
            SetLiveText(feedback, $"{name} canceled.");
            feedback.Foreground = LauncherTheme.Warning;
        }
        catch (Exception error)
        {
            SetLiveText(feedback, $"{name} failed: {error.Message}");
            feedback.Foreground = LauncherTheme.Danger;
            AppendActivity($"{name}: {error.Message}{Environment.NewLine}", LauncherTheme.Danger);
        }
        finally
        {
            if (_cancelRequest is { } cancellation)
            {
                try { await cancellation; }
                catch (Exception error) { AppendActivity($"Cancellation: {error.Message}{Environment.NewLine}", LauncherTheme.Warning); }
            }
            _cancelRequest = null;
            _operation = null;
            SetControls();
            if (_closeAfterOperation) Close();
            else _ = RefreshSessionStatusAsync();
        }
    }

    private FrameworkElement BuildRuns()
    {
        var page = Page("Runs", "Review startup, warnings, performance captures and the files saved for each run.");
        var history = new StackPanel();
        var actions = new WrapPanel { Margin = new Thickness(0, 0, 0, 8) };
        _openRunFolderButton = Button("Browse folder", () =>
        {
            if (SelectedRun() is { } run) OpenPath(run.Directory);
        });
        _exportRunButton = Button("Export zip", ExportSelectedRun);
        _openRunFolderButton.IsEnabled = _exportRunButton.IsEnabled = false;
        AddButtons(actions, Button("Refresh", () => _ = RefreshRunsAsync()), _openRunFolderButton, _exportRunButton);
        history.Children.Add(actions);
        AutomationProperties.SetName(_runList, "Run history");
        _runList.SelectionChanged += async (_, _) => await ShowSelectedRunAsync();
        history.Children.Add(_runList);
        history.Children.Add(_runFeedback);
        _runFeedback.Text = "No run evidence loaded.";
        page.Children.Add(LauncherTheme.Card(history));
        page.Children.Add(_runReport);
        return page;
    }

    private RunSummary? SelectedRun() => (_runList.SelectedItem as ListBoxItem)?.Tag as RunSummary;

    private async Task RefreshRunsAsync()
    {
        if (_readingRuns || _closed) return;
        _readingRuns = true;
        try
        {
            string? selected = SelectedRun()?.Directory;
            var runs = await Task.Run(_commands.ReadRunHistory);
            if (_closed) return;
            _runList.Items.Clear();
            foreach (var run in runs)
                AddListRow(_runList, run, $"{RunLabel(run)}   {run.StartedUtc.ToLocalTime():g}   {RunOutcome(run)}");
            _runList.SelectedItem = _runList.Items.OfType<ListBoxItem>().FirstOrDefault(item =>
                item.Tag is RunSummary run && run.Directory == selected) ?? _runList.Items.OfType<ListBoxItem>().FirstOrDefault();
            _runFeedback.Text = runs.Count == 0 ? "No runs recorded for the configured home." : "";
        }
        catch (Exception error)
        {
            if (!_closed) _runFeedback.Text = "Could not load run history: " + error.Message;
        }
        finally { _readingRuns = false; }
    }

    private async Task ShowSelectedRunAsync()
    {
        _reportRead?.Cancel();
        _runReport.Children.Clear();
        var run = SelectedRun();
        if (_openRunFolderButton is not null) _openRunFolderButton.IsEnabled = run is not null;
        if (_exportRunButton is not null) _exportRunButton.IsEnabled = run is not null;
        if (run is null) return;

        using var request = new CancellationTokenSource();
        _reportRead = request;
        try
        {
            var report = await _commands.ReadRunReportAsync(run.Directory, request.Token);
            var previews = await Task.Run(() => report.Screenshots.Take(6)
                .ToDictionary(path => path, ReadScreenshot, StringComparer.OrdinalIgnoreCase), request.Token);
            if (!request.IsCancellationRequested && !_closed) ShowRunReport(report, previews);
        }
        catch (OperationCanceledException) when (request.IsCancellationRequested) { }
        catch (Exception error)
        {
            if (!request.IsCancellationRequested && !_closed) _runFeedback.Text = "Could not read run: " + error.Message;
        }
        finally
        {
            if (ReferenceEquals(_reportRead, request)) _reportRead = null;
        }
    }

    private void ShowRunReport(RunReport report, IReadOnlyDictionary<string, BitmapSource?> previews)
    {
        var run = report.Summary;
        var summary = new StackPanel();
        summary.Children.Add(Text(RunLabel(run), 19, weight: FontWeights.SemiBold));
        var outcome = run.ExitCode is null ? LauncherTheme.Muted :
            run.ExitCode == 0 ? LauncherTheme.Success : LauncherTheme.Danger;
        summary.Children.Add(Text(RunOutcome(run), 14, outcome));
        summary.Children.Add(Text($"Started {run.StartedUtc.ToLocalTime():g}", 13, LauncherTheme.Muted));
        if (run.FinishedUtc is { } end)
            summary.Children.Add(Text($"Finished {end.ToLocalTime():g}", 13, LauncherTheme.Muted));
        if (run.RuntimeSha256.Length > 0)
            summary.Children.Add(Text("Runtime SHA-256: " + run.RuntimeSha256, 12, LauncherTheme.Muted, mono: true));
        if (!string.IsNullOrEmpty(run.Error)) summary.Children.Add(Text(run.Error, 13, LauncherTheme.Danger));
        if (!string.IsNullOrWhiteSpace(report.Coverage)) summary.Children.Add(Text(report.Coverage, 13, LauncherTheme.Muted));
        _runReport.Children.Add(WithGap(LauncherTheme.Card(summary, emphasized: true), top: true));

        if (report.Events.Count > 0)
        {
            var events = new StackPanel();
            events.Children.Add(Text("Run messages", 17, weight: FontWeights.SemiBold));
            var ordered = report.Events.OrderBy(entry => EventRank(entry.Severity)).ToArray();
            foreach (var entry in ordered.Take(36))
            {
                var color = EventRank(entry.Severity) switch
                {
                    0 => LauncherTheme.Danger, 1 => LauncherTheme.Warning, _ => LauncherTheme.Muted
                };
                string time = entry.Timestamp is { } at ? $"{at.ToLocalTime():T} " : "";
                var text = Text($"{time}{entry.Severity}: {entry.Message}", 13, color);
                text.ToolTip = entry.Source;
                text.Margin = new Thickness(0, 4, 0, 0);
                events.Children.Add(text);
            }
            if (ordered.Length > 36) events.Children.Add(Text("More messages are available in the saved logs.", 12, LauncherTheme.Muted));
            _runReport.Children.Add(WithGap(LauncherTheme.Card(events), top: true));
        }

        if (report.Metrics.Count > 0 || report.HitchCount > 0)
        {
            var metrics = new StackPanel();
            metrics.Children.Add(Text("Performance", 17, weight: FontWeights.SemiBold));
            foreach (var metric in report.Metrics)
            {
                metrics.Children.Add(Text($"{metric.Name}: avg {metric.Average:N2}, min {metric.Minimum:N2}, max {metric.Maximum:N2} {metric.Unit} ({metric.Samples:N0} samples)", 13));
            }
            metrics.Children.Add(Text($"{report.HitchCount:N0} recorded hitches", 13,
                report.HitchCount > 0 ? LauncherTheme.Warning : LauncherTheme.Muted));
            _runReport.Children.Add(WithGap(LauncherTheme.Card(metrics), top: true));
        }

        if (report.Screenshots.Count > 0)
        {
            var screenshots = new StackPanel();
            screenshots.Children.Add(Text("Screenshots", 17, weight: FontWeights.SemiBold));
            var thumbnails = new WrapPanel();
            foreach (string path in report.Screenshots)
            {
                var button = Button(Path.GetFileName(path), () => OpenPath(path));
                if (previews.TryGetValue(path, out var image) && image is not null)
                {
                    button.Content = new Image { Source = image, Width = 192, Height = 112, Stretch = Stretch.Uniform };
                    AutomationProperties.SetName(button, $"Open {Path.GetFileName(path)}");
                    button.ToolTip = Path.GetFileName(path);
                }
                AddButtons(thumbnails, button);
            }
            screenshots.Children.Add(thumbnails);
            _runReport.Children.Add(WithGap(LauncherTheme.Card(screenshots), top: true));
        }

        if (report.Artifacts.Count > 0)
        {
            var artifacts = new StackPanel();
            artifacts.Children.Add(Text("Artifacts", 17, weight: FontWeights.SemiBold));
            var links = new WrapPanel();
            foreach (var artifact in report.Artifacts)
                AddButtons(links, Button(artifact.Name, () => OpenPath(artifact.Path)));
            artifacts.Children.Add(links);
            _runReport.Children.Add(WithGap(LauncherTheme.Card(artifacts), top: true));
        }
    }

    private static int EventRank(string severity) => severity.ToLowerInvariant() switch
    {
        "error" or "fatal" => 0,
        "warn" or "warning" => 1,
        _ => 2
    };

    private static string RunLabel(RunSummary run) => run.Kind.StartsWith("precache", StringComparison.OrdinalIgnoreCase)
        ? "Precache" : run.Kind == "play" ? "Play session" : run.Kind;

    private static string RunOutcome(RunSummary run) => run.ExitCode switch
    {
        0 => "Completed", 130 => "Canceled", int code => $"Exit {code}", _ => "Exit unconfirmed"
    };

    private static BitmapSource? ReadScreenshot(string path)
    {
        try
        {
            var image = new BitmapImage();
            image.BeginInit();
            image.CacheOption = BitmapCacheOption.OnLoad;
            image.DecodePixelWidth = 420;
            image.UriSource = new Uri(path, UriKind.Absolute);
            image.EndInit();
            image.Freeze();
            return image;
        }
        catch (Exception error) when (error is IOException or NotSupportedException or ArgumentException or System.Runtime.InteropServices.COMException)
        {
            return null;
        }
    }

    private async void ExportSelectedRun()
    {
        if (SelectedRun() is not { } run) return;
        var picker = new SaveFileDialog { Title = "Export run evidence", Filter = "Zip archive (*.zip)|*.zip", FileName = run.Id + ".zip" };
        if (picker.ShowDialog(this) != true) return;
        await RunStorageActionAsync("Export run", _runFeedback, async token =>
        {
            string archive = await _commands.ExportRunAsync(run.Directory, picker.FileName, token);
            return "Exported " + archive;
        });
    }

    private Task EditVariableAsync(string name, bool remove)
    {
        if (!_variableEditors.TryGetValue(name, out var row)) return Task.CompletedTask;
        if (remove && row.Saved is null)
        {
            _variableEditors.Remove(name);
            _variableRows.Children.Remove(row.View);
            _variableView?.Refresh();
            UpdateVariableControls();
            return Task.CompletedTask;
        }
        return remove
            ? RunProfileAsync("Remove variable", ["settings", "unset", name], refreshConfig: true)
            : RunProfileAsync("Save variable", ["settings", "set", $"{name}={row.Value.Text}"], refreshConfig: true);
    }

    private void BrowsePatch()
    {
        var dialog = new OpenFileDialog
        {
            Title = "Select a patch package manifest",
            Filter = "Patch manifest (manifest.json)|manifest.json|JSON files (*.json)|*.json",
            CheckFileExists = true
        };
        if (dialog.ShowDialog(this) == true)
            _patchPath.Text = dialog.FileName;
    }

    private Task EditPatchAsync(string verb)
    {
        string path = _patchPath.Text.Trim();
        if (string.IsNullOrEmpty(path))
        {
            SetSession("Enter a patch package path", LauncherTheme.Warning);
            _patchPath.Focus();
            return Task.CompletedTask;
        }
        string name = verb == "enable" ? "Enable patch" : "Disable patch";
        return RunProfileAsync(name, new[] { "patch", verb, path }, refreshConfig: true);
    }

    private async Task ConfirmPatchAsync(string verb)
    {
        string name = verb == "apply" ? "Apply patches" : "Restore previous set";
        string[] args = verb == "apply" ? new[] { "patch", verb, "--profile", Profile } : new[] { "patch", verb };
        _patchResult.Visibility = Visibility.Visible;
        await SubmitControlAsync(name, args, _patchResult);
    }

    private async Task ManageProfilesAsync()
    {
        var source = Profile;
        var dialog = new Window
        {
            Owner = this,
            WindowStartupLocation = WindowStartupLocation.CenterOwner,
            Title = "Manage profiles",
            Width = 448,
            SizeToContent = SizeToContent.Height,
            ResizeMode = ResizeMode.NoResize,
            Background = LauncherTheme.ColorBrush("#FF1C1C1E"),
            Foreground = Brushes.White,
            FontFamily = LauncherTheme.Sans,
            FontSize = 14,
            ShowInTaskbar = false
        };
        dialog.Resources.MergedDictionaries.Add(Resources.MergedDictionaries[0]);
        var contents = new StackPanel { Margin = new Thickness(18) };
        var caption = Text($"Copy settings and patches from \"{source}\".", 14);
        caption.Margin = new Thickness(0, 0, 0, 10);
        contents.Children.Add(caption);
        var name = new TextBox();
        AutomationProperties.SetName(name, "New profile name");
        contents.Children.Add(Field("New profile name", name));
        var actions = new WrapPanel { Margin = new Thickness(0, 10, 0, 0) };
        string verb = "save";
        var copy = Button("Copy profile", () => dialog.DialogResult = true, "PrimaryButton");
        copy.IsDefault = true;
        copy.IsEnabled = false;
        name.TextChanged += (_, _) => copy.IsEnabled = name.Text.Trim().Length > 0;
        var remove = Button("Delete selected", () =>
        {
            if (MessageBox.Show(dialog, $"Delete profile \"{source}\"?", "Delete profile",
                MessageBoxButton.OKCancel, MessageBoxImage.Warning, MessageBoxResult.Cancel) != MessageBoxResult.OK)
                return;
            verb = "delete";
            dialog.DialogResult = true;
        });
        var makeDefault = Button("Set as default", () =>
        {
            verb = "default";
            dialog.DialogResult = true;
        });
        bool isDefault = string.Equals(source, StringValue(_config["defaultProfile"]), StringComparison.OrdinalIgnoreCase);
        remove.IsEnabled = !isDefault;
        makeDefault.IsEnabled = !isDefault;
        var close = Button("Close", dialog.Close);
        close.IsCancel = true;
        AddButtons(actions, copy, makeDefault, remove, close);
        contents.Children.Add(actions);
        dialog.Content = contents;
        dialog.Loaded += (_, _) => name.Focus();
        if (dialog.ShowDialog() != true)
            return;

        if (verb == "default")
        {
            await RunAsync("Set default profile", new[] { "profile", "default", source }, refreshConfig: true);
        }
        else if (verb == "delete")
        {
            await RunAsync("Delete profile", new[] { "profile", "delete", source }, refreshConfig: true);
        }
        else
        {
            string target = name.Text.Trim();
            await RunProfileAsync("Copy profile", new[] { "profile", "save", target },
                refreshConfig: true, selectProfile: target);
        }
    }

    private async void OnLoaded(object sender, RoutedEventArgs args)
    {
        Loaded -= OnLoaded;
        await ReloadConfigAsync();
        if (_closed) return;
        _statusTimer.Start();
        if (_readiness == Readiness.NotFound) _ = FindGameAsync();
        await RefreshSessionStatusAsync();
    }

    private async Task ReloadConfigAsync()
    {
        _loadingConfig = true;
        SetControls();
        if (await RefreshConfigAsync())
            await UpdateReadinessAsync();
        else
        {
            _readiness = Readiness.Error;
            SetSession("Configuration unavailable", LauncherTheme.Danger);
        }
        await RefreshVariableCatalogAsync();
        await RefreshStorageLocationsAsync();
        _loadingConfig = false;
        SetControls();
    }

    /// <summary>Green when the runtime and game are present, orange when the game is missing, red when the runtime is.</summary>
    private async Task UpdateReadinessAsync(bool announce = true)
    {

        string directory = Path.GetDirectoryName(_commands.ConfigPath)!;
        string runtime = Path.GetFullPath(_runtime.Text, directory), game = Path.GetFullPath(_game.Text, directory);
        string profile = Profile;
        var (hasRuntime, hasGame, precached) = await Task.Run(() =>
        {
            bool complete;
            try { complete = PrecacheState.IsComplete(_commands.ReadStorageLocations(profile).CacheDirectory, runtime); }
            catch (Exception error) when (error is IOException or InvalidDataException or UnauthorizedAccessException) { complete = false; }
            return (File.Exists(runtime), File.Exists(game), complete);
        });
        _precached = precached;
        _readiness = !hasRuntime ? Readiness.Error : !hasGame ? Readiness.NotFound : Readiness.Ready;
        if (announce)
        {
            if (_readiness == Readiness.Error)
                SetSession("Runtime not found. Choose it in Settings.", LauncherTheme.Danger);
            else if (_readiness == Readiness.NotFound)
                SetSession(_findingGame ? "Looking for the game..." : "Game not found. Choose it in Settings.", LauncherTheme.Warning);
            else
                SetSession("Ready", LauncherTheme.Success);
        }
        SetControls();
    }

    /// <summary>Searches for the game in the background; saves what it finds, or asks for it when nothing is found.</summary>
    private async Task FindGameAsync()
    {

        if (_findingGame) return;
        _findingGame = true;
        SetSession("Looking for the game...", LauncherTheme.Warning);
        string? found = null;
        try { found = await Task.Run(() => GameLocator.Find(GameLocator.Default(), CancellationToken.None)); }
        catch (Exception error) { AppendActivity($"Game search: {error.Message}{Environment.NewLine}"); }
        _findingGame = false;
        if (_closed) return;

        if (found is not null)
        {
            var (code, output) = await ReadControlAsync(["config", "set", "game", found]);
            AppendActivity($"Found the game: {found}{Environment.NewLine}");
            if (code != 0) AppendActivity(output, LauncherTheme.Danger);
            if (await RefreshConfigAsync()) await UpdateReadinessAsync();
            return;
        }
        await UpdateReadinessAsync();
        if (_readiness == Readiness.NotFound && _operation is null)
            await ChooseExecutableAsync("game");
    }

    /// <summary>The play page's precache: every recorded shader and pipeline, with the progress window.</summary>
    private async Task PrecacheAllAsync()
    {

        await RunProfileAsync("Precache", ["precache", "--complete"]);
        if (!_closed) await UpdateReadinessAsync(announce: false);
    }

    private async Task<bool> RefreshConfigAsync(string? selected = null)
    {
        try
        {
            var config = await Task.Run(() => (_commands.ReadConfig(), File.Exists(_commands.ConfigPath)));
            _config = config.Item1;
            _configExists = config.Item2;
        }
        catch (Exception ex)
        {
            AppendActivity($"Configuration: {ex.Message}{Environment.NewLine}");
            return false;
        }

        var names = ((_config["profiles"] as JsonObject)?.Select(row => row.Key) ?? new[] { "Default" })
            .OrderBy(name => name, StringComparer.OrdinalIgnoreCase).ToArray();
        var preferred = selected ?? _profiles.SelectedItem as string ?? StringValue(_config["defaultProfile"], "Default");
        _changingProfiles = true;
        _profiles.ItemsSource = names;
        _profiles.SelectedItem = names.FirstOrDefault(name => string.Equals(name, preferred, StringComparison.OrdinalIgnoreCase))
            ?? names.FirstOrDefault(name => string.Equals(name, StringValue(_config["defaultProfile"]), StringComparison.OrdinalIgnoreCase))
            ?? names.FirstOrDefault();
        _changingProfiles = false;
        UpdateProfileDetails();
        return true;
    }

    private void UpdateProfileDetails()
    {
        bool profileChanged = !string.Equals(_displayedProfile, Profile, StringComparison.OrdinalIgnoreCase);
        if (profileChanged)
        {
            _displayedProfile = Profile;
            _variableEditors.Clear();
            _variableRows.Children.Clear();
            _patchPath.Clear();
        }
        _game.Text = StringValue(_config["game"], "game_scarlett_master.exe");
        _runtime.Text = StringValue(_config["runtime"], "victory.exe");
        UpdatePrecachePreference();
        UpdateGameCommandLine(profileChanged);
        int variableCount = Variables?.Count ?? 0;
        int patchCount = Patches?.Count ?? 0;
        _overrides.Text = $"{variableCount} variables, {patchCount} patches";
        _patchSummary.Text = patchCount == 0 ? "No patch packages enabled for this profile." : "Select a package to use its path below.";

        RefreshVariableRows();
        _patches.Items.Clear();
        if (Patches is { } patches)
        {
            string directory = Path.GetDirectoryName(_commands.ConfigPath)!;
            foreach (var patch in patches)
            {
                string path = StringValue(patch);
                if (path.Length > 0)
                    AddListRow(_patches, Path.GetFullPath(path, directory), path);
            }
        }
    }

    private async Task RefreshSessionStatusAsync()
    {
        if (_checkingStatus || _closed) return;
        _checkingStatus = true;
        try
        {
            var status = await Task.Run(_commands.ReadSessionStatus);
            if (_closed) return;
            bool wasRunning = _sessionOverview?.Running == true;
            bool wasBusy = _sessionOverview?.Busy == true;
            _sessionOverview = status;
            _liveSummary.ToolTip = null;
            if (wasRunning != status.Running && ReferenceEquals(_pageHost.Content, _pages["Plugins"]))
                _ = RefreshPluginsAsync();
            _liveVariables.Clear();
            _liveVariables.UnionWith(status.LiveVariables);
            _liveSummary.Text = _liveVariables.Count > 0 ? "Apply live is available on supported rows."
                : status.Running ? "No live settings advertised by this session."
                : "Start a game session to apply live variables.";
            if (status.Running && !wasRunning && (_operation is null || _ownsLaunch))
                SetSession(status.Description, LauncherTheme.Success);
            else if (!status.Running && (wasRunning || wasBusy != status.Busy) && _operation is null &&
                !ReferenceEquals(_session.Foreground, LauncherTheme.Danger))
                SetSession(status.Description, status.Busy ? LauncherTheme.Warning : LauncherTheme.Muted);
        }
        catch (Exception error)
        {
            _liveVariables.Clear();
            _sessionOverview = null;
            _liveSummary.Text = "Live settings unavailable.";
            _liveSummary.ToolTip = error.Message;
        }
        finally
        {
            _checkingStatus = false;
            if (!_closed) SetControls();
        }
    }

    private Task ApplyLiveAsync(string name)
    {
        if (_submittingControl || !_liveVariables.Contains(name) || !_variableEditors.TryGetValue(name, out var row))
            return Task.CompletedTask;
        row.Feedback.Visibility = Visibility.Visible;
        return SubmitControlAsync("Apply live value", ["settings", "apply", "--set", $"{name}={row.Value.Text}"], row.Feedback);
    }

    private async Task<int> SubmitControlAsync(string name, string[] args, TextBlock feedback)
    {
        if (_submittingControl) return 1;
        _submittingControl = true;
        SetControls();
        feedback.Foreground = LauncherTheme.Primary;
        SetLiveText(feedback, "Waiting for the runtime receipt.");
        try
        {
            var (code, output) = await ReadControlAsync(args);
            feedback.Foreground = code == 0 ? LauncherTheme.Success : code == 3 ? LauncherTheme.Warning : LauncherTheme.Danger;
            string message = code switch
            {
                0 => "The runtime acknowledged the change.",
                3 => "Request pending. The runtime may apply it on a later frame. See Runs for the receipt.",
                _ => DescribeControlError(output)
            };
            if (code != 0) AppendActivity($"{name}: {message}{Environment.NewLine}", feedback.Foreground);
            SetLiveText(feedback, message);
            return code;
        }
        catch (Exception error)
        {
            feedback.Foreground = LauncherTheme.Danger;
            SetLiveText(feedback, "The runtime did not confirm the change. See the console.");
            AppendActivity($"{name}: {error.Message}{Environment.NewLine}", LauncherTheme.Danger);
            return 1;
        }
        finally
        {
            _submittingControl = false;
            SetControls();
        }
    }

    private static string DescribeControlError(string output)
    {
        const string rejected = "Error: Runtime rejected request: ";
        const string generic = "The runtime did not confirm the change. See run evidence.";
        string detail = output.Trim();
        if (detail.StartsWith(rejected, StringComparison.Ordinal))
        {
            try
            {
                if (JsonNode.Parse(detail[rejected.Length..]) is JsonObject receipt &&
                    receipt["error"] is JsonArray errors && errors.Count > 0 &&
                    StringValue(errors[0]) is { Length: > 0 } reason)
                    return "The runtime rejected the change: " + reason;
            }
            catch (System.Text.Json.JsonException) { }
            return "The runtime rejected the change. See Runs for the receipt.";
        }
        return detail.StartsWith("Error: ", StringComparison.Ordinal)
            ? detail.Split('\n', 2)[0].TrimEnd('\r')
            : generic;
    }

    private Task<(int Code, string Output)> ReadControlAsync(string[] args) => Task.Run(async () =>
    {
        var result = new StringBuilder();
        int code = await _commands.ExecuteAsync(args, line =>
        {
            lock (result)
                result.AppendLine(line);
        }, CancellationToken.None);
        return (code, result.ToString());
    });

    private Task RunProfileAsync(string name, string[] args, bool refreshConfig = false, string? selectProfile = null) =>
        RunAsync(name, args.Concat(new[] { "--profile", Profile }).ToArray(), refreshConfig, selectProfile);

    private async Task RunAsync(string name, string[] args, bool refreshConfig = false, string? selectProfile = null)
    {
        if (_operation is not null || _loadingConfig)
            return;

        using var operation = new CancellationTokenSource();
        _operation = operation;
        _ownsLaunch = args[0] == "launch";
        SetControls();
        SetSession($"{name} in progress", LauncherTheme.Primary);
        if (_ownsLaunch)
        {
            FollowConsole();
            _liveVariables.Clear();
            _liveSummary.Text = "Waiting for the runtime to advertise live settings.";
            _patchResult.Visibility = Visibility.Collapsed;
            UpdateVariableControls();
        }
        AppendActivity($"[{DateTime.Now:HH:mm:ss}] {name}{Environment.NewLine}");
        _outputTimer.Start();
        try
        {
            int status = await Task.Run(() => _commands.ExecuteAsync(args, QueueOutput, operation.Token, RequestStartupConsentAsync,
                progress: update => ReportProgress(operation, update)), operation.Token);
            FlushActivity();
            if (operation.IsCancellationRequested || status == 130)
            {
                SetSession($"{name} canceled", LauncherTheme.Warning);
            }
            else if (status != 0)
            {
                SetSession($"{name} failed ({status})", LauncherTheme.Danger);
            }
            else
            {
                bool refreshed = !refreshConfig || await RefreshConfigAsync(selectProfile);
                SetSession(refreshed ? $"{name} completed" : "Configuration reload failed",
                    refreshed ? LauncherTheme.Success : LauncherTheme.Danger);
            }
        }
        catch (OperationCanceledException) when (operation.IsCancellationRequested)
        {
            SetSession($"{name} canceled", LauncherTheme.Warning);
        }
        catch (Exception ex)
        {
            QueueOutput(ex.Message);
            SetSession($"{name} failed", LauncherTheme.Danger);
        }
        finally
        {
            if (_cancelRequest is { } cancellation)
            {
                try
                {
                    await cancellation;
                }
                catch (Exception ex)
                {
                    QueueOutput($"Cancellation: {ex.Message}");
                }
            }
            _cancelRequest = null;
            _outputTimer.Stop();
            FlushActivity();
            AppendActivity($"{_session.Text}{Environment.NewLine}{Environment.NewLine}", _session.Foreground);
            _operation = null;
            FinishProgress();
            if (_ownsLaunch)
            {
                _ownsLaunch = false;
                _liveVariables.Clear();
                if (!_submittingControl)
                    _liveSummary.Text = "Start a game session to apply live variables.";
            }
            SetControls();
            if (_closeAfterOperation) Close();
            else
            {
                _ = RefreshSessionStatusAsync();
                if (ReferenceEquals(_pageHost.Content, _pages["Runs"])) _ = RefreshRunsAsync();
                if (_playAfterCancel)
                {
                    _playAfterCancel = false;
                    _ = RunProfileAsync("Launch", ["launch", "--wait", "--no-precache"]);
                }
            }
        }
    }

    /// <summary>Stops the precache (what it finished is kept for the next one) and starts the game without it.</summary>
    private void PlayAnyway()
    {

        if (_operation is null || _cancelRequest is not null) return;
        _playAfterCancel = true;
        AppendActivity($"Play anyway: stopping precache workers before launch. Published cache work is kept; unfinished work may repeat.{Environment.NewLine}");
        RequestCancellation();
    }

    private Task<StartupPromptChoice> RequestStartupConsentAsync(StartupPrompt prompt, CancellationToken token) =>
        Dispatcher.InvokeAsync(() =>
        {
            token.ThrowIfCancellationRequested();
            FlushActivity();
            SetSession("Download decision needed", LauncherTheme.Warning);
            var dialog = new StartupConsentDialog(this, prompt)
            {
                Owner = _progressDialog is { IsVisible: true } progress ? progress : this
            };
            using var closeWhenCanceled = token.Register(() => Dispatcher.BeginInvoke(new Action(() =>
            {
                if (dialog.IsVisible) dialog.Close();
            })));
            token.ThrowIfCancellationRequested();
            dialog.ShowDialog();
            token.ThrowIfCancellationRequested();
            SetSession("Waiting for runtime", LauncherTheme.Primary);
            return dialog.Choice;
        }, DispatcherPriority.Normal, token).Task;

    private sealed class StartupConsentDialog : Window
    {
        public StartupPromptChoice Choice { get; private set; } = new(StartupDecision.Cancel);

        public StartupConsentDialog(LauncherWindow parent, StartupPrompt prompt)
        {
            Title = "Vicio - Download consent";
            WindowStartupLocation = WindowStartupLocation.CenterOwner;
            Width = 500;
            SizeToContent = SizeToContent.Height;
            ResizeMode = ResizeMode.NoResize;
            Background = (Brush)parent.FindResource("Surface");
            Foreground = Brushes.White;
            FontFamily = LauncherTheme.Sans;
            FontSize = 14;
            ShowInTaskbar = false;
            Resources.MergedDictionaries.Add(parent.Resources.MergedDictionaries[0]);

            var contents = new StackPanel { Margin = new Thickness(22) };
            contents.Children.Add(Text(prompt.Title, 21, weight: FontWeights.SemiBold));
            var requirement = Text(prompt.Required ? "Required to continue startup" : "Optional download", 13,
                prompt.Required ? LauncherTheme.Warning : LauncherTheme.Muted);
            requirement.Margin = new Thickness(0, 6, 0, 12);
            contents.Children.Add(requirement);

            var details = new StackPanel();
            details.Children.Add(Text(prompt.Message));
            var source = Text("Source: " + prompt.Source, 13, LauncherTheme.Muted);
            source.Margin = new Thickness(0, 9, 0, 0);
            details.Children.Add(source);
            if (prompt.Bytes > 0)
                details.Children.Add(Text($"Approximate size: {prompt.Bytes:N0} bytes", 13, LauncherTheme.Muted));
            contents.Children.Add(new ScrollViewer { Content = details, MaxHeight = 220,
                VerticalScrollBarVisibility = ScrollBarVisibility.Auto });

            var remember = new CheckBox { Content = "Skip this download on future starts",
                Foreground = Brushes.White, Margin = new Thickness(0, 12, 0, 0) };
            if (!prompt.Required) contents.Children.Add(remember);

            var actions = new WrapPanel { Margin = new Thickness(0, 16, 0, 0) };
            var download = parent.Button("Download", () => Choose(StartupDecision.Accept), "PrimaryButton");
            var cancel = parent.Button("Cancel startup", () => Choose(StartupDecision.Cancel));
            cancel.IsCancel = true;
            AddButtons(actions, download);
            if (!prompt.Required)
                AddButtons(actions, parent.Button("Skip", () => Choose(StartupDecision.Decline, remember.IsChecked == true)));
            AddButtons(actions, cancel);
            contents.Children.Add(actions);
            Content = contents;
            Loaded += (_, _) => cancel.Focus();
        }

        private void Choose(StartupDecision decision, bool remember = false)
        {
            Choice = new(decision, remember);
            Close();
        }
    }

    private void RequestCancellation()
    {
        if (_operation is null || _cancelRequest is not null)
            return;
        _cancelRequest = _operation.CancelAsync();
        SetSession("Canceling", LauncherTheme.Warning);
        SetControls();
    }

    private void OnClosing(object? sender, CancelEventArgs args)
    {
        if (_submittingControl)
        {
            args.Cancel = true;
            SetSession("Waiting for runtime receipt", LauncherTheme.Warning);
            return;
        }
        if (_operation is null)
            return;
        args.Cancel = true;
        if (_closeAfterOperation)
            return;
        if (MessageBox.Show(this, "Cancel the current operation and close the launcher?",
            Title, MessageBoxButton.OKCancel, MessageBoxImage.Question, MessageBoxResult.Cancel) != MessageBoxResult.OK)
            return;
        _closeAfterOperation = true;
        if (_operation is null)
            Dispatcher.BeginInvoke(new Action(Close));
        else
            RequestCancellation();
    }

    private void QueueOutput(string output)
    {
        lock (_outputLock)
        {
            ConsoleLevel level = ConsoleLevelOf(output);
            bool consentNotice = output.StartsWith("Startup download consent", StringComparison.Ordinal);
            if (level != ConsoleLevel.Detail && !consentNotice)
            {
                _pendingOutput.AppendLine(output);
                TrimHistory(_pendingOutput);
            }
        }
    }

    private static void TrimHistory(StringBuilder buffer)
    {
        if (buffer.Length > ActivityLimit)
            buffer.Remove(0, buffer.Length - ActivityLimit);
    }

    private void FlushActivity()
    {
        string output;
        lock (_outputLock)
        {
            if (_pendingOutput.Length == 0)
                return;
            output = _pendingOutput.ToString();
            _pendingOutput.Clear();
        }
        AppendActivity(output);
    }

    private enum ConsoleLevel { Normal, Detail, Warning, Error, Plugin }

    private static ConsoleLevel ConsoleLevelOf(string output)
    {
        ReadOnlySpan<char> text = output.AsSpan().TrimStart();
        int timestampEnd = text.IndexOf(' ');
        if (text.Length > 20 && timestampEnd > 0 && text[4] == '-' && text[7] == '-' && text[10] == 'T')
            text = text[(timestampEnd + 1)..].TrimStart();

        const string openVHook = "[OpenVHook]";
        bool plugin = text.StartsWith(openVHook, StringComparison.OrdinalIgnoreCase) ||
            text.Contains("ScriptHookV.dll", StringComparison.OrdinalIgnoreCase);
        if (text.StartsWith(openVHook, StringComparison.OrdinalIgnoreCase))
            text = text[openVHook.Length..].TrimStart();

        if (text.StartsWith("[", StringComparison.Ordinal)) text = text[1..];
        int boundary = text.IndexOfAny(' ', ':', ']');
        var level = boundary < 0 ? text : text[..boundary];
        if (level.Equals("error", StringComparison.OrdinalIgnoreCase) || level.Equals("fatal", StringComparison.OrdinalIgnoreCase) ||
            level.Equals("failed", StringComparison.OrdinalIgnoreCase) ||
            (text.StartsWith("thread '", StringComparison.Ordinal) && text.Contains("panicked at", StringComparison.Ordinal)))
            return ConsoleLevel.Error;
        if (level.Equals("warn", StringComparison.OrdinalIgnoreCase) || level.Equals("warning", StringComparison.OrdinalIgnoreCase))
            return ConsoleLevel.Warning;
        if (level.Equals("trace", StringComparison.OrdinalIgnoreCase) || level.Equals("debug", StringComparison.OrdinalIgnoreCase))
            return ConsoleLevel.Detail;
        return plugin ? ConsoleLevel.Plugin : ConsoleLevel.Normal;
    }

    private void AppendActivity(string output, Brush? foreground = null)
    {
        using var reader = new StringReader(output);
        _activity.BeginChange();
        try
        {
            while (reader.ReadLine() is { } line)
            {
                ConsoleLevel level = ConsoleLevelOf(line);
                if (level == ConsoleLevel.Detail) continue;
                if (line.Length >= ActivityLimit) line = line[..(ActivityLimit - 1)];
                int characters = line.Length + 1;
                var paragraph = new Paragraph(new Run(line))
                {
                    Margin = new Thickness(0),
                    Foreground = foreground ?? (level switch
                    {
                        ConsoleLevel.Warning => LauncherTheme.Warning,
                        ConsoleLevel.Error => LauncherTheme.Danger,
                        ConsoleLevel.Plugin => LauncherTheme.Success,
                        _ => Brushes.White
                    }),
                    Tag = characters
                };
                _activity.Document.Blocks.Add(paragraph);
                _consoleCharacters += characters;
            }
            while (_consoleCharacters > ActivityLimit && _activity.Document.Blocks.FirstBlock is { } oldest)
            {
                if (oldest.Tag is int characters) _consoleCharacters -= characters;
                _activity.Document.Blocks.Remove(oldest);
            }
        }
        finally { _activity.EndChange(); }

        if (_consoleCharacters > 0) _emptyConsole.Visibility = Visibility.Collapsed;
        if (_followConsole) _activity.ScrollToEnd();
    }

    private void ConsoleScrolled(object sender, ScrollChangedEventArgs change)
    {
        if (!_activity.IsVisible || change.ViewportHeight <= 0) return;
        bool bottom = change.ExtentHeight - change.ViewportHeight - change.VerticalOffset <= 1;
        if (bottom || (change.VerticalChange != 0 && change.ExtentHeightChange == 0 && change.ViewportHeightChange == 0))
            SetConsoleFollowing(bottom);
        if (_followConsole && !bottom) _activity.ScrollToEnd();
    }

    private void SetConsoleFollowing(bool following)
    {
        _followConsole = following;
        if (_jumpToLatest is not null)
            _jumpToLatest.Visibility = following ? Visibility.Collapsed : Visibility.Visible;
    }

    private void FollowConsole()
    {
        SetConsoleFollowing(true);
        _activity.ScrollToEnd();
    }

    private void SetControls()
    {
        if (_playStop is not null)
        {
            _playStop.Visibility = _operation is null ? Visibility.Collapsed : Visibility.Visible;
            _playStop.Content = _ownsLaunch ? "Stop session" : "Cancel operation";
            _playStop.IsEnabled = _cancelRequest is null;
        }
        bool idle = !_loadingConfig && _operation is null && !_submittingControl;
        foreach (var control in _commandControls)
            control.IsEnabled = idle;
        _profiles.IsEnabled = idle;
        if (_graphicsButton is not null)
            _graphicsButton.IsEnabled = !_editingGraphics && !_loadingConfig && !_submittingControl &&
                _cancelRequest is null && (_operation is null || _ownsLaunch);
        bool canStart = idle && _sessionOverview is not ({ Running: true } or { Busy: true });
        if (_playStart is not null) _playStart.IsEnabled = canStart;
        if (_precacheStart is not null) _precacheStart.IsEnabled = canStart;
        if (_playPrecache is not null)
        {
            _playPrecache.IsEnabled = canStart && !_precached && _readiness == Readiness.Ready;
            _playPrecache.ToolTip = _precached ? "A full preparation pass completed for this runtime; unsupported shaders may remain. See Runs for details."
                : "Prepare every recorded shader and pipeline now. Only needed once per runtime.";
        }
        if (_initializeConfig is not null)
            _initializeConfig.Visibility = _configExists ? Visibility.Collapsed : Visibility.Visible;
        _cancel.Visibility = _operation is null ? Visibility.Collapsed : Visibility.Visible;
        _cancel.IsEnabled = _operation is not null && _cancelRequest is null;
        bool canRequestPatch = (idle || _ownsLaunch) && !_submittingControl && _cancelRequest is null;
        if (_patchApplyButton is not null)
            _patchApplyButton.IsEnabled = canRequestPatch;
        if (_patchRestoreButton is not null)
            _patchRestoreButton.IsEnabled = canRequestPatch;
        UpdateVariableControls();
        SetStorageControls();
        _graphicsAvailabilityChanged?.Invoke();
    }

    private void SetSession(string status, Brush brush)
    {
        SetLiveText(_playStatus, status);
        _playStatus.Foreground = brush;
        _playLight.Background = ReferenceEquals(brush, LauncherTheme.Danger) ? LauncherTheme.Danger : _readiness switch
        {
            Readiness.Ready => LauncherTheme.Success,
            Readiness.NotFound => LauncherTheme.Warning,
            Readiness.Error => LauncherTheme.Danger,
            _ => LauncherTheme.Muted
        };
        _sessionIndicator.Background = brush;
        _session.Foreground = brush;
        SetLiveText(_session, status);
    }

    private static void SetLiveText(TextBlock text, string value)
    {
        text.Text = value;
        if (UIElementAutomationPeer.FromElement(text) is { } peer)
            peer.RaiseAutomationEvent(AutomationEvents.LiveRegionChanged);
    }

    private void OpenPath(string target)
    {
        try
        {
            if (!File.Exists(target) && !Directory.Exists(target))
            {
                SetSession("Path unavailable", LauncherTheme.Warning);
                AppendActivity($"Path unavailable: {target}{Environment.NewLine}");
                return;
            }
            using var process = Process.Start(new ProcessStartInfo(target) { UseShellExecute = true });
        }
        catch (Exception ex)
        {
            SetSession("Could not open path", LauncherTheme.Danger);
            AppendActivity($"{ex.Message}{Environment.NewLine}");
        }
    }

    private void CopyText(string text)
    {
        if (text.Length == 0)
            return;
        try
        {
            Clipboard.SetText(text);
        }
        catch (System.Runtime.InteropServices.ExternalException ex)
        {
            SetSession("Clipboard unavailable", LauncherTheme.Warning);
            AppendActivity($"{ex.Message}{Environment.NewLine}");
        }
    }

    private static void AddListRow(ListBox list, object value, string label)
    {
        var text = Text(label, 13, mono: true);
        text.TextWrapping = TextWrapping.NoWrap;
        text.TextTrimming = TextTrimming.CharacterEllipsis;
        var item = new ListBoxItem { Content = text, Tag = value, ToolTip = label };
        AutomationProperties.SetName(item, label);
        list.Items.Add(item);
    }

    private Button CommandButton(string text, Func<Task> action, string style = "GhostButton")
    {
        var button = NewButton(text, style);
        button.Click += async (_, _) => await action();
        _commandControls.Add(button);
        return button;
    }

    private Button Button(string text, Action action, string style = "GhostButton")
    {
        var button = NewButton(text, style);
        button.Click += (_, _) => action();
        return button;
    }

    private Button NewButton(string text, string style) => new()
    {
        Content = text,
        Style = (Style)FindResource(style)
    };

    private Button CaptionButton(string glyph, string name, Action action)
    {
        var button = Button(glyph, action, "TitleButton");
        button.FontFamily = new FontFamily("Segoe MDL2 Assets");
        button.FontSize = 11;
        button.ToolTip = name;
        AutomationProperties.SetName(button, name);
        WindowChrome.SetIsHitTestVisibleInChrome(button, true);
        return button;
    }

    private static Border IconTile(string glyph, int size) => new()
    {
        Width = size,
        Height = size,
        CornerRadius = new CornerRadius(6),
        Background = LauncherTheme.AccentTint,
        VerticalAlignment = VerticalAlignment.Center,
        Child = new TextBlock
        {
            Text = glyph,
            FontFamily = new FontFamily("Segoe MDL2 Assets"),
            FontSize = 12,
            Foreground = LauncherTheme.Primary,
            HorizontalAlignment = HorizontalAlignment.Center,
            VerticalAlignment = VerticalAlignment.Center
        }
    };

    private static TextBlock Text(string text, double size = 14, Brush? color = null, bool mono = false,
        FontWeight? weight = null) => new()
    {
        Text = text,
        FontSize = size,
        FontFamily = mono ? LauncherTheme.Mono : LauncherTheme.Sans,
        FontWeight = weight ?? FontWeights.Normal,
        Foreground = color ?? Brushes.White,
        TextWrapping = TextWrapping.Wrap
    };

    private static StackPanel Page(string name, string subtitle)
    {
        var page = new StackPanel { Margin = new Thickness(0, 0, 6, 2) };
        page.Children.Add(Text(name, 28, weight: FontWeights.Bold));
        var hint = Text(subtitle, 14, LauncherTheme.Muted);
        hint.Margin = new Thickness(0, 3, 0, 14);
        page.Children.Add(hint);
        return page;
    }

    private static StackPanel Field(string label, UIElement value)
    {
        var stack = new StackPanel { Margin = new Thickness(0, 0, 8, 0) };
        var caption = Text(label, 12, LauncherTheme.Muted);
        caption.Margin = new Thickness(0, 0, 0, 4);
        stack.Children.Add(caption);
        stack.Children.Add(value);
        return stack;
    }

    private static FrameworkElement WithGap(FrameworkElement element, bool top = false)
    {
        element.Margin = top ? new Thickness(0, 12, 0, 0) : new Thickness(0, 0, 0, 12);
        return element;
    }

    private static void AddButtons(Panel panel, params Button[] buttons)
    {
        foreach (var button in buttons)
        {
            button.Margin = new Thickness(0, 0, 7, 5);
            panel.Children.Add(button);
        }
    }
}
