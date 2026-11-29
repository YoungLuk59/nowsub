using System;
using System.Collections.Generic;
using System.IO;
using System.Net.WebSockets;
using System.Text.Json;
using System.Threading;
using System.Threading.Channels;
using System.Threading.Tasks;

namespace NowSub.Desktop
{
    internal sealed class CaptionMessage
    {
        public string type { get; set; }
        public string channel { get; set; }
        public string lang { get; set; }
        public CaptionData data { get; set; }
        public bool selectable { get; set; }
        public InputDevice[] devices { get; set; }
        public string active { get; set; }
        public string error { get; set; }
        public bool enabled { get; set; }
    }

    internal sealed class InputDevice
    {
        public string id { get; set; }
        public string name { get; set; }
    }

    internal sealed class CaptionData
    {
        public string text { get; set; }
        public string lang { get; set; }
        public CaptionData translation { get; set; }
    }

    internal sealed class CaptionConnection : IDisposable
    {
        private readonly CancellationTokenSource stop = new CancellationTokenSource();
        private readonly Task running;
        private readonly Channel<bool> changed = Channel.CreateBounded<bool>(new BoundedChannelOptions(1) { SingleReader = true });
        private string requestedLanguage;
        private string requestedInput;
        private int listInputs;
        private int disposed;
        private int requestedTranslation = -1;
        private readonly object styleLock = new();
        private readonly Dictionary<string, JsonElement> style = new();

        public CaptionConnection(Uri address, string language, Action<string> status, Action<CaptionData> caption, Action<string> applied,
            Action<CaptionMessage> inputs = null, Action<CaptionMessage> translation = null, Action<JsonElement> envelope = null)
        {
            requestedLanguage = language;
            running = Task.Run(() => Listen(address, status, caption, applied, inputs, translation, envelope, stop.Token));
        }

        public void RequestInputs(string id = null)
        {
            if (id == null) Interlocked.Exchange(ref listInputs, 1);
            else Interlocked.Exchange(ref requestedInput, id);
            changed.Writer.TryWrite(true);
        }

        public void SetLanguage(string language)
        {
            Volatile.Write(ref requestedLanguage, language);
            changed.Writer.TryWrite(true);
        }

        public void SetTranslation(bool enabled)
        {
            Volatile.Write(ref requestedTranslation, enabled ? 1 : 0);
            changed.Writer.TryWrite(true);
        }

        public void SetStyle(JsonElement patch)
        {
            lock (styleLock)
            {
                foreach (JsonProperty property in patch.EnumerateObject()) style[property.Name] = property.Value.Clone();
            }
            changed.Writer.TryWrite(true);
        }

        private async Task WriteCommands(ClientWebSocket socket, CancellationToken session)
        {
            string sent = null;
            int translationSent = -1;
            do
            {
                string language = Volatile.Read(ref requestedLanguage);
                if (language != sent)
                {
                    byte[] request = JsonSerializer.SerializeToUtf8Bytes(new { type = "set_language", lang = language });
                    await socket.SendAsync(new ArraySegment<byte>(request), WebSocketMessageType.Text, true, session);
                    sent = language;
                }
                bool list = Interlocked.Exchange(ref listInputs, 0) != 0;
                string id = Interlocked.Exchange(ref requestedInput, null);
                if (list || id != null)
                {
                    // 切换设备也会返回设备列表，合并两种请求时保留切换操作。
                    byte[] input = JsonSerializer.SerializeToUtf8Bytes(new { type = id == null ? "get_inputs" : "set_input", id });
                    await socket.SendAsync(new ArraySegment<byte>(input), WebSocketMessageType.Text, true, session);
                }
                int translate = Volatile.Read(ref requestedTranslation);
                if (translate != translationSent)
                {
                    byte[] command = JsonSerializer.SerializeToUtf8Bytes(new { type = "set_translation", enabled = translate == 1 });
                    await socket.SendAsync(new ArraySegment<byte>(command), WebSocketMessageType.Text, true, session);
                    translationSent = translate;
                }
                Dictionary<string, JsonElement> pendingStyle = null;
                lock (styleLock)
                {
                    if (style.Count != 0)
                    {
                        pendingStyle = new(style);
                        style.Clear();
                    }
                }
                if (pendingStyle != null)
                {
                    byte[] styleCommand = JsonSerializer.SerializeToUtf8Bytes(new { type = "set_style", data = pendingStyle });
                    try { await socket.SendAsync(new ArraySegment<byte>(styleCommand), WebSocketMessageType.Text, true, session); }
                    catch
                    {
                        lock (styleLock)
                            foreach (var item in pendingStyle) style.TryAdd(item.Key, item.Value);
                        throw;
                    }
                }
            } while (await changed.Reader.ReadAsync(session));
        }

