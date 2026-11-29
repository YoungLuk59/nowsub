using System;
using System.Diagnostics;
using System.IO;
using System.Net.Http;
using System.Threading;
using System.Threading.Tasks;

namespace NowSub.Desktop
{
    internal sealed class TranslationRuntime : IDisposable
    {
        private sealed record Provider(string Name, string Executable, string EnvironmentKey, int Port);
        private static readonly Provider[] Providers =
        {
            new("zh-ja", "zh-ja-onnx.exe", "ZH_JA", 8090),
            new("ja-zh", "ja-zh-onnx.exe", "JA_ZH", 8091),
            new("yue-zh", "HY-MT-API-Guard.exe", "YUE_ZH", 8085)
        };
        private readonly Process[] owned = new Process[Providers.Length];
        private readonly SemaphoreSlim launch = new(1);
        private readonly HttpClient http = new(new HttpClientHandler { UseProxy = false, AllowAutoRedirect = false })
        {
            Timeout = TimeSpan.FromSeconds(1)
        };

        internal static void EnsureModule()
        {
            const string name = "local.tr.nowsub";
            string destination = Path.Combine(AppPaths.State, "modules", name);
            if (File.Exists(destination)) return;
            string source = Path.Combine(AppPaths.Runtime, "components", "translation", name);
            if (!File.Exists(source)) throw new IOException("缺少本地翻译组件");
            Directory.CreateDirectory(Path.GetDirectoryName(destination));
            string stage = destination + "." + Guid.NewGuid().ToString("N");
            try
            {
                File.Copy(source, stage);
                try { File.Move(stage, destination); }
                catch (IOException) when (File.Exists(destination)) { }
            }
            finally { File.Delete(stage); }
        }

        internal static bool Supports(string language) => language is "zh" or "ja" or "yue";

        internal async Task Prepare(string language, Action<string> report, CancellationToken stop)
        {
            int index = language == "zh" ? 0 : language == "ja" ? 1 : 2;
            Provider provider = Providers[index];
            string prefix = "NOWSUB_" + provider.EnvironmentKey;
            int port = int.TryParse(Environment.GetEnvironmentVariable(prefix + "_PORT"), out int requested)
                && requested is > 0 and <= 65535 ? requested : provider.Port;
            await launch.WaitAsync(stop);
            try
            {
                if (await Healthy(port, stop)) return;
                string supplied = Environment.GetEnvironmentVariable(prefix + "_HOME");
                string home = supplied ?? Path.Combine(AppPaths.Runtime, "components", "translation", provider.Name);
                string executable = Path.Combine(home, provider.Executable);
                if (!File.Exists(executable)) throw new IOException($"缺少 {provider.Name} 翻译程序");
                bool hy = index == 2;
                string models = supplied != null
                    ? hy ? home : Path.Combine(home, "onnx-int8")
                    : Path.Combine(AppPaths.Models, "translation", provider.Name);
                if (hy && supplied == null)
                {
                    // 现有 HY 守卫从程序同目录读取 GGUF。
                    Directory.CreateDirectory(models);
                    foreach (string file in Directory.EnumerateFiles(home))
                    {
                        string target = Path.Combine(models, Path.GetFileName(file));
                        if (!File.Exists(target) && Path.GetExtension(file).ToLowerInvariant() is ".exe" or ".dll")
                            File.Copy(file, target);
                    }
                    executable = Path.Combine(models, provider.Executable);
                    home = models;
                }

                await ModelDownload.Run(models, TranslationModels.For(provider.Name), report, stop);
                if (await Healthy(port, stop)) return;
                stop.ThrowIfCancellationRequested();
                var info = new ProcessStartInfo(executable) { WorkingDirectory = home, UseShellExecute = false, CreateNoWindow = true };
                string[] args = hy ? new[] { "--listen", $"127.0.0.1:{port}" }
                    : new[] { "--model-dir", models, "--port", port.ToString(), "--threads", "1" };
                foreach (string arg in args) info.ArgumentList.Add(arg);
                owned[index]?.Dispose();
                var child = Process.Start(info);
                owned[index] = child;
                try
                {
                    for (int attempt = 0; attempt < 60 && !child.HasExited; attempt++)
                    {
                        if (await Healthy(port, stop)) return;
                        await Task.Delay(250, stop);
                    }
                    throw new IOException($"{provider.Name} 翻译服务未能启动");
                }
                catch
                {
                    Stop(child);
                    owned[index] = null;
                    throw;
                }
            }
            finally { launch.Release(); }
        }

        private async Task<bool> Healthy(int port, CancellationToken stop)
        {
            try
            {
                using var response = await http.GetAsync($"http://127.0.0.1:{port}/health", stop);
                return response.IsSuccessStatusCode;
            }
            catch (HttpRequestException) { return false; }
            catch (OperationCanceledException) when (!stop.IsCancellationRequested) { return false; }
        }

        internal static void Stop(Process child)
        {
            if (child == null) return;
            try { if (!child.HasExited) child.Kill(entireProcessTree: true); }
            catch (InvalidOperationException) { }
            finally { child.Dispose(); }
        }

        internal void StopOwned()
        {
            for (int index = 0; index < owned.Length; index++)
            {
                Stop(owned[index]);
                owned[index] = null;
            }
        }

        public void Dispose()
        {
            StopOwned();
            http.Dispose();
        }
    }
}
