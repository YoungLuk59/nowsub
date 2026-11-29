using System;
using System.IO;
using System.IO.Compression;
using System.Threading;
using System.Threading.Tasks;

namespace NowSub.Desktop
{
    internal static class CantoneseEngine
    {
        private const string Version = "b12843";
        private const string Executable = "llama-server.exe";
        private const string Archive = "llama-" + Version + "-bin-win-cpu-x64.zip";
        private static readonly ModelDownload.Model[] Package =
        {
            new(Archive, 25413702, "53cc9a5e7a796398a86b0665ff07a360735ad070ee13e4fdd69f68950ff1b44c",
                new[] { "https://github.com/ggml-org/llama.cpp/releases/download/" + Version + "/" + Archive })
        };

        internal static async Task<string> Prepare(string state, Action<string> report, CancellationToken stop)
        {
            string parent = Path.Combine(state, "components", "translation", "yue-zh");
            string home = Path.Combine(parent, Version);
            string server = Path.Combine(home, Executable);
            if (File.Exists(server)) return server;

            report("正在准备粤语翻译引擎…");
            await ModelDownload.Run(parent, Package, _ => { }, stop);
            string stage = home + "." + Guid.NewGuid().ToString("N");
            try
            {
                Directory.CreateDirectory(stage);
                using var zip = ZipFile.OpenRead(Path.Combine(parent, Archive));
                foreach (var entry in zip.Entries)
                {
                    stop.ThrowIfCancellationRequested();
                    string name = entry.Name;
                    // 只解包服务端和本机推理所需文件，保留许可证。
                    if (name == Executable || name.StartsWith("LICENSE", StringComparison.Ordinal) ||
                        (name.EndsWith(".dll", StringComparison.Ordinal) &&
                            (name.StartsWith("ggml-cpu-", StringComparison.Ordinal) ||
                             name is "ggml.dll" or "ggml-base.dll" or "libomp.dll" or "llama.dll"
                                 or "llama-common.dll" or "llama-server-impl.dll" or "mtmd.dll")))
                    {
                        entry.ExtractToFile(Path.Combine(stage, name));
                    }
                }
                if (!File.Exists(Path.Combine(stage, Executable)))
                    throw new IOException("粤语翻译引擎文件缺失");
                try { Directory.Move(stage, home); }
                catch (IOException) when (File.Exists(server)) { }
                return server;
            }
            finally
            {
                if (Directory.Exists(stage)) Directory.Delete(stage, recursive: true);
            }
        }
    }
}
