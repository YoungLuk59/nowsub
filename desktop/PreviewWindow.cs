using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using System.Text.Json;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Threading;
using Microsoft.Web.WebView2.Core;

namespace NowSub.Desktop
{
    internal sealed class PreviewWindow : Window
    {
        private static readonly string[] Languages = { "auto", "zh", "ja", "yue", "en", "ko" };
        private static readonly string[] StyleKeys =
            { "font", "size", "hold", "outline", "shadow", "blur", "distance", "textColor", "outlineColor" };
        private readonly Dictionary<string, JsonElement> snapshot = new();
        private readonly Dictionary<string, JsonElement> demoStyle = new();
        private readonly TranslationRuntime translation = new();
        private readonly List<Task> pendingTranslation = new();
        private readonly HashSet<string> preparedLanguages = new();
        private readonly CancellationTokenSource lifetime = new();
        private readonly DispatcherTimer hoverTimer;
        private readonly Uri address;
        private readonly bool demo;
        private readonly bool hostInput;
        private readonly bool separateSettings;
        private readonly Func<Action<string>, CancellationToken, Task<Process>> beginCore;
        private Task<CoreWebView2Environment> environment;
        private DesktopWeb captionWeb;
        private DesktopWeb settingsWeb;
        private Window settingsWindow;
        private CaptionConnection connection;
        private Process localCore;
        private CancellationTokenSource translationSession;
        private string recognitionLanguage = "auto";
        private string recognizedLanguage;
        private string preparingCore;
        private bool sessionStarted;
        private bool shuttingDown;
        private bool dismissed;

        [StructLayout(LayoutKind.Sequential)]
        private struct NativePoint { public int X; public int Y; }

        [DllImport("user32.dll")]
        [return: MarshalAs(UnmanagedType.Bool)]
        private static extern bool GetCursorPos(out NativePoint point);

        [DllImport("user32.dll")]
        private static extern IntPtr GetForegroundWindow();

        public PreviewWindow(Uri address, bool demo, bool hostInput = false,
            Func<Action<string>, CancellationToken, Task<Process>> beginCore = null, bool separateSettings = false)
        {
            this.address = address;
            this.demo = demo;
            this.hostInput = hostInput;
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

            Publish("desktop", new { type = "desktop", hostInput, demo });
            Publish("language", new { type = "language", lang = recognitionLanguage });
            Status(demo ? "演示" : "连接中");
            if (demo)
            {
                PublishDemoCaption();
                Publish("translation", new { type = "translation", enabled = false });
            }

            hoverTimer = new DispatcherTimer(DispatcherPriority.Input) { Interval = TimeSpan.FromMilliseconds(25) };
            hoverTimer.Tick += (_, _) => CheckHover();
            Loaded += async (_, _) =>
            {
                ShowCaptionWeb();
                await StartSession();
            };
            IsVisibleChanged += (_, _) =>
            {
                if (IsVisible)
                {
                    ShowCaptionWeb();
                    if (!separateSettings) hoverTimer.Start();
                }
                else
                {
                    hoverTimer.Stop();
                    captionWeb?.Dispose();
                    captionWeb = null;
                    Content = null;
                    if (!separateSettings) HideSettings();
                }
            };
            LocationChanged += (_, _) => PositionSettings();
            PreviewKeyDown += (_, args) =>
            {
                if (!separateSettings && (args.Key is Key.Tab or Key.Space))
                {
                    ShowSettings();
                    args.Handled = true;
                }
            };
            Closing += (_, args) =>
            {
                if (CloseToTray)
                {
                    args.Cancel = true;
                    _ = Dispatcher.InvokeAsync(() => { if (CloseToTray) Hide(); });
                }
                else shuttingDown = true;
            };
            Closed += (_, _) =>
            {
                shuttingDown = true;
                hoverTimer.Stop();
                lifetime.Cancel();
                translationSession?.Cancel();
                connection?.Dispose();
                captionWeb?.Dispose();
                settingsWindow?.Close();
                settingsWeb?.Dispose();
                TranslationRuntime.Stop(localCore);
                translation.StopOwned();
                _ = Task.WhenAll(pendingTranslation).ContinueWith(_ => translation.Dispose(), TaskScheduler.Default);
            };
        }

