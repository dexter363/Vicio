using System;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Markup;
using System.Windows.Media;
using System.Windows.Media.Animation;

namespace Victory.Launcher;

internal static class LauncherTheme
{
    internal static readonly Brush Primary = ColorBrush("#FFF58BCD");
    internal static readonly Brush Muted = ColorBrush("#FFB9ACCA");
    internal static readonly Brush Success = ColorBrush("#FF85EFBE");
    internal static readonly Brush Warning = ColorBrush("#FFFF9500");
    internal static readonly Brush Danger = ColorBrush("#FFFF6464");
    internal static readonly Brush Divider = ColorBrush("#32D6B4E1");
    internal static readonly Brush Glass = ColorBrush("#B51D162E");
    internal static readonly Brush AccentTint = ColorBrush("#38F58BCD");
    internal static readonly FontFamily Sans = new("Segoe UI");
    internal static readonly FontFamily Mono = new("Cascadia Mono, Consolas");

    internal static Brush ColorBrush(string hex)
    {
        var brush = (SolidColorBrush)new BrushConverter().ConvertFromInvariantString(hex)!;
        brush.Freeze();
        return brush;
    }

    internal static Border Card(UIElement child, bool emphasized = false) => new()
    {
        Child = child,
        CornerRadius = new CornerRadius(emphasized ? 16 : 12),
        Background = Glass,
        BorderBrush = emphasized ? AccentTint : Divider,
        BorderThickness = new Thickness(1),
        Padding = new Thickness(emphasized ? 24 : 16)
    };

    internal static void Enter(FrameworkElement view)
    {
        if (!SystemParameters.ClientAreaAnimation || !view.IsLoaded)
            return;

        var transform = new TranslateTransform();
        view.RenderTransform = transform;
        var duration = TimeSpan.FromSeconds(0.4);
        var easing = new CubicEase { EasingMode = EasingMode.EaseOut };
        view.BeginAnimation(UIElement.OpacityProperty, new DoubleAnimation(0, 1, duration)
        {
            EasingFunction = easing,
            FillBehavior = FillBehavior.Stop
        });
        transform.BeginAnimation(TranslateTransform.YProperty, new DoubleAnimation(12, 0, duration)
        {
            EasingFunction = easing,
            FillBehavior = FillBehavior.Stop
        });
    }

