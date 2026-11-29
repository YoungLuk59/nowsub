using System;
using System.ComponentModel;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Markup;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Windows.Threading;
using Forms = System.Windows.Forms;

namespace NowSub.Desktop
{
    internal sealed class PreviewWindow : Window
    {
        private readonly CaptionSettings settings = new CaptionSettings();
        private readonly SourceServer server;
        private readonly bool demo;
        private readonly bool separateSettings;
        private readonly Image caption = new Image { Stretch = Stretch.Uniform, IsHitTestVisible = false };
        private readonly Window panel;
        private readonly TextBlock status;
        private readonly TextBlock feedback;
        private readonly Uri address;
        private readonly bool hostInput;
        private Process localCore;
        private readonly Func<Action<string>, CancellationToken, Task<Process>> beginCore;
        private readonly CancellationTokenSource lifetime = new();
        private readonly TranslationRuntime translation = new();
        private readonly List<Task> pendingTranslation = new();
        private readonly HashSet<string> preparedLanguages = new();
        private CancellationTokenSource translationSession;
        private CheckBox translationSwitch;
        private string preparingCore;
        private readonly ContextMenu inputs = new ContextMenu();
        private readonly DispatcherTimer hoverTimer;
        private readonly DispatcherTimer hideTimer;
        private CaptionConnection connection;
        private string recognitionLanguage = "auto";
        private CaptionData current;
        private long lastCaption;
        private int connectionRevision;
        private bool renderQueued;
        private bool dismissed;
        private bool trackingPanel;
        private bool keyboardPanel;
        private bool choosingFont;
        private bool choosingColor;
        private bool shuttingDown;
        private bool sessionStarted;
        private Point dragOrigin;
        private Point windowOrigin;

        [StructLayout(LayoutKind.Sequential)]
        private struct NativePoint { public int X; public int Y; }

        private sealed class ColorDialogOwner : Forms.IWin32Window
        {
            public ColorDialogOwner(IntPtr handle) { Handle = handle; }
            public IntPtr Handle { get; }
        }

        [DllImport("user32.dll")]
        [return: MarshalAs(UnmanagedType.Bool)]
        private static extern bool GetCursorPos(out NativePoint point);

        [DllImport("user32.dll")]
        private static extern IntPtr GetForegroundWindow();

