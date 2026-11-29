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
            new("yue-zh", null, "YUE_ZH", 8085)
        };
        private readonly Process[] owned = new Process[Providers.Length];
        private readonly SemaphoreSlim[] launch = { new(1), new(1), new(1) };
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

        private static string SuppliedHome(Provider provider)
        {
            if (provider.Executable == null) return null;
            string path = Environment.GetEnvironmentVariable("NOWSUB_" + provider.EnvironmentKey + "_HOME");
            return String.IsNullOrWhiteSpace(path) ? null : path;
        }

        private static string ModelDirectory(Provider provider, string supplied) => supplied != null
            ? Path.Combine(supplied, "onnx-int8")
            : Path.Combine(AppPaths.Models, "translation", provider.Name);

        internal async Task PrepareJapaneseModels(Action<string> report, CancellationToken stop)
        {
            for (int index = 0; index < Providers.Length; index++)
            {
                var provider = Providers[index];
                if (provider.Executable == null) continue;
                var gate = launch[index];
                await gate.WaitAsync(stop);
                try
                {
                    string models = ModelDirectory(provider, SuppliedHome(provider));
                    await ModelDownload.Run(models, TranslationModels.For(provider.Name), report, stop);
                }
                finally { gate.Release(); }
            }
        }

        internal async Task Prepare(string language, Action<string> report, CancellationToken stop)
        {
            int index = language == "zh" ? 0 : language == "ja" ? 1 : 2;
            Provider provider = Providers[index];
            string prefix = "NOWSUB_" + provider.EnvironmentKey;
            int port = int.TryParse(Environment.GetEnvironmentVariable(prefix + "_PORT"), out int requested)
                && requested is > 0 and <= 65535 ? requested : provider.Port;
            var gate = launch[index];
            await gate.WaitAsync(stop);
            try
            {
                if (await Healthy(port, stop)) return;
                bool hy = provider.Name == "yue-zh";
                string supplied = SuppliedHome(provider);
                string home = supplied ?? Path.Combine(AppPaths.Runtime, "components", "translation", provider.Name);
                string executable = hy
                    ? await CantoneseEngine.Prepare(AppPaths.State, report, stop)
                    : Path.Combine(home, provider.Executable);
                if (!File.Exists(executable)) throw new IOException($"缺少 {provider.Name} 翻译程序");
                string models = ModelDirectory(provider, supplied);

                await ModelDownload.Run(models, TranslationModels.For(provider.Name), report, stop);
                if (await Healthy(port, stop)) return;
                stop.ThrowIfCancellationRequested();
                var info = new ProcessStartInfo(executable)
                    { WorkingDirectory = Path.GetDirectoryName(executable), UseShellExecute = false, CreateNoWindow = true };
                string[] args = hy ? new[] { "--model", Path.Combine(models, TranslationModels.HyFile),
                    "--alias", "local-small-chat", "--host", "127.0.0.1", "--port", port.ToString(),
                    "--device", "none", "--n-gpu-layers", "0", "--threads", "2", "--threads-batch", "2",
                    "--ctx-size", "2048", "--parallel", "1", "--jinja", "--no-webui" }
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
            finally { gate.Release(); }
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
