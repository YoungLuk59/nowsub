using System;
using System.IO;
using System.Linq;
using System.Text.Json;
using Asset = NowSub.Desktop.ModelDownload.Model;

namespace NowSub.Desktop
{
    internal static class TranslationModels
    {
        private const string JapaneseSp = "25103859c8bbbe317e69b07551c55c53dc7943eebf078c56fbf5bc7f96d63289";
        private const string ChineseSp = "fe81460cde65383464718c26789ff8c5d818719c3f2c2c3cd36f42532579c56e";
        private const string MarianSource = "https://nowsub-models.magiconch.com/marian-int8/v1/";
        private const string MarianMirror = "https://github.com/itorr/nowsub-models/releases/download/marian-int8-v1/";
        private const string MarianHub = "itorr/nowsub-models/resolve/b40d74821d4b7fc4ba4cc7a3ec0e8b0f08c6c1c8/";
        internal const string HyFile = "HY-MT1.5-1.8B-Q4_K_M.gguf";
        private const string HyRepository = "tencent/HY-MT1.5-1.8B-GGUF/resolve/0d49e6cb9e01f6c0896186fc3c6f261cac94f9dd/";
        private static string[] Hf(string file) => new[] { "https://huggingface.co/" + file, "https://hf-mirror.com/" + file };

        internal static Asset[] For(string direction)
        {
            Asset Marian(string name, int size, string hash)
            {
                string path = direction + "/" + name;
                string hubPath = MarianHub + path;
                return new(name, size, hash, new[]
                {
                    MarianSource + path,
                    MarianMirror + direction + "-" + name,
                    "https://huggingface.co/" + hubPath,
                    "https://hf-mirror.com/" + hubPath,
                    "https://hf-mirror.net/" + hubPath,
                    "https://aifasthub.com/" + hubPath,
                });
            }

            Asset Sp(string name, string hash)
            {
                bool japanese = hash == JapaneseSp;
                string upstream = $"shun89/opus-mt-zh-ja/resolve/4d6641c993017ec68c740c138b57d8c93b26124f/{(japanese ? "target" : "source")}.spm";
                return new(name, 1312134, hash, Hf(upstream)
                    .Concat(new[] { "https://hf-mirror.net/" + upstream, "https://aifasthub.com/" + upstream })
                    .Concat(Hf($"shun89/opus-mt-ja-zh/resolve/main/{(japanese ? "source" : "target")}.spm"))
                    .Concat(Hf($"suirenka/opus-mt-ja-zh/resolve/main/{(japanese ? "source" : "target")}.spm")).ToArray());
            }
            Asset[] items = direction switch
            {
                "zh-ja" => new[] {
                    Marian("encoder_model.onnx", 52721400, "0ae23e85491a4a0d39c51924c2471a3748815ae8c73c7c464b6a6f5b70c41d30"),
                    Marian("decoder_model.onnx", 92838759, "cc17887163831b3f8b53cf83a6505b79bd9ece606c6409b7e390c0c904523b1b"),
                    Sp("source.spm", ChineseSp), Sp("target.spm", JapaneseSp) },
                "ja-zh" => new[] {
                    Marian("encoder_model.onnx", 52721400, "53947d449e874d9bebbb4ab82c95f2617438af46a94f5c7bf17805a24ada7f5a"),
                    Marian("decoder_model.onnx", 92841154, "209264b3d7b43e19ee479d13305f69a00732ac7effcd3ea75ba67425e2858c8b"),
                    Sp("source.spm", JapaneseSp), Sp("target.spm", ChineseSp) },
                "yue-zh" => new[] { new Asset(HyFile, 1133080512, "4383ac0c3c8e476de98ff979c2a3f069f8c4fb385e7860cf2d28da896cc477c7",
                    Hf(HyRepository + HyFile)
                        .Append("https://modelscope.cn/models/Tencent-Hunyuan/HY-MT1.5-1.8B-GGUF/resolve/master/" + HyFile)
                        .Concat(Hf("zanish-labs/HY-MT1.5-1.8B-GGUF/resolve/main/" + HyFile))
                        .Append("https://registry.ollama.ai/v2/Dreagonmon/hy-mt1.5/blobs/sha256:4383ac0c3c8e476de98ff979c2a3f069f8c4fb385e7860cf2d28da896cc477c7")
                        .ToArray()) },
                _ => throw new ArgumentOutOfRangeException(nameof(direction))
            };

            // 追加镜像时保留原文件的大小和 SHA-256。
            string manifest = Path.Combine(AppPaths.Runtime, "components", "translation", "sources.json");
            if (!File.Exists(manifest)) manifest = Path.Combine(AppPaths.State, "translation-sources.json");
            if (!File.Exists(manifest)) return items;
            using var json = JsonDocument.Parse(File.ReadAllText(manifest));
            return items.Select(item =>
            {
                if (!json.RootElement.TryGetProperty(direction + "/" + item.Path, out var sources)) return item;
                return item with { Sources = item.Sources.Concat(sources.EnumerateArray()
                    .Select(entry => entry.GetString()).Where(url => Uri.TryCreate(url, UriKind.Absolute, out var uri)
                        && uri.Scheme == Uri.UriSchemeHttps && String.IsNullOrEmpty(uri.UserInfo))).Distinct().Take(12).ToArray() };
            }).ToArray();
        }
    }
}