        public PreviewWindow(SourceServer server, Uri address, bool demo, bool hostInput = false,
            Func<Action<string>, CancellationToken, Task<Process>> beginCore = null, bool separateSettings = false)
        {
            this.server = server;
            this.address = address;
            this.hostInput = hostInput;
            this.demo = demo;
            this.beginCore = beginCore;
            this.separateSettings = separateSettings;
            Title = "NowSub 实时字幕";
            Width = 900;
            Height = 300;
            WindowStyle = WindowStyle.None;
            ResizeMode = ResizeMode.NoResize;
            AllowsTransparency = true;
            Background = Brushes.Transparent;
            WindowStartupLocation = WindowStartupLocation.CenterScreen;
            UseLayoutRounding = true;
            RenderOptions.SetBitmapScalingMode(caption, BitmapScalingMode.HighQuality);
            var viewport = new Grid { Background = Brushes.Transparent };
            viewport.Children.Add(caption);
            if (separateSettings)
                viewport.MouseLeftButtonDown += (_, e) => { if (e.LeftButton == MouseButtonState.Pressed) DragMove(); };
            Content = viewport;

            using (Stream theme = Assembly.GetExecutingAssembly().GetManifestResourceStream("SubtitleTheme"))
                Resources.MergedDictionaries.Add((ResourceDictionary)XamlReader.Load(theme));

            status = Text("连接中", 12, "Muted");
            feedback = Text("", 12, "Muted");
            panel = new Window
            {
                Title = "实时字幕设置",
                Width = 784,
                SizeToContent = SizeToContent.Height,
                WindowStyle = WindowStyle.None,
                ResizeMode = ResizeMode.NoResize,
                AllowsTransparency = true,
                Background = Brushes.Transparent,
                ShowActivated = separateSettings,
                ShowInTaskbar = false,
                WindowStartupLocation = separateSettings ? WindowStartupLocation.CenterScreen : WindowStartupLocation.Manual,
                UseLayoutRounding = true,
                FontFamily = new FontFamily("Microsoft YaHei UI, Segoe UI"),
                Content = MakePanel(),
            };
            panel.PreviewKeyDown += (_, e) =>
            {
                if (e.Key == Key.Escape) { DismissPanel(); e.Handled = true; }
            };
            panel.PreviewMouseDown += (_, _) => { keyboardPanel = false; };
            panel.Closing += (_, e) =>
            {
                if (shuttingDown) return;
                e.Cancel = true;
                Dispatcher.InvokeAsync(DismissPanel);
            };
            Closing += (_, e) =>
            {
                if (CloseToTray)
                {
                    e.Cancel = true;
                    _ = Dispatcher.InvokeAsync(() => { if (CloseToTray) Hide(); });
                    return;
                }
                shuttingDown = true;
            };
            PreviewKeyDown += (_, e) =>
            {
                if (separateSettings || (e.Key != Key.Tab && e.Key != Key.Space)) return;
                dismissed = false;
                keyboardPanel = true;
                ShowSettings();
                e.Handled = true;
            };

            hideTimer = new DispatcherTimer();
            hideTimer.Tick += (_, _) => Expire();
            hoverTimer = new DispatcherTimer(DispatcherPriority.Input) { Interval = TimeSpan.FromMilliseconds(25) };
            hoverTimer.Tick += (_, _) => CheckHover();
            Loaded += async (_, _) =>
            {
                if (!separateSettings)
                {
                    panel.Owner = this;
                    PositionPanel();
                }
                await StartSession();
            };
            IsVisibleChanged += (_, _) =>
            {
                if (separateSettings) return;
                if (IsVisible) hoverTimer.Start();
                else
                {
                    hoverTimer.Stop();
                    if (panel.IsVisible) DismissPanel();
                    dismissed = false;
                }
            };
            LocationChanged += (_, _) => PositionPanel();
            SizeChanged += (_, _) => PlaceCaption();
            StateChanged += (_, _) => { if (!separateSettings && WindowState == WindowState.Minimized) panel.Hide(); };
            Closed += (_, _) =>
            {
                hoverTimer.Stop();
                hideTimer.Stop();
                connectionRevision++;
                connection?.Dispose();
                lifetime.Cancel();
                translationSession?.Cancel();
                TranslationRuntime.Stop(localCore);
                translation.StopOwned();
                _ = Task.WhenAll(pendingTranslation).ContinueWith(_ => translation.Dispose(), TaskScheduler.Default);
            };
        }

        internal bool CloseToTray { get; set; }

        internal void ShowSettings()
        {
            ShowPanel();
            panel.Activate();
            panel.MoveFocus(new TraversalRequest(FocusNavigationDirection.First));
        }

        // 启动识别不依赖窗体第一次显示，隐藏时仍给网页源推送字幕。
        internal async Task StartSession()
        {
            if (sessionStarted || shuttingDown) return;
            sessionStarted = true;
            Connect();
            QueueRender();
            if (beginCore != null) await InitializeCore();
        }

        private Brush Brush(string name) => (Brush)Resources[name];

        private TextBlock Text(string text, double size, string colour)
        {
            return new TextBlock
            {
                Text = text,
                FontSize = size,
                Foreground = Brush(colour),
                VerticalAlignment = VerticalAlignment.Center,
            };
        }

        private Button Button(string text)
        {
            return new Button { Style = (Style)Resources["PanelButton"], Height = 32, Content = text };
        }

