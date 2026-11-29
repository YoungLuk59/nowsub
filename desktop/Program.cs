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
using System.Text.Json;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;

namespace NowSub.Desktop
{
    internal static class Program
    {
        [STAThread]
        public static int Main(string[] args)
        {
            if (args.Contains("--download-models")) return DownloadModels(args);
            if (args.Length == 2 && args[0] == "--self-test-translation")
                return CheckTranslationDownload(args[1]);
            if (args.Length == 2 && args[0] == "--self-test")
            {
                try
                {
                    // 合成控件在第一次显示时才加载 Windows SDK 投影。
                    var projection = typeof(Microsoft.Web.WebView2.Wpf.WebView2CompositionControl).Assembly
                        .GetReferencedAssemblies().Single(name => name.Name == "Microsoft.Windows.SDK.NET");
                    Assembly.Load(projection);
                    CheckWebAssets();
                    CheckStatePaths();
                    using (var trayIcon = DesktopTray.LoadIcon())
                        if (trayIcon.Width != 16 || trayIcon.Height != 16)
                            throw new InvalidOperationException("Incorrect tray icon size.");
                    CheckConnection().GetAwaiter().GetResult();
                    File.WriteAllText(args[1], "WebView2 页面资源、像素托盘图标、官网网页源地址和 WebSocket 转发验证通过。");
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
                bool demo = args.Contains("--demo");
                string pcm = ReadOption(args, "--pcm-shared");
                Func<Action<string>, CancellationToken, Task<Process>> worker = wsOption < 0 && !demo
                    ? (report, stop) => StartLocalCore(api.Port, pcm, report, stop) : null;
                var app = new Application();
                bool hostInput = args.Contains("--host-input");
                bool standalone = !demo && !hostInput;
                var preview = new PreviewWindow(api, demo, hostInput, worker, standalone);
                app.MainWindow = preview;
                if (!standalone)
                {
                    app.Startup += (_, _) => preview.ShowCaption();
                    return app.Run();
                }

                app.ShutdownMode = ShutdownMode.OnExplicitShutdown;
                app.Startup += async (_, _) => await preview.StartSession();
                using var tray = new DesktopTray(app, preview);
                return app.Run();
            }
            catch (HttpListenerException error)
            {
                ShowError("无法初始化 NowSub。\n" + error.Message);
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

        private static int CheckTranslationDownload(string log)
        {
            var app = new Application { ShutdownMode = ShutdownMode.OnExplicitShutdown };
            app.Startup += async (_, _) =>
            {
                int status = 1;
                try
                {
                    var preview = new PreviewWindow(new Uri("ws://127.0.0.1:45261/v1/captions"), false);
                    await preview.CheckTranslationDownload();
                    File.WriteAllText(log, "中日双向模型下载与校验通过。");
                    status = 0;
                }
                catch (Exception error) { File.WriteAllText(log, error.ToString()); }
                finally { app.Shutdown(status); }
            };
            return app.Run();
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

        private static void CheckWebAssets()
        {
            using var html = DesktopWeb.OpenAsset("/index.html");
            if (html == null || DesktopWeb.OpenAsset("/../index.html") != null)
                throw new InvalidOperationException("Incorrect bundled WebView2 resources.");
            var api = new Uri("ws://127.0.0.1:45261/v1/captions?secret=local-only");
            const string query = "?api=ws%3A%2F%2F127.0.0.1%3A45261%2Fv1%2Fcaptions&port=45261";
            if (DesktopWeb.PublicAddress(api) != DesktopWeb.SourceOrigin + "/" + query ||
                DesktopWeb.PublicAddress(api, docs: true) != DesktopWeb.SourceOrigin + "/api.html" + query)
                throw new InvalidOperationException("Incorrect subtitle website links.");
        }

        private static int FreePort()
        {
            using var reservation = new TcpListener(IPAddress.Loopback, 0);
            reservation.Start();
            return ((IPEndPoint)reservation.LocalEndpoint).Port;
        }

        private static void CheckStatePaths()
        {
            string runtime = Path.Combine(Path.GetTempPath(), "portable");
            string user = Path.Combine(Path.GetTempPath(), "user-state");
            if (AppPaths.StateFor(Path.Combine(runtime, "nowsub.exe"), runtime, user) != Path.Combine(user, "NowSub") ||
                AppPaths.StateFor(Path.Combine(runtime, "NowSub-v0.1.2-portable.exe"), runtime, user) != Path.Combine(runtime, "nowsub-data"))
                throw new InvalidOperationException("Incorrect installed or portable state directory.");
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
            var style = new TaskCompletionSource<JsonElement>(TaskCreationOptions.RunContinuationsAsynchronously);
            using var connection = new CaptionConnection(new Uri("ws://127.0.0.1:" + port + "/"), "auto",
                _ => { }, data => received.TrySetResult(data), language => applied.TrySetResult(language), inputs => devices.TrySetResult(inputs),
                envelope: message => { if (message.GetProperty("type").GetString() == "style") style.TrySetResult(message); });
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
            connection.SetStyle(JsonSerializer.SerializeToElement(new { outline = 12 }));
            await CheckRequest(socket, "{\"type\":\"set_style\",\"data\":{\"outline\":12}}", timeout.Token);
            byte[] styleAck = Encoding.UTF8.GetBytes("{\"type\":\"style\",\"data\":{\"outline\":12,\"font\":null}}");
            await socket.SendAsync(new ArraySegment<byte>(styleAck), WebSocketMessageType.Text, true, timeout.Token);
            if ((await style.Task.WaitAsync(timeout.Token)).GetProperty("data").GetProperty("outline").GetInt32() != 12)
                throw new InvalidOperationException("The WebSocket style was not forwarded.");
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
