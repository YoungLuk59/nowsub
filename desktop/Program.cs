using System;
using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Net;
using System.Net.Http;
using System.Net.Sockets;
using System.Net.WebSockets;
using System.Reflection;
using System.Text;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Markup;
using System.Windows.Media;
using System.Windows.Media.Imaging;

namespace NowSub.Desktop
{
    internal static class Program
    {
        [STAThread]
        public static int Main(string[] args)
        {
            if (args.Contains("--download-models")) return DownloadModels(args);
            if (args.Length == 2 && args[0] == "--self-test")
            {
                try
                {
                    CheckFrames();
                    CheckTheme();
                    CheckPanelLayout();
                    CheckStatePaths();
                    using (var trayIcon = DesktopTray.LoadIcon())
                        if (trayIcon.Width != 16 || trayIcon.Height != 16)
                            throw new InvalidOperationException("Incorrect tray icon size.");
                    CheckSource().GetAwaiter().GetResult();
                    CheckConnection().GetAwaiter().GetResult();
                    File.WriteAllText(args[1], "原生控件模板、字幕渲染、PNG Alpha、官网网页源及识别语言 WebSocket 验证通过。");
                    return 0;
                }
                catch (Exception error)
                {
                    File.WriteAllText(args[1], error.ToString());
                    return 1;
                }
            }

            try
            {
                int wsOption = Array.IndexOf(args, "--ws");
                string apiPortText = ReadOption(args, "--api-port");
                if (apiPortText != null && (!UInt16.TryParse(apiPortText, out ushort requestedPort) || requestedPort == 0))
                    throw new ArgumentException("请在 --api-port 后填写有效的端口。");
                string endpoint = wsOption < 0 ? $"ws://127.0.0.1:{apiPortText ?? "45261"}/v1/captions" : args.Skip(wsOption + 1).FirstOrDefault();
                if (!Uri.TryCreate(endpoint, UriKind.Absolute, out Uri api) || (api.Scheme != "ws" && api.Scheme != "wss")
                    || String.IsNullOrEmpty(api.Host) || api.Port < 1 || api.UserInfo.Length != 0 || api.Fragment.Length != 0)
                {
                    ShowError("请在 --ws 后填写有效的 WebSocket 地址。");
                    return 1;
                }
                int sourceOption = Array.IndexOf(args, "--source-port");
                ushort sourcePort = 45262;
                if (sourceOption >= 0 && (!UInt16.TryParse(args.Skip(sourceOption + 1).FirstOrDefault(), out sourcePort) || sourcePort == 0))
                {
                    ShowError("请在 --source-port 后填写有效的端口。");
                    return 1;
                }
                bool demo = args.Contains("--demo");
                using var server = new SourceServer(sourcePort, SourceServer.LoadToken());
                string pcm = ReadOption(args, "--pcm-shared");
                Func<Action<string>, CancellationToken, Task<Process>> worker = wsOption < 0 && !demo
                    ? (report, stop) => StartLocalCore(api.Port, pcm, report, stop) : null;
                var app = new Application();
                bool hostInput = args.Contains("--host-input");
                bool standalone = !demo && !hostInput;
                var preview = new PreviewWindow(server, api, demo, hostInput, worker, standalone);
                if (!standalone) return app.Run(preview);

                app.MainWindow = preview;
                app.ShutdownMode = ShutdownMode.OnExplicitShutdown;
                app.Startup += async (_, _) => await preview.StartSession();
                using var tray = new DesktopTray(app, preview);
                return app.Run();
            }
            catch (HttpListenerException error)
            {
                ShowError("无法启动字幕网页源。\n" + error.Message);
                return 1;
            }
            catch (FileNotFoundException error)
            {
                ShowError(error.Message);
                return 1;
            }
            catch (Win32Exception error)
            {
                ShowError("无法启动 NowSub 识别服务。\n" + error.Message);
                return 1;
            }
            catch (Exception error) when (error is ArgumentException or IOException or UnauthorizedAccessException)
            {
                ShowError(error.Message);
                return 1;
            }
        }