        private UIElement MakePanel()
        {
            var stack = new StackPanel();
            var header = new DockPanel { Background = Brushes.Transparent, Margin = new Thickness(0, 0, 0, 8) };
            var close = Button("×");
            close.Width = 30;
            close.Padding = new Thickness(0);
            close.Margin = new Thickness(9, 0, 0, 0);
            string closeLabel = separateSettings ? "关闭设置" : "关闭实时字幕";
            close.ToolTip = closeLabel;
            AutomationProperties.SetName(close, closeLabel);
            close.Click += (_, _) => { if (separateSettings) DismissPanel(); else Close(); };
            DockPanel.SetDock(close, Dock.Right);
            DockPanel.SetDock(status, Dock.Right);
            DockPanel.SetDock(feedback, Dock.Right);
            feedback.Margin = new Thickness(0, 0, 8, 0);
            AutomationProperties.SetLiveSetting(feedback, AutomationLiveSetting.Polite);
            header.Children.Add(close);
            header.Children.Add(status);
            header.Children.Add(feedback);
            TextBlock title = Text("实时字幕", 22, "Gold");
            title.FontWeight = FontWeights.Bold;
            title.Background = Brushes.Transparent;
            title.Cursor = Cursors.SizeAll;
            title.MouseLeftButtonDown += (_, e) =>
            {
                trackingPanel = true;
                dragOrigin = title.PointToScreen(e.GetPosition(title));
                Window target = separateSettings ? panel : this;
                windowOrigin = new Point(target.Left, target.Top);
                title.CaptureMouse();
            };
            title.MouseMove += (_, e) =>
            {
                if (!trackingPanel) return;
                Vector offset = title.PointToScreen(e.GetPosition(title)) - dragOrigin;
                Window target = separateSettings ? panel : this;
                DpiScale dpi = VisualTreeHelper.GetDpi(target);
                target.Left = windowOrigin.X + offset.X / dpi.DpiScaleX;
                target.Top = windowOrigin.Y + offset.Y / dpi.DpiScaleY;
            };
            title.MouseLeftButtonUp += (_, _) => title.ReleaseMouseCapture();
            title.LostMouseCapture += (_, _) => { trackingPanel = false; };
            header.Children.Add(title);
            stack.Children.Add(header);

            var languageChoice = new StackPanel { Margin = new Thickness(0, 0, 14, 0) };
            var languageTitle = Text("优先语言", 15, "Mint");
            languageTitle.FontWeight = FontWeights.SemiBold;
            languageChoice.Children.Add(languageTitle);
            var languages = new UniformGrid { Columns = 6 };
            string[] labels = { "自动", "中文", "日语", "粤语", "英语", "韩语" };
            string[] values = { "auto", "zh", "ja", "yue", "en", "ko" };
            for (int i = 0; i < labels.Length; i++)
            {
                string language = values[i];
                var tab = new RadioButton
                {
                    Style = (Style)Resources["LanguageTab"], Content = labels[i], Height = 32, FontSize = 14,
                    GroupName = "recognition-language", IsChecked = i == 0,
                };
                tab.Checked += (_, _) =>
                {
                    recognitionLanguage = language;
                    connection?.SetLanguage(language);
                    if (connection != null && !demo) feedback.Text = "等待识别服务确认";
                    if (demo) QueueRender();
                };
                languages.Children.Add(tab);
            }
            languageChoice.Children.Add(new Border
            {
                Child = languages, Padding = new Thickness(3), CornerRadius = new CornerRadius(7),
                Background = Brush("Surface"), Margin = new Thickness(0, 3, 0, 0),
            });
            var primary = new Grid { Margin = new Thickness(0, 0, 0, 8) };
            primary.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(2, GridUnitType.Star) });
            primary.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
            primary.Children.Add(languageChoice);
            var fontSize = Range("字号", 12, 150, 1, settings.Size, "px", value => settings.Size = value, true);
            Grid.SetColumn(fontSize, 1);
            primary.Children.Add(fontSize);
            stack.Children.Add(primary);

            var font = Button("系统默认");
            font.ToolTip = "系统默认";
            font.Height = 26;
            font.HorizontalAlignment = HorizontalAlignment.Stretch;
            var fonts = new ContextMenu { Background = Brush("Surface"), Foreground = Brush("Text") };
            fonts.Items.Add(FontItem("系统默认", null, font));
            foreach (string family in Fonts.SystemFontFamilies.Select(item => item.Source).OrderBy(item => item, StringComparer.CurrentCultureIgnoreCase))
                fonts.Items.Add(FontItem(family, family, font));
            fonts.MaxHeight = 280;
            fonts.PlacementTarget = font;
            fonts.Placement = PlacementMode.Bottom;
            font.Click += (_, _) => fonts.IsOpen = true;
            fonts.Opened += (_, _) => { choosingFont = true; };
            fonts.Closed += (_, _) => { choosingFont = false; };
            var fontRow = new StackPanel { Margin = new Thickness(7, 1, 7, 1) };
            fontRow.Children.Add(Text("字体", 12, "Lilac"));
            fontRow.Children.Add(font);

