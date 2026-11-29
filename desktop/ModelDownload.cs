using System;
using System.Collections.Concurrent;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Net;
using System.Net.Http;
using System.Net.Http.Headers;
using System.Net.Sockets;
using System.Security.Cryptography;
using System.Threading;
using System.Threading.Channels;
using System.Threading.Tasks;

namespace NowSub.Desktop
{
    internal static class ModelDownload
    {
        private const int BlockSize = 4 * 1024 * 1024;

        internal sealed record Model(string Path, int Size, string Sha256, string[] Sources);
        private const string SenseVoice = "csukuangfj/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17";
        private const string SenseVoiceMirror = "chris-cao/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-int8-2024-07-17";
        private const string ModelScope = "https://modelscope.cn/models/WEAAEW/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17/resolve/master/";
        private const string SileroMirror = "daxpatel235/silero-vad";
        private static string Hf(string repo, string name) => $"https://huggingface.co/{repo}/resolve/main/{name}";
        private static string Mirror(string repo, string name) => $"https://hf-mirror.com/{repo}/resolve/main/{name}";

        private static readonly Model[] Models =
        {
            new("silero_vad.onnx", 643854, "9e2449e1087496d8d4caba907f23e0bd3f78d91fa552479bb9c23ac09cbb1fd6",
                new[] { "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/silero_vad.onnx",
                    Hf(SileroMirror, "silero_vad.onnx"), Mirror(SileroMirror, "silero_vad.onnx"),
                    Hf("LlamaPal/silero-vad", "silero_vad.onnx"), Mirror("LlamaPal/silero-vad", "silero_vad.onnx"),
                    "https://raw.githubusercontent.com/maxwhipw/marmalade-stt-android/main/app/src/main/assets/vad/silero_vad.onnx" }),
            new("sense-voice/tokens.txt", 315894, "f449eb28dc567533d7fa59be34e2abca8784f771850c78a47fb731a31429a1dc",
                new[] { Hf(SenseVoice, "tokens.txt"), Mirror(SenseVoice, "tokens.txt"), ModelScope + "tokens.txt" }),
            new("sense-voice/model.int8.onnx", 239233841, "c71f0ce00bec95b07744e116345e33d8cbbe08cef896382cf907bf4b51a2cd51",
                new[] { Hf(SenseVoice, "model.int8.onnx"), Mirror(SenseVoice, "model.int8.onnx"),
                    ModelScope + "model.int8.onnx", Hf(SenseVoiceMirror, "model.int8.onnx"), Mirror(SenseVoiceMirror, "model.int8.onnx"),
                    Hf("twmht/sherpa-onnx-sense-voice-small", "model.int8.onnx"), Mirror("twmht/sherpa-onnx-sense-voice-small", "model.int8.onnx") }),
        };

        public static Task Run(string root, Action<string> log, CancellationToken token) => Run(root, Models, log, token);
        internal static bool Present(string root) => Models.All(model =>
        {
            var file = new FileInfo(Path.Combine(root, model.Path));
            return file.Exists && file.Length == model.Size;
        });

        internal static async Task Run(string root, Model[] models, Action<string> log, CancellationToken token)
        {
            Directory.CreateDirectory(root);
            using var installLock = File.Open(Path.Combine(root, ".download.lock"), FileMode.OpenOrCreate,
                FileAccess.ReadWrite, FileShare.None);
            await Parallel.ForEachAsync(models, new ParallelOptions { MaxDegreeOfParallelism = 2, CancellationToken = token },
                (model, stop) => new ValueTask(Install(model, root, log, stop)));
        }

        private static async Task Install(Model model, string root, Action<string> log, CancellationToken token)
        {
            string target = Path.Combine(root, model.Path);
            if (await Matches(target, model, token))
            {
                log($"模型已通过校验：{model.Path}");
                return;
            }
            if (model.Sources.Length == 0)
                throw new IOException($"缺少匹配的模型下载源：{model.Path}");

            Directory.CreateDirectory(Path.GetDirectoryName(target));
            string stage = target + ".partial";
            try
            {
                bool parallel = await DownloadRanges(model, stage, log, token);
                if (parallel && await Matches(stage, model, token))
                {
                    File.Move(stage, target, true);
                    log($"模型已校验并保存：{model.Path}");
                    return;
                }

                // 整文件校验失败时，从单一来源重新取文件，避免继续混用有误的分块。
                foreach (string url in model.Sources)
                {
                    try
                    {
                        using var client = CreateClient(0);
                        using var deadline = CancellationTokenSource.CreateLinkedTokenSource(token);
                        deadline.CancelAfter(TimeSpan.FromMinutes(4));
                        await Pull(client, url, model, stage, deadline.Token);
                        if (!await Matches(stage, model, token)) continue;
                        File.Move(stage, target, true);
                        log($"模型已校验并保存：{model.Path}");
                        return;
                    }
                    catch (Exception error) when (IsRouteFailure(error, token)) { }
                }
                throw new IOException($"所有下载源均未能提供通过校验的模型：{model.Path}");
            }
            finally { File.Delete(stage); }
        }