        private static string ReadOption(string[] args, string name)
        {
            int index = Array.IndexOf(args, name);
            if (index < 0) return null;
            if (index + 1 == args.Length || args[index + 1].StartsWith("--", StringComparison.Ordinal))
                throw new ArgumentException($"{name} 缺少参数。");
            return args[index + 1];
        }

        private static int DownloadModels(string[] args)
        {
            string ReadOption(string name, string fallback)
            {
                int index = Array.IndexOf(args, name);
                if (index < 0) return fallback;
                if (index + 1 == args.Length || args[index + 1].StartsWith("--", StringComparison.Ordinal))
                    throw new ArgumentException($"{name} 需要文件路径。");
                return Path.GetFullPath(args[index + 1]);
            }

            TextWriter log = null;
            try
            {
                string models = ReadOption("--models-dir", AppPaths.Models);
                string path = ReadOption("--download-log", Path.Combine(models, "model-download.log"));
                Directory.CreateDirectory(Path.GetDirectoryName(path));
                log = TextWriter.Synchronized(new StreamWriter(path, append: true) { AutoFlush = true });
                log.WriteLine($"{DateTimeOffset.Now:O} 开始准备本地模型");
                ModelDownload.Run(models, log.WriteLine, CancellationToken.None).GetAwaiter().GetResult();
                log.WriteLine("本地模型已就绪。");
                return 0;
            }
            catch (Exception error)
            {
                if (log != null) log.WriteLine(error.Message);
                else ShowError(error.Message);
                return 1;
            }
            finally { log?.Dispose(); }
        }

        private static void ShowError(string message) =>
            MessageBox.Show(message, "NowSub 实时字幕", MessageBoxButton.OK, MessageBoxImage.Error);

        private static async Task<Process> StartLocalCore(int port, string pcm, Action<string> report, CancellationToken stop)
        {
            string directory = AppPaths.Runtime;
            string program = Path.Combine(directory, "nowsub-core.exe");
            if (!File.Exists(program))
                throw new FileNotFoundException("找不到 nowsub-core.exe，请从完整的 NowSub 运行目录启动。", program);
            string models = AppPaths.Models;
            if (!ModelDownload.Present(models))
            {
                report("正在准备识别模型…");
                await ModelDownload.Run(models, _ => report("正在下载识别模型…"), stop);
            }
            stop.ThrowIfCancellationRequested();
            var info = new ProcessStartInfo(program)
            {
                WorkingDirectory = directory,
                UseShellExecute = false,
                CreateNoWindow = true,
            };
            string[] arguments = { "--live-language", "--num-threads", "1", "--port", port.ToString(),
                "--model", Path.Combine(models, "sense-voice", "model.int8.onnx"),
                "--tokens", Path.Combine(models, "sense-voice", "tokens.txt"),
                "--vad-model", Path.Combine(models, "silero_vad.onnx") };
            foreach (string argument in arguments) info.ArgumentList.Add(argument);
            if (pcm != null)
            {
                info.ArgumentList.Add("--pcm-shared");
                info.ArgumentList.Add(pcm);
            }
            info.Environment["NOWSUB_STATE_DIR"] = AppPaths.State;
            return Process.Start(info);
        }

        private static void CheckFrames()
        {
            const string line = "声音所至，字幕即现。";
            var settings = new CaptionSettings();
            RenderTargetBitmap preview = CaptionFrame.Draw(line, settings);
            byte[] png = CaptionFrame.EncodePng(preview);

            CheckAlpha(preview, png, Colors.White, Colors.Black);
            settings.TextColor = Color.FromRgb(250, 201, 80);
            settings.OutlineColor = Color.FromRgb(30, 64, 120);
            var coloured = CaptionFrame.Draw(line, settings);
            CheckAlpha(coloured, CaptionFrame.EncodePng(coloured), settings.TextColor, settings.OutlineColor);

            settings.TextColor = Colors.White;
            settings.OutlineColor = Colors.Black;
            settings.ShadowDistance = CaptionFrame.ShadowTravel;
            RenderTargetBitmap distantShadow = CaptionFrame.Draw(line, settings);
            if (distantShadow.PixelWidth != preview.PixelWidth || distantShadow.PixelHeight != preview.PixelHeight
                || png.SequenceEqual(CaptionFrame.EncodePng(distantShadow)))
                throw new InvalidOperationException("Shadow distance moved the caption frame or failed to change the shadow.");
            settings.Outline = 1;
            if (png.SequenceEqual(CaptionFrame.EncodePng(CaptionFrame.Draw(line, settings))))
                throw new InvalidOperationException("The outline setting did not change the frame.");
            settings.Size = 80;
            if (CaptionFrame.Draw(line, settings).Height <= preview.Height)
                throw new InvalidOperationException("The font size setting did not change the frame dimensions.");

            settings.Shadow = 0;
            settings.Size = 50;
            settings.Outline = 8;
            if (png.SequenceEqual(CaptionFrame.EncodePng(CaptionFrame.Draw(line, settings))))
                throw new InvalidOperationException("The shadow setting did not change the frame.");
        }

