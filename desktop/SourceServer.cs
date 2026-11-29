using System;
using System.IO;
using System.Net;
using System.Net.WebSockets;
using System.Security.Cryptography;
using System.Threading;
using System.Threading.Tasks;

namespace NowSub.Desktop
{
    internal sealed class SourceServer : IDisposable
    {
        private readonly HttpListener listener = new HttpListener();
        private readonly SemaphoreSlim clients = new SemaphoreSlim(16);
        private readonly object snapshotLock = new object();
        internal const string OfficialOrigin = "https://audcore.utae.cn";
        private readonly string token;
        private byte[] snapshot = Array.Empty<byte>();
        private TaskCompletionSource<bool> changed = NewSignal();
        private bool stopped;

        public string Address { get; }
        private readonly int port;

        public SourceServer(int port, string token = null)
        {
            this.port = port;
            this.token = token ?? NewToken();
            Address = "http://127.0.0.1:" + port + "/";
            try
            {
                listener.Prefixes.Add(Address);
                listener.Start();
            }
            catch
            {
                listener.Close();
                throw;
            }
            Task.Run(Listen);
        }

        private string LinkQuery(Uri api)
        {
            string endpoint = api.GetComponents(UriComponents.SchemeAndServer | UriComponents.Path, UriFormat.UriEscaped);
            return "?api=" + Uri.EscapeDataString(endpoint) + "&apiPort=" + api.Port + "&port=" + port;
        }

        public string SourceAddress(Uri api) => OfficialOrigin + "/source/subtitle/" + LinkQuery(api) + "#token=" + token;

        public string ApiDocumentationAddress(Uri api) => OfficialOrigin + "/source/subtitle/help/" + LinkQuery(api);

        private static TaskCompletionSource<bool> NewSignal()
        {
            return new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
        }

        private static string NewToken() => Convert.ToHexString(RandomNumberGenerator.GetBytes(16)).ToLowerInvariant();

        public static string LoadToken()
        {
            string directory = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "NowSub");
            string file = Path.Combine(directory, "source-token");
            Directory.CreateDirectory(directory);

            string ReadToken()
            {
                if (!File.Exists(file)) return null;
                string saved = File.ReadAllText(file).Trim();
                return saved.Length == 32 && Array.TrueForAll(saved.ToCharArray(), Uri.IsHexDigit) ? saved : null;
            }

            string existing = ReadToken();
            if (existing != null) return existing;
            string token = NewToken();
            string temporary = file + "." + Guid.NewGuid().ToString("N");
            try
            {
                File.WriteAllText(temporary, token);
                try { File.Move(temporary, file); }
                catch (IOException) when (File.Exists(file))
                {
                    // 桌面版与效果器同时启动时复用先写入的网页源令牌。
                    existing = ReadToken();
                    if (existing != null) return existing;
                    File.Move(temporary, file, true);
                }
                return token;
            }
            finally { File.Delete(temporary); }
        }

        public void Publish(byte[] png)
        {
            lock (snapshotLock)
            {
                if (stopped) return;
                snapshot = png ?? Array.Empty<byte>();
                changed.SetResult(true);
                changed = NewSignal();
            }
        }

        private async Task Listen()
        {
            try
            {
                while (listener.IsListening)
                {
                    HttpListenerContext context = await listener.GetContextAsync();
                    _ = Respond(context);
                }
            }
            catch (HttpListenerException) { }
            catch (ObjectDisposedException) { }
        }

        private async Task Respond(HttpListenerContext context)
        {
            using (HttpListenerResponse response = context.Response)
            {
                try
                {
                    if (!IPAddress.IsLoopback(context.Request.RemoteEndPoint.Address)) { response.StatusCode = 403; return; }
                    response.Headers["Cache-Control"] = "no-store";
                    string origin = context.Request.Headers["Origin"];
                    if (origin != OfficialOrigin) { response.StatusCode = 403; return; }
                    if (context.Request.Url.AbsolutePath == "/ready" && (context.Request.HttpMethod == "GET" || context.Request.HttpMethod == "OPTIONS"))
                    {
                        response.Headers["Access-Control-Allow-Origin"] = OfficialOrigin;
                        response.Headers["Access-Control-Allow-Methods"] = "GET, OPTIONS";
                        response.Headers["Access-Control-Allow-Private-Network"] = "true";
                        response.StatusCode = 204;
                        return;
                    }
                    if (context.Request.Url.AbsolutePath != "/frames") { response.StatusCode = 404; return; }
                    if (!String.Equals(context.Request.QueryString["token"], token, StringComparison.Ordinal))
                    { response.StatusCode = 403; return; }
                    if (!context.Request.IsWebSocketRequest) { response.StatusCode = 400; return; }
                    if (!clients.Wait(0)) { response.StatusCode = 503; return; }
                    try
                    {
                        var upgraded = await context.AcceptWebSocketAsync(null);
                        using WebSocket socket = upgraded.WebSocket;
                        using var session = new CancellationTokenSource();
                        Task output = StreamFrames(socket, session.Token);
                        Task input = socket.ReceiveAsync(new ArraySegment<byte>(new byte[1]), session.Token);
                        await Task.WhenAny(output, input);
                        session.Cancel();
                        await Task.WhenAll(output, input);
                    }
                    finally { clients.Release(); }
                }
                catch (IOException) { }
                catch (HttpListenerException) { }
                catch (ObjectDisposedException) { }
                catch (WebSocketException) { }
                catch (OperationCanceledException) { }
            }
        }

        private async Task StreamFrames(WebSocket socket, CancellationToken stop)
        {
            byte[] last = null;
            while (true)
            {
                Task waiting;
                byte[] current;
                lock (snapshotLock)
                {
                    if (stopped) return;
                    current = snapshot;
                    waiting = changed.Task;
                }
                if (current != last)
                {
                    await socket.SendAsync(new ArraySegment<byte>(current), WebSocketMessageType.Binary, true, stop);
                    last = current;
                }
                await waiting.WaitAsync(stop);
            }
        }

        public void Dispose()
        {
            lock (snapshotLock)
            {
                if (stopped) return;
                stopped = true;
                changed.SetResult(true);
            }
            listener.Close();
        }
    }
}