        private static async Task<bool> DownloadRanges(Model model, string stage, Action<string> log, CancellationToken token)
        {
            int count = (model.Size + BlockSize - 1) / BlockSize;
            if (count == 1) return await RaceSmallFile(model, stage, token);

            using var file = File.OpenHandle(stage, FileMode.Create, FileAccess.Write, FileShare.None, FileOptions.Asynchronous);
            RandomAccess.SetLength(file, model.Size);
            var queue = Channel.CreateUnbounded<int>();
            for (int index = 0; index < count; index++) queue.Writer.TryWrite(index);
            int remaining = count;
            var speed = new ConcurrentDictionary<string, double>();
            var blocksBySource = new ConcurrentDictionary<string, int>();

            // 初始块就是实测。连接保留并继续领取数据块，完成越快的线路分到的块越多。
            async Task Worker(string url, int slot)
            {
                string connected = null;
                using var client = CreateClient(slot, address => Volatile.Write(ref connected, address));
                string host = new Uri(url).Host;
                string route = host + "/" + slot + ":" + Array.IndexOf(model.Sources, url);
                int failures = 0;
                while (await queue.Reader.WaitToReadAsync(token))
                {
                    if (!queue.Reader.TryRead(out int index)) continue;
                    long start = (long)index * BlockSize;
                    int length = (int)Math.Min(BlockSize, model.Size - start);
                    byte[] bytes;
                    var clock = Stopwatch.StartNew();
                    try
                    {
                        bytes = await ReadRange(client, url, model.Size, start, length, token);
                    }
                    catch (Exception error) when (IsRouteFailure(error, token))
                    {
                        queue.Writer.TryWrite(index);
                        if (++failures == 2 || error is InvalidDataException) return;
                        continue;
                    }
                    failures = 0;
                    double rate = length / Math.Max(.001, clock.Elapsed.TotalSeconds) / 1048576;
                    string path = Volatile.Read(ref connected) is string ip ? $"{route} [{ip}]" : route;
                    speed.AddOrUpdate(path, rate, (_, current) => current * .6 + rate * .4);
                    await RandomAccess.WriteAsync(file, bytes, start, token);
                    blocksBySource.AddOrUpdate(host, 1, (_, blocks) => blocks + 1);
                    int left = Interlocked.Decrement(ref remaining);
                    if (left % 8 == 0)
                    {
                        var best = speed.MaxBy(pair => pair.Value);
                        log($"{model.Path} {count - left}/{count} 块，最快连接 {best.Key} {best.Value:F1} MiB/s");
                    }
                    if (left == 0) queue.Writer.TryComplete();
                }
            }

            // 任一写盘故障应唤醒其他工作者，避免等待一个永远无法完成的块。
            async Task Run(string url, int slot)
            {
                try { await Worker(url, slot); }
                catch (Exception error) { queue.Writer.TryComplete(error); throw; }
            }

            await Task.WhenAll(model.Sources.SelectMany(url => new[] { Run(url, 0), Run(url, 1) }));
            log($"{model.Path} 已接收分块：{string.Join("，", blocksBySource.OrderByDescending(pair => pair.Value)
                .Select(pair => $"{pair.Key} {pair.Value}"))}");
            return remaining == 0;
        }

        private static async Task<bool> RaceSmallFile(Model model, string stage, CancellationToken token)
        {
            using var stop = CancellationTokenSource.CreateLinkedTokenSource(token);
            async Task<byte[]> Fetch(string url)
            {
                using var client = CreateClient(0);
                try
                {
                    var bytes = await ReadRange(client, url, model.Size, 0, model.Size, stop.Token);
                    return Convert.ToHexString(SHA256.HashData(bytes)).Equals(model.Sha256, StringComparison.OrdinalIgnoreCase)
                        ? bytes : null;
                }
                catch (Exception error) when (IsRouteFailure(error, token)) { return null; }
            }
            var pending = model.Sources.Select(Fetch).ToList();
            try
            {
                while (pending.Count > 0)
                {
                    var next = await Task.WhenAny(pending);
                    pending.Remove(next);
                    if (await next is not { } bytes) continue;
                    stop.Cancel();
                    await File.WriteAllBytesAsync(stage, bytes, token);
                    return true;
                }
                return false;
            }
            finally
            {
                stop.Cancel();
                await Task.WhenAll(pending);
            }
        }