        private static void CheckAlpha(RenderTargetBitmap preview, byte[] png, Color fill, Color stroke)
        {
            using var stream = new MemoryStream(png);
            BitmapFrame decoded = BitmapFrame.Create(stream);
            var straight = new FormatConvertedBitmap(decoded, PixelFormats.Bgra32, null, 0);
            byte[] pixels = new byte[straight.PixelWidth * straight.PixelHeight * 4];
            straight.CopyPixels(pixels, straight.PixelWidth * 4, 0);
            bool clear = false;
            bool semi = false;
            bool opaqueFill = false;
            bool opaqueStroke = false;
            for (int i = 0; i < pixels.Length; i += 4)
            {
                int alpha = pixels[i + 3];
                clear |= alpha == 0;
                opaqueFill |= alpha == 255 && pixels[i] == fill.B && pixels[i + 1] == fill.G && pixels[i + 2] == fill.R;
                opaqueStroke |= alpha == 255 && pixels[i] == stroke.B && pixels[i + 1] == stroke.G && pixels[i + 2] == stroke.R;
                semi |= alpha > 0 && alpha < 255;
            }
            if (!clear || !semi || !opaqueFill || !opaqueStroke) throw new InvalidOperationException("Missing transparent, antialiased, text or outline pixels.");

            var premultiplied = new FormatConvertedBitmap(decoded, PixelFormats.Pbgra32, null, 0);
            var original = new byte[pixels.Length];
            var roundTrip = new byte[pixels.Length];
            preview.CopyPixels(original, preview.PixelWidth * 4, 0);
            premultiplied.CopyPixels(roundTrip, preview.PixelWidth * 4, 0);
            for (int i = 0; i < original.Length; i++)
            {
                int difference = Math.Abs(original[i] - roundTrip[i]);
                if (difference > (i % 4 == 3 ? 0 : 1)) throw new InvalidOperationException("The canvas frame differs from the native pixel encoding.");
            }

        }

        private static void CheckTheme()
        {
            using Stream theme = Assembly.GetExecutingAssembly().GetManifestResourceStream("SubtitleTheme");
            var styles = (ResourceDictionary)XamlReader.Load(theme);
            var slider = new Slider { Style = (Style)styles["PanelRange"], Minimum = 12, Maximum = 150, Value = 50 };
            var button = new Button { Style = (Style)styles["PanelButton"] };
            slider.ApplyTemplate();
            button.ApplyTemplate();
            slider.Measure(new Size(240, 36));
            slider.Arrange(new Rect(0, 0, 240, 36));
            if (!(slider.Template.FindName("PART_Track", slider) is Track track) || track.Value != 50 || track.Minimum != 12)
                throw new InvalidOperationException("The native range theme did not bind its track to the Slider.");
            if (!(button.Template.FindName("Face", button) is Border))
                throw new InvalidOperationException("The panel action did not load its theme.");
        }

        private static int FreePort()
        {
            using var reservation = new TcpListener(IPAddress.Loopback, 0);
            reservation.Start();
            return ((IPEndPoint)reservation.LocalEndpoint).Port;
        }