            var ranges = new UniformGrid { Columns = 6, Margin = new Thickness(-7, 0, -7, 0) };
            ranges.Children.Add(fontRow);
            ranges.Children.Add(Range("截断时长", .5, 30, .1, settings.Hold, "s", value => { settings.Hold = value; Expire(); }));
            ranges.Children.Add(Range("描边", 0, 24, 1, settings.Outline, "px", value => settings.Outline = value));
            ranges.Children.Add(Range("投影", 0, 100, 1, settings.Shadow, "%", value => settings.Shadow = value));
            ranges.Children.Add(Range("投影模糊", 0, 16, 1, settings.ShadowBlur, "px", value => settings.ShadowBlur = value));
            ranges.Children.Add(Range("投影距离", 0, CaptionFrame.ShadowTravel, 1, settings.ShadowDistance, "px", value => settings.ShadowDistance = value));
            stack.Children.Add(ranges);

            var colors = new UniformGrid { Columns = hostInput ? 3 : 4, Margin = new Thickness(-7, 4, -7, 0) };
            colors.Children.Add(ColorSetting("文字颜色", settings.TextColor, color => settings.TextColor = color));
            colors.Children.Add(ColorSetting("描边颜色", settings.OutlineColor, color => settings.OutlineColor = color));
            if (!hostInput) colors.Children.Add(InputSetting());
            var translate = new StackPanel { Margin = new Thickness(7, 0, 7, 0) };
            translate.Children.Add(Text("翻译", 12, "Lilac"));
            translationSwitch = new CheckBox
            {
                Content = "实时翻译", Style = (Style)Resources["LanguageTab"],
                Height = 26, Margin = new Thickness(0, 4, 0, 0), IsEnabled = !demo && address.IsLoopback,
            };
            translationSwitch.Checked += (_, _) => EnableTranslation();
            translationSwitch.Unchecked += (_, _) => DisableTranslation();
            translate.Children.Add(translationSwitch);
            colors.Children.Add(translate);
            stack.Children.Add(colors);

            var copy = Button("复制网页源地址");
            copy.Background = Brush("Gold");
            copy.Foreground = System.Windows.Media.Brushes.Black;
            copy.FontWeight = FontWeights.SemiBold;
            copy.Click += (_, _) =>
            {
                try { Clipboard.SetText(server.SourceAddress(address)); feedback.Text = "已复制"; }
                catch (ExternalException) { feedback.Text = "无法写入剪贴板"; }
            };
            var apiHelp = Button("查看 API 文档");
            apiHelp.Click += (_, _) =>
            {
                try { Process.Start(new ProcessStartInfo(server.ApiDocumentationAddress(address)) { UseShellExecute = true }); }
                catch (Win32Exception) { feedback.Text = "无法打开浏览器"; }
            };
            var bottom = new DockPanel { Margin = new Thickness(0, 7, 0, 0), LastChildFill = false };
            DockPanel.SetDock(apiHelp, Dock.Left);
            DockPanel.SetDock(copy, Dock.Right);
            bottom.Children.Add(apiHelp);
            bottom.Children.Add(copy);
            stack.Children.Add(bottom);