        private static async Task<byte[]> ReadRange(HttpClient client, string url, int total, long start, int length,
            CancellationToken token)
        {
            using var wait = CancellationTokenSource.CreateLinkedTokenSource(token);
            wait.CancelAfter(TimeSpan.FromSeconds(16));
            var uri = new UriBuilder(url) { Query = $"nowsub_range={start}-{start + length - 1}" };
            using var request = new HttpRequestMessage(HttpMethod.Get, uri.Uri);
            request.Headers.Range = new RangeHeaderValue(start, start + length - 1);
            using var response = await client.SendAsync(request, HttpCompletionOption.ResponseHeadersRead, wait.Token);
            var range = response.Content.Headers.ContentRange;
            bool wholeFile = start == 0 && length == total && response.StatusCode == HttpStatusCode.OK;
            if (!wholeFile && (response.StatusCode != HttpStatusCode.PartialContent || range?.Unit != "bytes" ||
                range.From != start || range.To != start + length - 1 || range.Length != total))
                throw new InvalidDataException("下载源未返回请求的字节范围");
            using var input = await response.Content.ReadAsStreamAsync(wait.Token);
            var buffer = new byte[length];
            await input.ReadExactlyAsync(buffer, wait.Token);
            if (await input.ReadAsync(new byte[1], wait.Token) != 0)
                throw new InvalidDataException("下载块长度超出约定");
            return buffer;
        }

        private static async Task Pull(HttpClient client, string url, Model model, string stage, CancellationToken token)
        {
            var uri = new UriBuilder(url) { Query = "nowsub_download=complete" };
            using var response = await client.GetAsync(uri.Uri, HttpCompletionOption.ResponseHeadersRead, token);
            if (response.StatusCode != HttpStatusCode.OK) throw new HttpRequestException("下载源未返回完整模型");
            using var input = await response.Content.ReadAsStreamAsync(token);
            await using var output = File.Create(stage);
            byte[] buffer = new byte[256 * 1024];
            long remaining = model.Size;
            while (remaining > 0)
            {
                int length = (int)Math.Min(remaining, buffer.Length);
                await input.ReadExactlyAsync(buffer.AsMemory(0, length), token);
                await output.WriteAsync(buffer.AsMemory(0, length), token);
                remaining -= length;
            }
            if (await input.ReadAsync(buffer.AsMemory(0, 1), token) != 0)
                throw new InvalidDataException("模型超过预期大小");
        }

        private static async Task<bool> Matches(string path, Model model, CancellationToken token)
        {
            if (!File.Exists(path) || new FileInfo(path).Length != model.Size) return false;
            using var file = File.OpenRead(path);
            var hash = await SHA256.HashDataAsync(file, token);
            return Convert.ToHexString(hash).Equals(model.Sha256, StringComparison.OrdinalIgnoreCase);
        }

        private static bool IsRouteFailure(Exception error, CancellationToken token) =>
            !token.IsCancellationRequested && error is (HttpRequestException or IOException or InvalidDataException or OperationCanceledException);

        private static HttpClient CreateClient(int slot, Action<string> connected = null)
        {
            var lastAddress = new ConcurrentDictionary<string, IPAddress>(StringComparer.OrdinalIgnoreCase);
            return new HttpClient(new SocketsHttpHandler
            {
                ConnectTimeout = TimeSpan.FromSeconds(5),
                MaxAutomaticRedirections = 5,
                ConnectCallback = async (context, token) =>
                {
                    // 每条连接从不同 DNS 结果开始。重连时优先沿用该线路上次连通的地址。
                    var endpoint = context.DnsEndPoint;
                    var addresses = await Dns.GetHostAddressesAsync(endpoint.Host, token);
                    int offset = slot % Math.Max(1, addresses.Length);
                    var ordered = addresses.Skip(offset).Concat(addresses.Take(offset));
                    if (lastAddress.TryGetValue(endpoint.Host, out var last) && addresses.Contains(last))
                        ordered = ordered.Where(address => !address.Equals(last)).Prepend(last);
                    foreach (var address in ordered)
                    {
                        var socket = new Socket(address.AddressFamily, SocketType.Stream, ProtocolType.Tcp) { NoDelay = true };
                        try
                        {
                            await socket.ConnectAsync(new IPEndPoint(address, endpoint.Port), token);
                            lastAddress[endpoint.Host] = address;
                            connected?.Invoke(address.ToString());
                            return new NetworkStream(socket, ownsSocket: true);
                        }
                        catch (SocketException) { socket.Dispose(); }
                        catch { socket.Dispose(); throw; }
                    }
                    throw new HttpRequestException("无可连接的 DNS 地址");
                }
            }) { Timeout = Timeout.InfiniteTimeSpan };
        }
    }
}