        private static void CheckPanelLayout()
        {
            using var server = new SourceServer(FreePort());
            var preview = new PreviewWindow(server, new Uri("ws://127.0.0.1:45261/v1/captions"), true);
            Size settings = preview.MeasureSettings();
            if (preview.Width != 900 || preview.Height != 300 || settings.Width > preview.Width || settings.Height + 10 > preview.Height)
                throw new InvalidOperationException("Settings do not fit the 900 × 300 preview: " + settings);
        }

        private static void CheckStatePaths()
        {
            string runtime = Path.Combine(Path.GetTempPath(), "portable");
            string user = Path.Combine(Path.GetTempPath(), "user-state");
            if (AppPaths.StateFor(Path.Combine(runtime, "nowsub.exe"), runtime, user) != Path.Combine(user, "NowSub") ||
                AppPaths.StateFor(Path.Combine(runtime, "NowSub-v0.1.2-portable.exe"), runtime, user) != Path.Combine(runtime, "nowsub-data"))
                throw new InvalidOperationException("Incorrect installed or portable state directory.");
        }

        private static async Task CheckSource()
        {
            int port = FreePort();
            using var server = new SourceServer(port);
            using var client = new HttpClient { BaseAddress = new Uri(server.Address) };
            using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(8));
            using var ready = new HttpRequestMessage(HttpMethod.Options, "ready");
            ready.Headers.Add("Origin", SourceServer.OfficialOrigin);
            using HttpResponseMessage response = await client.SendAsync(ready, timeout.Token);
            if (response.StatusCode != HttpStatusCode.NoContent || response.Headers.GetValues("Access-Control-Allow-Origin").Single() != SourceServer.OfficialOrigin)
                throw new InvalidOperationException("Missing official-origin loopback permission response.");

            var api = new Uri("ws://127.0.0.1:24680/speech?secret=local-only");
            string query = "?api=" + Uri.EscapeDataString("ws://127.0.0.1:24680/speech") + "&apiPort=24680&port=" + port;
            var address = new Uri(server.SourceAddress(api));
            var help = new Uri(server.ApiDocumentationAddress(api));
            if (address.GetLeftPart(UriPartial.Path) != SourceServer.OfficialOrigin + "/source/subtitle/" || address.Query != query
                || help.GetLeftPart(UriPartial.Path) != SourceServer.OfficialOrigin + "/source/subtitle/help/" || help.Query != query || help.Fragment.Length != 0)
                throw new InvalidOperationException("Incorrect subtitle browser-source URL.");
            var frames = new Uri("ws://127.0.0.1:" + port + "/frames?" + address.Fragment.Substring(1));
            await CheckRejectedSource(frames, "https://example.org", timeout.Token);
            await CheckRejectedSource(new Uri("ws://127.0.0.1:" + port + "/frames?token=wrong"), SourceServer.OfficialOrigin, timeout.Token);

            server.Publish(new byte[] { 0, 25, 255 });
            using var source = new ClientWebSocket();
            source.Options.SetRequestHeader("Origin", SourceServer.OfficialOrigin);
            await source.ConnectAsync(frames, timeout.Token);
            await CheckSourceFrame(source, new byte[] { 0, 25, 255 }, timeout.Token);
            server.Publish(new byte[] { 128 });
            await CheckSourceFrame(source, new byte[] { 128 }, timeout.Token);
            server.Publish(null);
            await CheckSourceFrame(source, Array.Empty<byte>(), timeout.Token);
        }

        private static async Task CheckRejectedSource(Uri frames, string origin, CancellationToken stop)
        {
            using var source = new ClientWebSocket();
            source.Options.SetRequestHeader("Origin", origin);
            try { await source.ConnectAsync(frames, stop); }
            catch (WebSocketException) { return; }
            throw new InvalidOperationException("Unauthorized subtitle source connected.");
        }

        private static async Task CheckSourceFrame(WebSocket socket, byte[] expected, CancellationToken stop)
        {
            var bytes = new byte[32];
            WebSocketReceiveResult frame = await socket.ReceiveAsync(new ArraySegment<byte>(bytes), stop);
            if (frame.MessageType != WebSocketMessageType.Binary || !frame.EndOfMessage || !bytes.AsSpan(0, frame.Count).SequenceEqual(expected))
                throw new InvalidOperationException("Incorrect subtitle browser-source frame.");
        }