    internal static ResourceDictionary Load() => (ResourceDictionary)XamlReader.Parse("""
        <ResourceDictionary xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
                            xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml">
            <SolidColorBrush x:Key="Surface">#FF241B36</SolidColorBrush>
            <SolidColorBrush x:Key="Border">#FF4B355B</SolidColorBrush>
            <SolidColorBrush x:Key="Primary">#FFF58BCD</SolidColorBrush>
            <SolidColorBrush x:Key="PrimaryDark">#FFDD6AB4</SolidColorBrush>
            <SolidColorBrush x:Key="PrimaryLight">#FFFFB9E3</SolidColorBrush>
            <SolidColorBrush x:Key="AccentTint">#38F58BCD</SolidColorBrush>
            <SolidColorBrush x:Key="ThinTint">#18FFFFFF</SolidColorBrush>

            <ControlTemplate x:Key="PlayConsoleTemplate" TargetType="Expander">
                <ContentPresenter ContentSource="Content" />
            </ControlTemplate>

            <Style x:Key="GhostButton" TargetType="Button">
                <Setter Property="Background" Value="#26000000" />
                <Setter Property="BorderBrush" Value="#40FFFFFF" />
                <Setter Property="BorderThickness" Value="1" />
                <Setter Property="Foreground" Value="#FFF2F2F7" />
                <Setter Property="FontSize" Value="13" />
                <Setter Property="FontWeight" Value="SemiBold" />
                <Setter Property="MinHeight" Value="34" />
                <Setter Property="Padding" Value="12,5" />
                <Setter Property="Cursor" Value="Hand" />
                <Setter Property="FocusVisualStyle" Value="{x:Null}" />
                <Setter Property="Template">
                    <Setter.Value>
                        <ControlTemplate TargetType="Button">
                            <Border x:Name="Frame" CornerRadius="8"
                                    Background="{TemplateBinding Background}"
                                    BorderBrush="{TemplateBinding BorderBrush}"
                                    BorderThickness="{TemplateBinding BorderThickness}"
                                    Padding="{TemplateBinding Padding}">
                                <ContentPresenter HorizontalAlignment="Center"
                                                  VerticalAlignment="Center"
                                                  RecognizesAccessKey="True" />
                            </Border>
                            <ControlTemplate.Triggers>
                                <Trigger Property="IsKeyboardFocused" Value="True">
                                    <Setter TargetName="Frame" Property="BorderBrush"
                                            Value="{StaticResource PrimaryLight}" />
                                </Trigger>
                                <Trigger Property="IsPressed" Value="True">
                                    <Setter TargetName="Frame" Property="Opacity" Value="0.85" />
                                </Trigger>
                                <Trigger Property="IsEnabled" Value="False">
                                    <Setter TargetName="Frame" Property="Opacity" Value="0.4" />
                                </Trigger>
                            </ControlTemplate.Triggers>
                        </ControlTemplate>
                    </Setter.Value>
                </Setter>
                <Style.Triggers>
                    <Trigger Property="IsMouseOver" Value="True">
                        <Setter Property="Background" Value="{StaticResource AccentTint}" />
                        <Setter Property="Foreground" Value="{StaticResource PrimaryLight}" />
                    </Trigger>
                </Style.Triggers>
            </Style>

            <Style x:Key="PrimaryButton" TargetType="Button" BasedOn="{StaticResource GhostButton}">
                <Setter Property="Background" Value="{StaticResource Primary}" />
                <Setter Property="BorderBrush" Value="{StaticResource Primary}" />
                <Setter Property="Foreground" Value="Black" />
                <Setter Property="Padding" Value="16,7" />
                <Style.Triggers>
                    <Trigger Property="IsMouseOver" Value="True">
                        <Setter Property="Background" Value="{StaticResource PrimaryDark}" />
                        <Setter Property="Foreground" Value="Black" />
                    </Trigger>
                </Style.Triggers>
            </Style>

            <Style x:Key="TitleButton" TargetType="Button" BasedOn="{StaticResource GhostButton}">
                <Setter Property="Width" Value="42" />
                <Setter Property="Padding" Value="0" />
                <Setter Property="Background" Value="Transparent" />
                <Setter Property="BorderBrush" Value="Transparent" />
                <Style.Triggers>
                    <Trigger Property="IsMouseOver" Value="True">
                        <Setter Property="Background" Value="#22FFFFFF" />
                        <Setter Property="Foreground" Value="White" />
                    </Trigger>
                </Style.Triggers>
            </Style>

            <Style TargetType="TextBox">
                <Setter Property="MinHeight" Value="34" />
                <Setter Property="Padding" Value="9,6" />
                <Setter Property="VerticalContentAlignment" Value="Center" />
                <Setter Property="Background" Value="{StaticResource Surface}" />
                <Setter Property="BorderBrush" Value="#26FFFFFF" />
                <Setter Property="BorderThickness" Value="1" />
                <Setter Property="Foreground" Value="White" />
                <Setter Property="CaretBrush" Value="{StaticResource Primary}" />
                <Setter Property="SelectionBrush" Value="{StaticResource PrimaryDark}" />
                <Setter Property="Template">
                    <Setter.Value>
                        <ControlTemplate TargetType="TextBox">
                            <Border x:Name="Frame" CornerRadius="8"
                                    Background="{TemplateBinding Background}"
                                    BorderBrush="{TemplateBinding BorderBrush}"
                                    BorderThickness="{TemplateBinding BorderThickness}"
                                    Padding="{TemplateBinding Padding}">
                                <ScrollViewer x:Name="PART_ContentHost"
                                              Focusable="False"
                                              VerticalAlignment="{TemplateBinding VerticalContentAlignment}" />
                            </Border>
                            <ControlTemplate.Triggers>
                                <Trigger Property="IsKeyboardFocusWithin" Value="True">
                                    <Setter TargetName="Frame" Property="BorderBrush" Value="{StaticResource Primary}" />
                                </Trigger>
                            </ControlTemplate.Triggers>
                        </ControlTemplate>
                    </Setter.Value>
                </Setter>
            </Style>

            <Style TargetType="ComboBoxItem">
                <Setter Property="Foreground" Value="White" />
                <Setter Property="Padding" Value="9,6" />
                <Setter Property="Template">
                    <Setter.Value>
                        <ControlTemplate TargetType="ComboBoxItem">
                            <Border x:Name="Row" Background="Transparent" Padding="{TemplateBinding Padding}"
                                    CornerRadius="6">
                                <ContentPresenter />
                            </Border>
                            <ControlTemplate.Triggers>
                                <Trigger Property="IsSelected" Value="True">
                                    <Setter TargetName="Row" Property="Background" Value="#1A4EA3FF" />
                                </Trigger>
                                <Trigger Property="IsHighlighted" Value="True">
                                    <Setter TargetName="Row" Property="Background" Value="{StaticResource AccentTint}" />
                                </Trigger>
                            </ControlTemplate.Triggers>
                        </ControlTemplate>
                    </Setter.Value>
                </Setter>
            </Style>

            <Style TargetType="ComboBox">
                <Setter Property="MinHeight" Value="34" />
                <Setter Property="Background" Value="{StaticResource Surface}" />
                <Setter Property="BorderBrush" Value="#26FFFFFF" />
                <Setter Property="BorderThickness" Value="1" />
                <Setter Property="Foreground" Value="White" />
                <Setter Property="FocusVisualStyle" Value="{x:Null}" />
                <Setter Property="Template">
                    <Setter.Value>
                        <ControlTemplate TargetType="ComboBox">
                            <Grid>
                                <Border x:Name="Frame" CornerRadius="8"
                                        Background="{TemplateBinding Background}"
                                        BorderBrush="{TemplateBinding BorderBrush}"
                                        BorderThickness="{TemplateBinding BorderThickness}" />
                                <ToggleButton Focusable="False" ClickMode="Press"
                                              IsChecked="{Binding IsDropDownOpen, Mode=TwoWay, RelativeSource={RelativeSource TemplatedParent}}">
                                    <ToggleButton.Template>
                                        <ControlTemplate TargetType="ToggleButton">
                                            <Border Background="Transparent" />
                                        </ControlTemplate>
                                    </ToggleButton.Template>
                                </ToggleButton>
                                <ContentPresenter x:Name="SelectedValue" Margin="9,0,26,0" VerticalAlignment="Center"
                                                  IsHitTestVisible="False"
                                                  Content="{TemplateBinding SelectionBoxItem}"
                                                  ContentTemplate="{TemplateBinding SelectionBoxItemTemplate}"
                                                  ContentTemplateSelector="{TemplateBinding ItemTemplateSelector}" />
                                <TextBox x:Name="PART_EditableTextBox" Margin="9,0,26,0" Padding="0" MinHeight="0"
                                         BorderThickness="0" Background="Transparent" Visibility="Collapsed"
                                         Foreground="{TemplateBinding Foreground}" />
                                <Path Width="10" Height="6" Data="M 1,1 L 5,5 L 9,1"
                                      Stroke="{StaticResource Primary}" StrokeThickness="1.4"
                                      HorizontalAlignment="Right" VerticalAlignment="Center"
                                      Margin="0,0,10,0" IsHitTestVisible="False" />
                                <Popup x:Name="PART_Popup" Placement="Bottom"
                                       IsOpen="{TemplateBinding IsDropDownOpen}" AllowsTransparency="True"
                                       Focusable="False" PopupAnimation="Fade">
                                    <Border Background="{StaticResource Surface}" BorderBrush="#40FFFFFF"
                                            BorderThickness="1" CornerRadius="8" Padding="3"
                                            MinWidth="{TemplateBinding ActualWidth}"
                                            MaxHeight="{TemplateBinding MaxDropDownHeight}">
                                        <ScrollViewer VerticalScrollBarVisibility="Auto">
                                            <ItemsPresenter KeyboardNavigation.DirectionalNavigation="Contained" />
                                        </ScrollViewer>
                                    </Border>
                                </Popup>
                            </Grid>
                            <ControlTemplate.Triggers>
                                <Trigger Property="IsEditable" Value="True">
                                    <Setter TargetName="SelectedValue" Property="Visibility" Value="Collapsed" />
                                    <Setter TargetName="PART_EditableTextBox" Property="Visibility" Value="Visible" />
                                </Trigger>
                                <Trigger Property="IsKeyboardFocusWithin" Value="True">
                                    <Setter TargetName="Frame" Property="BorderBrush" Value="{StaticResource Primary}" />
                                </Trigger>
                                <Trigger Property="IsEnabled" Value="False">
                                    <Setter Property="Opacity" Value="0.5" />
                                </Trigger>
                            </ControlTemplate.Triggers>
                        </ControlTemplate>
                    </Setter.Value>
                </Setter>
            </Style>

            <Style TargetType="ListBox">
                <Setter Property="Background" Value="Transparent" />
                <Setter Property="BorderThickness" Value="0" />
                <Setter Property="Foreground" Value="White" />
                <Setter Property="ScrollViewer.HorizontalScrollBarVisibility" Value="Disabled" />
            </Style>

            <Style TargetType="ListBoxItem">
                <Setter Property="HorizontalContentAlignment" Value="Stretch" />
                <Setter Property="Margin" Value="0,2" />
                <Setter Property="Padding" Value="8,7" />
                <Setter Property="Foreground" Value="White" />
                <Setter Property="FocusVisualStyle" Value="{x:Null}" />
                <Setter Property="Template">
                    <Setter.Value>
                        <ControlTemplate TargetType="ListBoxItem">
                            <Border x:Name="Frame" CornerRadius="6" Background="Transparent"
                                    BorderThickness="1" BorderBrush="Transparent"
                                    Padding="{TemplateBinding Padding}">
                                <ContentPresenter HorizontalAlignment="{TemplateBinding HorizontalContentAlignment}"
                                                  VerticalAlignment="{TemplateBinding VerticalContentAlignment}" />
                            </Border>
                            <ControlTemplate.Triggers>
                                <Trigger Property="IsMouseOver" Value="True">
                                    <Setter TargetName="Frame" Property="Background" Value="{StaticResource ThinTint}" />
                                </Trigger>
                                <Trigger Property="IsSelected" Value="True">
                                    <Setter TargetName="Frame" Property="Background" Value="{StaticResource AccentTint}" />
                                </Trigger>
                                <Trigger Property="IsKeyboardFocused" Value="True">
                                    <Setter TargetName="Frame" Property="BorderBrush" Value="{StaticResource Primary}" />
                                </Trigger>
                            </ControlTemplate.Triggers>
                        </ControlTemplate>
                    </Setter.Value>
                </Setter>
            </Style>

            <Style TargetType="CheckBox">
                <Setter Property="Foreground" Value="White" />
                <Setter Property="MinHeight" Value="30" />
                <Setter Property="FocusVisualStyle" Value="{x:Null}" />
                <Setter Property="Cursor" Value="Hand" />
                <Setter Property="Template">
                    <Setter.Value>
                        <ControlTemplate TargetType="CheckBox">
                            <StackPanel Orientation="Horizontal" Background="Transparent">
                                <Border x:Name="Frame" Width="17" Height="17" CornerRadius="4"
                                        Background="{StaticResource Surface}" BorderBrush="#55FFFFFF"
                                        BorderThickness="1" VerticalAlignment="Center" Margin="0,0,7,0">
                                    <Path x:Name="Check" Data="M 2,6 L 5,9 L 12,2"
                                          Stroke="Black" StrokeThickness="1.6" Visibility="Collapsed"
                                          HorizontalAlignment="Center" VerticalAlignment="Center" />
                                </Border>
                                <ContentPresenter VerticalAlignment="Center" RecognizesAccessKey="True" />
                            </StackPanel>
                            <ControlTemplate.Triggers>
                                <Trigger Property="IsChecked" Value="True">
                                    <Setter TargetName="Frame" Property="Background" Value="{StaticResource Primary}" />
                                    <Setter TargetName="Check" Property="Visibility" Value="Visible" />
                                </Trigger>
                                <Trigger Property="IsKeyboardFocused" Value="True">
                                    <Setter TargetName="Frame" Property="BorderBrush" Value="White" />
                                </Trigger>
                            </ControlTemplate.Triggers>
                        </ControlTemplate>
                    </Setter.Value>
                </Setter>
            </Style>
        </ResourceDictionary>
        """);
}