            return new Border
            {
                Child = stack, CornerRadius = new CornerRadius(11), Padding = new Thickness(16, 9, 16, 9),
                BorderThickness = new Thickness(1), BorderBrush = new SolidColorBrush(Color.FromRgb(60, 60, 60)),
                Background = new SolidColorBrush(Color.FromRgb(24, 24, 24)),
            };
        }

        private UIElement InputSetting()
        {
            var row = new StackPanel { Margin = new Thickness(7, 0, 7, 0) };
            row.Children.Add(Text("输入设备", 12, "Lilac"));
            var button = Button("选择输入");
            button.Margin = new Thickness(0, 4, 0, 0);
            inputs.Background = Brush("Surface");
            inputs.Foreground = Brush("Text");
            inputs.PlacementTarget = button;
            inputs.Placement = PlacementMode.Bottom;
            inputs.MaxHeight = 280;
            inputs.Opened += (_, _) => { choosingFont = true; };
            inputs.Closed += (_, _) => { choosingFont = false; };
            button.Click += (_, _) =>
            {
                inputs.Items.Clear();
                inputs.Items.Add(new MenuItem { Header = status.Text == "已连接" ? "正在读取设备…" : "识别服务未连接", IsEnabled = false });
                inputs.IsOpen = true;
                if (status.Text == "已连接")
                {
                    connection?.RequestInputs();
                    var deadline = new DispatcherTimer { Interval = TimeSpan.FromSeconds(4) };
                    deadline.Tick += (_, _) =>
                    {
                        deadline.Stop();
                        if (inputs.IsOpen && inputs.Items.Count == 1 && ((MenuItem)inputs.Items[0]).Header as string == "正在读取设备…")
                            ((MenuItem)inputs.Items[0]).Header = "识别服务未返回设备";
                    };
                    deadline.Start();
                }
            };
            row.Children.Add(button);
            return row;
        }

        private void ShowInputs(CaptionMessage snapshot)
        {
            inputs.Items.Clear();
            if (snapshot.error != null) feedback.Text = "未能切换输入设备";
            if (!snapshot.selectable || snapshot.devices == null)
            {
                inputs.Items.Add(new MenuItem { Header = snapshot.error == null ? "由上游提供音频" : "无法读取输入设备", IsEnabled = false });
                return;
            }
            foreach (InputDevice device in snapshot.devices)
            {
                string name = device.name ?? "系统默认";
                var entry = new MenuItem { Header = name };
                if (device.name != null && device.name == snapshot.active) entry.FontWeight = FontWeights.SemiBold;
                entry.Click += (_, _) => { connection?.RequestInputs(device.id); };
                inputs.Items.Add(entry);
            }
            if (snapshot.error == null && snapshot.active != null)
            {
                var button = (Button)inputs.PlacementTarget;
                button.Content = snapshot.active;
                button.ToolTip = snapshot.active;
                if (feedback.Text == "未能切换输入设备") feedback.Text = "";
            }
        }

        private MenuItem FontItem(string title, string name, Button font)
        {
            var item = new MenuItem { Header = title };
            item.Click += (_, _) => { settings.Font = name; font.Content = title; font.ToolTip = title; QueueRender(); };
            return item;
        }

        private UIElement Range(string name, double minimum, double maximum, double step, double initial, string unit, Action<double> update, bool primary = false)
        {
            var range = new StackPanel { Margin = new Thickness(7, 1, 7, 1) };
            var row = new DockPanel();
            TextBlock label = Text(name, primary ? 15 : 12, "Lilac");
            if (primary) label.FontWeight = FontWeights.SemiBold;
            string Display(double value) => value.ToString("0.#", CultureInfo.InvariantCulture) + (unit == "%" ? "" : " ") + unit;
            TextBlock number = Text(Display(initial), primary ? 17 : 12, "Text");
            number.Width = primary ? 64 : 42;
            number.TextAlignment = TextAlignment.Right;
            DockPanel.SetDock(number, Dock.Right);
            row.Children.Add(number);
            row.Children.Add(label);
            var slider = new Slider
            {
                Minimum = minimum, Maximum = maximum, TickFrequency = step, SmallChange = step,
                LargeChange = step * 5, Value = initial, Style = (Style)Resources["PanelRange"],
            };
            if (primary) slider.Height = 39;
            AutomationProperties.SetName(slider, name);
            slider.ValueChanged += (_, e) => { number.Text = Display(e.NewValue); update(e.NewValue); QueueRender(); };
            range.Children.Add(row);
            range.Children.Add(slider);
            return range;
        }

        internal Size MeasureSettings()
        {
            var content = (UIElement)panel.Content;
            content.Measure(new Size(panel.Width, Double.PositiveInfinity));
            return content.DesiredSize;
        }

        private UIElement ColorSetting(string name, Color initial, Action<Color> update)
        {
            var row = new StackPanel { Margin = new Thickness(7, 0, 7, 0) };
            row.Children.Add(Text(name, 12, "Lilac"));
            var swatch = new Border
            {
                Width = 29, Height = 17, CornerRadius = new CornerRadius(3),
                BorderBrush = Brush("Muted"), BorderThickness = new Thickness(1),
                Background = new SolidColorBrush(initial), Margin = new Thickness(0, 0, 9, 0),
            };
            string Hex(Color value) => $"#{value.R:X2}{value.G:X2}{value.B:X2}";
            TextBlock hex = Text(Hex(initial), 12, "Text");
            var face = new StackPanel { Orientation = Orientation.Horizontal };
            face.Children.Add(swatch);
            face.Children.Add(hex);
            var button = Button("");
            button.Content = face;
            button.Margin = new Thickness(0, 4, 0, 0);
            AutomationProperties.SetName(button, name + " " + hex.Text);
            Color selected = initial;
            button.Click += (_, _) =>
            {
                using var dialog = new Forms.ColorDialog
                {
                    Color = System.Drawing.Color.FromArgb(selected.R, selected.G, selected.B),
                    AnyColor = true, FullOpen = true,
                };
                choosingColor = true;
                try
                {
                    if (dialog.ShowDialog(new ColorDialogOwner(new WindowInteropHelper(panel).Handle)) != Forms.DialogResult.OK) return;
                    selected = Color.FromRgb(dialog.Color.R, dialog.Color.G, dialog.Color.B);
                    swatch.Background = new SolidColorBrush(selected);
                    hex.Text = Hex(selected);
                    AutomationProperties.SetName(button, name + " " + hex.Text);
                    update(selected);
                    QueueRender();
                }
                finally { choosingColor = false; }
            };
            row.Children.Add(button);
            return row;
        }

        private void CheckHover()
        {
            if (WindowState == WindowState.Minimized || trackingPanel || choosingFont || choosingColor || Mouse.Captured != null) return;
            if (!GetCursorPos(out NativePoint screen)) return;
            Point point = PointFromScreen(new Point(screen.X, screen.Y));
            bool inside = point.X >= 0 && point.Y >= 0 && point.X < ActualWidth && point.Y < ActualHeight;
            IntPtr foreground = GetForegroundWindow();
            bool active = foreground != IntPtr.Zero && (foreground == new WindowInteropHelper(this).Handle || foreground == new WindowInteropHelper(panel).Handle);
            if (active && inside && !dismissed) ShowPanel();
            if (!inside) dismissed = false;
            if ((!active || !inside) && (!keyboardPanel || !panel.IsActive))
            {
                if (panel.IsVisible && !panel.IsMouseOver) panel.Hide();
            }
        }

        private void DismissPanel()
        {
            dismissed = true;
            keyboardPanel = false;
            panel.Hide();
        }

        private void PositionPanel()
        {
            if (separateSettings || panel == null || Double.IsNaN(Left) || Double.IsNaN(Top)) return;
            panel.Left = Left + (Width - panel.Width) / 2;
            panel.Top = Top + 10;
        }

        private void ShowPanel()
        {
            if (panel.IsVisible) return;
            PositionPanel();
            panel.Show();
        }

        private async Task InitializeCore()
        {
            IProgress<string> update = new Progress<string>(message =>
            {
                if (!shuttingDown) status.Text = preparingCore = message;
            });
            try
            {
                var child = await beginCore(update.Report, lifetime.Token);
                if (shuttingDown) TranslationRuntime.Stop(child);
                else
                {
                    localCore = child;
                    preparingCore = null;
                }
            }
            catch (OperationCanceledException) when (lifetime.IsCancellationRequested) { }
            catch (Exception error) when (error is IOException or Win32Exception or UnauthorizedAccessException)
            {
                status.Text = preparingCore = error.Message;
            }
        }

        private void EnableTranslation()
        {
            try
            {
                TranslationRuntime.EnsureModule();
                translationSession = CancellationTokenSource.CreateLinkedTokenSource(lifetime.Token);
                preparedLanguages.Clear();
                pendingTranslation.RemoveAll(task => task.IsCompleted);
                connection?.SetTranslation(true);
                feedback.Text = "准备翻译";
                PrepareTranslation(current?.lang);
            }
            catch (Exception error) when (error is IOException or UnauthorizedAccessException)
            {
                translationSwitch.IsChecked = false;
                feedback.Text = error.Message;
            }
        }

        private void DisableTranslation()
        {
            var previous = translationSession;
            translationSession = null;
            if (previous != null)
            {
                previous.Cancel();
                _ = Task.WhenAll(pendingTranslation).ContinueWith(_ => previous.Dispose(), TaskScheduler.Default);
            }
            connection?.SetTranslation(false);
            feedback.Text = "";
            QueueRender();
        }

        private void PrepareTranslation(string language)
        {
            var session = translationSession;
            if (session == null || !TranslationRuntime.Supports(language) || !preparedLanguages.Add(language)) return;
            feedback.Text = "正在准备翻译模型…";
            IProgress<string> progress = new Progress<string>(message =>
            {
                if (session == translationSession && message.Contains("块"))
                    feedback.Text = "正在下载翻译模型…";
            });
            async Task Run()
            {
                try
                {
                    await translation.Prepare(language, progress.Report, session.Token);
                    if (session == translationSession) feedback.Text = "翻译已就绪";
                }
                catch (OperationCanceledException) when (session.IsCancellationRequested) { }
                catch (Exception error) when (error is IOException or Win32Exception or UnauthorizedAccessException or System.Text.Json.JsonException)
                {
                    if (session == translationSession) feedback.Text = error.Message;
                }
            }
            pendingTranslation.Add(Run());
        }

        private void Connect()
        {
            int revision = ++connectionRevision;
            connection = new CaptionConnection(address, recognitionLanguage, nextStatus => Dispatcher.InvokeAsync(() =>
            {
                if (revision != connectionRevision) return;
                status.Text = preparingCore ?? (nextStatus == "等待连接" && localCore?.HasExited == true
                    ? "识别服务已退出，请检查模型与模块" : nextStatus);
                status.Foreground = Brush(nextStatus == "已连接" ? "Mint" : "Muted");
            }), nextCaption => Dispatcher.InvokeAsync(() =>
            {
                if (revision != connectionRevision) return;
                current = nextCaption;
                PrepareTranslation(current.lang);
                lastCaption = Stopwatch.GetTimestamp();
                Expire();
                QueueRender();
            }), applied => Dispatcher.InvokeAsync(() =>
            {
                if (revision == connectionRevision && applied == recognitionLanguage && feedback.Text == "等待识别服务确认")
                    feedback.Text = "优先语言已生效";
            }), snapshot => Dispatcher.InvokeAsync(() =>
            {
                if (revision == connectionRevision && !hostInput) ShowInputs(snapshot);
            }), snapshot => Dispatcher.InvokeAsync(() =>
            {
                if (revision != connectionRevision || translationSession == null) return;
                if (snapshot.error != null)
                {
                    translationSwitch.IsChecked = false;
                    feedback.Text = snapshot.error;
                }
            }));
        }

        private void Expire()
        {
            hideTimer.Stop();
            if (current == null) return;
            TimeSpan remaining = TimeSpan.FromSeconds(settings.Hold) - Stopwatch.GetElapsedTime(lastCaption);
            if (remaining <= TimeSpan.Zero) { current = null; QueueRender(); return; }
            hideTimer.Interval = remaining;
            hideTimer.Start();
        }

        private void QueueRender()
        {
            if (renderQueued) return;
            renderQueued = true;
            Dispatcher.InvokeAsync(() =>
            {
                renderQueued = false;
                string text = translationSession != null && !String.IsNullOrWhiteSpace(current?.translation?.text)
                    ? current.translation.text : current?.text ?? (demo ? DemoText(recognitionLanguage) : null);
                var frame = CaptionFrame.Draw(text, settings);
                caption.Source = frame;
                PlaceCaption();
                server.Publish(frame == null ? null : CaptionFrame.EncodePng(frame));
            }, DispatcherPriority.Render);
        }

        private void PlaceCaption()
        {
            if (!(caption.Source is BitmapSource frame)) return;
            double scale = Math.Min(1, Math.Min(ActualWidth * .92 / frame.PixelWidth, ActualHeight * .93 / frame.PixelHeight));
            caption.Width = Math.Round(frame.PixelWidth * scale);
            caption.Height = Math.Round(frame.PixelHeight * scale);
            caption.HorizontalAlignment = HorizontalAlignment.Center;
            caption.VerticalAlignment = VerticalAlignment.Bottom;
            caption.Margin = new Thickness(0, 0, 0, Math.Round(ActualHeight * .07) - Math.Round(CaptionFrame.ShadowTravel * scale));
        }

        private static string DemoText(string language)
        {
            switch (language)
            {
                case "ja": return "声に合わせて字幕が表示されます。";
                case "yue": return "字幕會跟住你把聲出現。";
                case "en": return "Live captions follow your voice.";
                case "ko": return "말하는 대로 자막이 표시됩니다.";
                default: return "声音所至，字幕即现。";
            }
        }
    }
}