        private static async Task CheckConnection()
        {
            int port = FreePort();
            using var listener = new HttpListener();
            listener.Prefixes.Add("http://127.0.0.1:" + port + "/");
            listener.Start();
            using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(8));
            var received = new TaskCompletionSource<CaptionData>(TaskCreationOptions.RunContinuationsAsynchronously);
            var applied = new TaskCompletionSource<string>(TaskCreationOptions.RunContinuationsAsynchronously);
            var devices = new TaskCompletionSource<CaptionMessage>(TaskCreationOptions.RunContinuationsAsynchronously);
            using var connection = new CaptionConnection(new Uri("ws://127.0.0.1:" + port + "/"), "auto",
                _ => { }, data => received.TrySetResult(data), language => applied.TrySetResult(language), inputs => devices.TrySetResult(inputs));
            connection.RequestInputs("1:0");
            connection.RequestInputs();
            HttpListenerContext context = await listener.GetContextAsync().WaitAsync(timeout.Token);
            var upgraded = await context.AcceptWebSocketAsync(null).WaitAsync(timeout.Token);
            using WebSocket socket = upgraded.WebSocket;
            await CheckLanguageRequest(socket, "auto", timeout.Token);
            await CheckRequest(socket, "{\"type\":\"set_input\",\"id\":\"1:0\"}", timeout.Token);
            connection.SetLanguage("ja");
            await CheckLanguageRequest(socket, "ja", timeout.Token);
            byte[] ack = Encoding.UTF8.GetBytes("{\"type\":\"language\",\"lang\":\"ja\"}");
            await socket.SendAsync(new ArraySegment<byte>(ack), WebSocketMessageType.Text, true, timeout.Token);
            if (await applied.Task.WaitAsync(timeout.Token) != "ja")
                throw new InvalidOperationException("The recognition service did not confirm Japanese.");
            connection.RequestInputs();
            await CheckRequest(socket, "{\"type\":\"get_inputs\",\"id\":null}", timeout.Token);
            byte[] inputs = Encoding.UTF8.GetBytes("{\"type\":\"inputs\",\"selectable\":true,\"devices\":[{\"id\":\"1:0\",\"name\":\"Test mic\"}],\"active\":\"Test mic\"}");
            await socket.SendAsync(new ArraySegment<byte>(inputs), WebSocketMessageType.Text, true, timeout.Token);
            if ((await devices.Task.WaitAsync(timeout.Token)).devices.Single().name != "Test mic")
                throw new InvalidOperationException("The input device list was not received.");
            string payload = "{\"type\":\"caption\",\"channel\":\"speech\",\"data\":{\"text\":\"字幕测试\",\"lang\":\"zh\"}}";
            byte[] data = Encoding.UTF8.GetBytes(payload);
            await socket.SendAsync(new ArraySegment<byte>(data, 0, 35), WebSocketMessageType.Text, false, timeout.Token);
            await socket.SendAsync(new ArraySegment<byte>(data, 35, data.Length - 35), WebSocketMessageType.Text, true, timeout.Token);
            CaptionData result = await received.Task.WaitAsync(timeout.Token);
            if (result.text != "字幕测试" || result.lang != "zh") throw new InvalidOperationException("The WebSocket caption was decoded incorrectly.");
        }

        private static Task CheckLanguageRequest(WebSocket socket, string language, CancellationToken stop) =>
            CheckRequest(socket, "{\"type\":\"set_language\",\"lang\":\"" + language + "\"}", stop);

        private static async Task CheckRequest(WebSocket socket, string expected, CancellationToken stop)
        {
            var buffer = new byte[256];
            WebSocketReceiveResult received = await socket.ReceiveAsync(new ArraySegment<byte>(buffer), stop);
            if (!received.EndOfMessage || received.MessageType != WebSocketMessageType.Text
                || Encoding.UTF8.GetString(buffer, 0, received.Count) != expected)
                throw new InvalidOperationException("The control request was not sent to SenseVoice.");
        }
    }
}