        private async Task Listen(Uri address, Action<string> status, Action<CaptionData> caption, Action<string> applied,
            Action<CaptionMessage> inputs, Action<CaptionMessage> translation, Action<JsonElement> envelope, CancellationToken stop)
        {
            try
            {
                while (!stop.IsCancellationRequested)
                {
                    status("连接中");
                    try
                    {
                        using (var socket = new ClientWebSocket())
                        using (var connecting = CancellationTokenSource.CreateLinkedTokenSource(stop))
                        {
                            connecting.CancelAfter(TimeSpan.FromSeconds(5));
                            await socket.ConnectAsync(address, connecting.Token);
                            status("已连接");
                            using var session = CancellationTokenSource.CreateLinkedTokenSource(stop);
                            Task read = ReadFrames(socket, caption, applied, inputs, translation, envelope, session.Token);
                            Task write = WriteCommands(socket, session.Token);
                            await Task.WhenAny(read, write);
                            session.Cancel();
                            await Task.WhenAll(read, write);
                        }
                    }
                    catch (WebSocketException) { }
                    catch (IOException) { }
                    catch (OperationCanceledException) when (!stop.IsCancellationRequested) { }
                    stop.ThrowIfCancellationRequested();
                    status("等待连接");
                    await Task.Delay(TimeSpan.FromSeconds(3), stop);
                }
            }
            catch (OperationCanceledException) when (stop.IsCancellationRequested) { }
        }

        private static async Task ReadFrames(ClientWebSocket socket, Action<CaptionData> caption, Action<string> applied,
            Action<CaptionMessage> inputs, Action<CaptionMessage> translation, Action<JsonElement> envelope, CancellationToken stop)
        {
            var bytes = new byte[4096];
            var options = new JsonSerializerOptions { MaxDepth = 16 };
            using (var message = new MemoryStream())
            {
                while (socket.State == WebSocketState.Open)
                {
                    WebSocketReceiveResult frame = await socket.ReceiveAsync(new ArraySegment<byte>(bytes), stop);
                    if (frame.MessageType == WebSocketMessageType.Close) return;
                    if (frame.MessageType != WebSocketMessageType.Text) continue;
                    if (message.Length + frame.Count > 65536) return;
                    message.Write(bytes, 0, frame.Count);
                    if (!frame.EndOfMessage) continue;
                    CaptionMessage item = null;
                    try
                    {
                        using var json = JsonDocument.Parse(message.GetBuffer().AsMemory(0, (int)message.Length),
                            new JsonDocumentOptions { MaxDepth = 16 });
                        if (json.RootElement.ValueKind == JsonValueKind.Object &&
                            json.RootElement.TryGetProperty("type", out var type) && type.ValueKind == JsonValueKind.String)
                        {
                            envelope?.Invoke(json.RootElement.Clone());
                            // 样式的 data 是开放对象，及早跳过字幕消息的旧类型投影。
                            if (type.GetString() is "caption" or "language" or "inputs" or "translation")
                                item = json.RootElement.Deserialize<CaptionMessage>(options);
                        }
                    }
                    catch (JsonException) { }
                    message.SetLength(0);
                    if (item != null && item.type == "caption" && item.channel == "speech" && item.data != null
                        && !String.IsNullOrWhiteSpace(item.data.text)) caption?.Invoke(item.data);
                    if (item?.type == "language") applied?.Invoke(item.lang);
                    if (item?.type == "inputs") inputs?.Invoke(item);
                    if (item?.type == "translation") translation?.Invoke(item);
                }
            }
        }

        public void Dispose()
        {
            if (Interlocked.Exchange(ref disposed, 1) != 0) return;
            stop.Cancel();
            _ = running.ContinueWith(task => stop.Dispose(), TaskScheduler.Default);
        }
    }
}