        internal bool CloseToTray { get; set; }

        internal void ShowCaption()
        {
            // WPF includes the thread name in the HWND class. OBS uses "Chrome" to
            // select Windows Graphics Capture for the transparent WebView2 surface.
            Thread thread = Thread.CurrentThread;
            string previousName = thread.Name;
            try
            {
                thread.Name = "NowSub.ChromeCaption";
                Show();
            }
            finally
            {
                thread.Name = previousName;
            }
        }

        internal async Task StartSession()
        {
            if (sessionStarted || shuttingDown) return;
            sessionStarted = true;
            if (!demo)
            {
                connection = new CaptionConnection(address, recognitionLanguage, status => Dispatcher.InvokeAsync(() =>
                {
                    if (!shuttingDown)
                        Status(preparingCore ?? (status == "等待连接" && localCore?.HasExited == true
                            ? "识别服务已退出，请检查模型与模块" : status));
                }), null, null, envelope: message => Dispatcher.InvokeAsync(() => Receive(message)));
                if (beginCore != null) await InitializeCore();
            }
        }

        private async Task InitializeCore()
        {
            IProgress<string> update = new Progress<string>(message =>
            {
                if (!shuttingDown) Status(preparingCore = message);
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
                if (!shuttingDown) Status(preparingCore = error.Message);
            }
        }

        private void ShowCaptionWeb()
        {
            if (captionWeb != null || shuttingDown || !IsVisible) return;
            captionWeb = CreateWeb("caption", true, this);
        }

        internal void ShowSettings()
        {
            if (ShowSettingsPanel()) settingsWindow.Activate();
        }

        private bool ShowSettingsPanel()
        {
            if (shuttingDown) return false;
            if (settingsWindow?.IsVisible == true) return true;
            dismissed = false;
            settingsWindow = new Window
            {
                Title = "实时字幕设置",
                Width = separateSettings ? 900 : 784,
                Height = 300,
                WindowStyle = WindowStyle.None,
                ResizeMode = ResizeMode.NoResize,
                Background = new SolidColorBrush(Color.FromRgb(24, 24, 24)),
                ShowInTaskbar = false,
                ShowActivated = separateSettings,
                WindowStartupLocation = separateSettings ? WindowStartupLocation.CenterScreen : WindowStartupLocation.Manual,
                Owner = !separateSettings && IsVisible ? this : null,
            };
            settingsWindow.Closing += (_, _) => dismissed = true;
            settingsWindow.Closed += (_, _) =>
            {
                settingsWeb?.Dispose();
                settingsWeb = null;
                settingsWindow = null;
            };
            var window = settingsWindow;
            settingsWeb = CreateWeb("settings", false, window);
            PositionSettings();
            window.Show();
            return true;
        }

        private DesktopWeb CreateWeb(string mode, bool transparent, Window window)
        {
            var web = new DesktopWeb(mode, transparent, (method, argument) => InvokeWeb(window, method, argument));
            web.Control.Loaded += async (_, _) =>
            {
                try
                {
                    environment ??= DesktopWeb.CreateEnvironment();
                    await web.Initialize(await environment);
                }
                catch (Exception error) when (error is InvalidOperationException or COMException or IOException
                    or WebView2RuntimeNotFoundException or NotSupportedException or UnauthorizedAccessException)
                {
                    if (window.IsVisible && window.Content == web.Control)
                    {
                        window.Content = null;
                        MessageBox.Show(window, "无法打开实时字幕界面，请检查 Microsoft Edge WebView2 运行时。\n" + error.Message,
                            "NowSub", MessageBoxButton.OK, MessageBoxImage.Error);
                    }
                }
            };
            window.Content = web.Control;
            return web;
        }

        private void CheckHover()
        {
            if (!IsVisible || WindowState == WindowState.Minimized || !GetCursorPos(out var screen)) return;
            Point point = PointFromScreen(new Point(screen.X, screen.Y));
            bool inside = point.X >= 0 && point.Y >= 0 && point.X < ActualWidth && point.Y < ActualHeight;
            IntPtr foreground = GetForegroundWindow();
            bool active = foreground == new WindowInteropHelper(this).Handle || settingsWindow?.IsActive == true;
            if (active && inside && !dismissed) ShowSettingsPanel();
            if (!inside)
            {
                if (settingsWindow?.IsActive != true && settingsWindow?.IsMouseOver != true) HideSettings();
                dismissed = false;
            }
        }

        private void HideSettings() => settingsWindow?.Close();

        private void PositionSettings()
        {
            if (!separateSettings && settingsWindow != null && !Double.IsNaN(Left) && !Double.IsNaN(Top))
            {
                settingsWindow.Left = Left + (Width - settingsWindow.Width) / 2;
                settingsWindow.Top = Top + 10;
            }
        }

        private void Receive(JsonElement message)
        {
            if (shuttingDown || !message.TryGetProperty("type", out var value)) return;
            string type = value.GetString();
            if (type is not ("style" or "caption" or "language" or "inputs" or "translation")) return;
            if (type == "caption")
            {
                if (message.TryGetProperty("channel", out var channel) && channel.GetString() != "speech") return;
                if (message.TryGetProperty("data", out var data) && data.ValueKind == JsonValueKind.Object &&
                    data.TryGetProperty("lang", out var lang) && lang.ValueKind == JsonValueKind.String)
                {
                    recognizedLanguage = lang.GetString();
                    PrepareTranslation(recognizedLanguage);
                }
            }
            if (type == "translation" && message.TryGetProperty("error", out var error) && error.ValueKind == JsonValueKind.String)
            {
                SetTranslation(false);
                Status(error.GetString());
            }
            Publish(type, message);
        }

        private void Publish(string type, object payload) => Publish(type, JsonSerializer.SerializeToElement(payload));

        private void Publish(string type, JsonElement payload)
        {
            snapshot[type] = payload;
            captionWeb?.Publish(payload);
            settingsWeb?.Publish(payload);
        }

        private void Status(string text) => Publish("status", new { type = "status", data = text });

        private object InvokeWeb(Window window, string method, JsonElement argument)
        {
            // 本地页也只能通过这一组固定命令与宿主通信。
            switch (method)
            {
                case "getState":
                    string[] order = { "desktop", "status", "style", "language", "inputs", "translation", "caption" };
                    return order.Where(snapshot.ContainsKey).Select(key => snapshot[key]).ToArray();
                case "getFonts":
                    return Fonts.SystemFontFamilies.Select(item => item.Source).Distinct()
                        .OrderBy(name => name, StringComparer.CurrentCultureIgnoreCase).ToArray();
                case "setStyle":
                    if (argument.ValueKind != JsonValueKind.Object ||
                        argument.EnumerateObject().Any(item => !StyleKeys.Contains(item.Name)))
                        throw new ArgumentException("无效的字幕样式。");
                    if (demo)
                    {
                        foreach (var item in argument.EnumerateObject()) demoStyle[item.Name] = item.Value.Clone();
                        Publish("style", new { type = "style", data = demoStyle });
                    }
                    else connection?.SetStyle(argument);
                    break;
                case "setLanguage":
                    string language = argument.ValueKind == JsonValueKind.String ? argument.GetString() : null;
                    if (!Languages.Contains(language)) throw new ArgumentException("无效的优先语言。");
                    recognitionLanguage = language;
                    connection?.SetLanguage(language);
                    if (demo)
                    {
                        Publish("language", new { type = "language", lang = recognitionLanguage });
                        PublishDemoCaption();
                    }
                    break;
                case "getInputs":
                    if (!hostInput) connection?.RequestInputs();
                    break;
                case "setInput":
                    if (hostInput || argument.ValueKind != JsonValueKind.String || argument.GetString().Length > 512)
                        throw new ArgumentException("无法选择此输入。");
                    connection?.RequestInputs(argument.GetString());
                    break;
                case "setTranslation":
                    if (argument.ValueKind is not (JsonValueKind.True or JsonValueKind.False))
                        throw new ArgumentException("无效的翻译状态。");
                    SetTranslation(argument.GetBoolean());
                    break;
                case "copySource":
                    Clipboard.SetText(DesktopWeb.PublicAddress(address));
                    break;
                case "openApiDocs":
                    Process.Start(new ProcessStartInfo(DesktopWeb.PublicAddress(address, docs: true)) { UseShellExecute = true });
                    break;
                case "hideWindow":
                    _ = Dispatcher.InvokeAsync(() => { if (window == this && CloseToTray) Hide(); else window.Close(); });
                    break;
                case "showSettings":
                    _ = Dispatcher.InvokeAsync(ShowSettings);
                    break;
                case "moveWindow":
                    _ = Dispatcher.InvokeAsync(() =>
                    {
                        if (window.IsVisible && Mouse.LeftButton == MouseButtonState.Pressed)
                            window.DragMove();
                    });
                    break;
                default:
                    throw new ArgumentException("不支持的窗口命令。");
            }
            return null;
        }

        private void PublishDemoCaption() => Publish("caption", new
        {
            type = "caption", channel = "speech", data = new
            {
                text = recognitionLanguage switch
                {
                    "en" => "NowSub • Live captions",
                    "ja" => "ただいま、字幕を表示しています。",
                    "ko" => "지금 실시간 자막을 표시하고 있습니다.",
                    "yue" => "聲音到咗，字幕就嚟。",
                    _ => "声音所至，字幕即现。",
                },
                lang = recognitionLanguage, final = true, demo = true,
            }
        });

        private void SetTranslation(bool enabled)
        {
            if (!enabled)
            {
                var previous = translationSession;
                translationSession = null;
                if (previous != null)
                {
                    previous.Cancel();
                    _ = Task.WhenAll(pendingTranslation).ContinueWith(_ => previous.Dispose(), TaskScheduler.Default);
                }
                connection?.SetTranslation(false);
                return;
            }
            if (demo || !address.IsLoopback) throw new InvalidOperationException("当前连接不支持本机翻译。");
            if (translationSession != null) return;
            TranslationRuntime.EnsureModule();
            translationSession = CancellationTokenSource.CreateLinkedTokenSource(lifetime.Token);
            preparedLanguages.Clear();
            pendingTranslation.RemoveAll(task => task.IsCompleted);
            connection?.SetTranslation(true);
            PrepareTranslation(null, prepareJapaneseModels: true);
            PrepareTranslation(recognizedLanguage);
        }

        // 命令行自检使用与设置页开关相同的宿主命令，无需显示窗口。
        internal async Task CheckTranslationDownload()
        {
            InvokeWeb(this, "setTranslation", JsonSerializer.SerializeToElement(true));
            await Task.WhenAll(pendingTranslation);
            string status = snapshot["status"].GetProperty("data").GetString();
            if (status != "中日翻译模型已就绪") throw new InvalidOperationException(status);
        }

        private void PrepareTranslation(string language, bool prepareJapaneseModels = false)
        {
            var session = translationSession;
            if (session == null || (!prepareJapaneseModels &&
                (!TranslationRuntime.Supports(language) || !preparedLanguages.Add(language)))) return;
            Status("正在准备翻译模型…");
            IProgress<string> progress = new Progress<string>(message =>
            {
                if (session != translationSession) return;
                if (message == "正在准备粤语翻译引擎…") Status(message);
                else if (message.Contains("块", StringComparison.Ordinal)) Status("正在下载翻译模型…");
            });
            async Task Run()
            {
                try
                {
                    if (prepareJapaneseModels)
                        await translation.PrepareJapaneseModels(progress.Report, session.Token);
                    else
                        await translation.Prepare(language, progress.Report, session.Token);
                    if (session == translationSession)
                        Status(prepareJapaneseModels ? "中日翻译模型已就绪" : "翻译已就绪");
                }
                catch (OperationCanceledException) when (session.IsCancellationRequested) { }
                catch (Exception error) when (error is IOException or Win32Exception or UnauthorizedAccessException or JsonException)
                {
                    if (session == translationSession)
                    {
                        if (!prepareJapaneseModels) preparedLanguages.Remove(language);
                        Status(error.Message);
                    }
                }
            }
            pendingTranslation.Add(Run());
        }
    }
}
