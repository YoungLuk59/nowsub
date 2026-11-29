using System;
using System.IO;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text.Json;
using System.Threading.Tasks;
using Microsoft.Web.WebView2.Core;
using Microsoft.Web.WebView2.Wpf;

namespace NowSub.Desktop
{
    internal sealed class DesktopWeb : IDisposable
    {
        internal const string Origin = "https://app.nowsub.invalid";
        internal const string SourceOrigin = "https://nowsub.magiconch.com";
        private const string ResourcePrefix = "NowSub.Web/";
        private const string ResourceHeaders = "Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n"
            + "Content-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; "
            + "img-src 'self' data:; font-src 'self'; base-uri 'none'; form-action 'none'\r\n";

        private readonly WebView2CompositionControl control = new();
        private readonly string document;
        private readonly Func<string, JsonElement, object> invoke;
        private bool disposed;
        private bool accessible;

        public DesktopWeb(string view, bool transparent, Func<string, JsonElement, object> invoke)
        {
            document = $"{Origin}/index.html?view={view}";
            this.invoke = invoke;
            control.DefaultBackgroundColor = transparent ? System.Drawing.Color.FromArgb(0, 0, 0, 0)
                : System.Drawing.Color.FromArgb(24, 24, 24);
        }

        internal WebView2CompositionControl Control => control;

        internal static Task<CoreWebView2Environment> CreateEnvironment() =>
            CoreWebView2Environment.CreateAsync(userDataFolder: Path.Combine(AppPaths.State, "webview2"));

        internal async Task Initialize(CoreWebView2Environment environment)
        {
            if (disposed) return;
            await control.EnsureCoreWebView2Async(environment);
            if (disposed) return;
            CoreWebView2 web = control.CoreWebView2;
            web.Settings.AreHostObjectsAllowed = false;
            web.Settings.AreDefaultContextMenusEnabled = false;
            web.Settings.AreDevToolsEnabled = false;
            web.Settings.AreBrowserAcceleratorKeysEnabled = false;
            web.Settings.IsStatusBarEnabled = false;
            web.NavigationStarting += (_, args) =>
            {
                args.Cancel = !String.Equals(args.Uri, document, StringComparison.Ordinal);
                if (!args.Cancel) accessible = false;
            };
            web.NewWindowRequested += (_, args) => args.Handled = true;
            web.PermissionRequested += (_, args) => args.State = CoreWebView2PermissionState.Deny;
            web.DownloadStarting += (_, args) => args.Cancel = true;
            web.AddWebResourceRequestedFilter(Origin + "/*", CoreWebView2WebResourceContext.All,
                CoreWebView2WebResourceRequestSourceKinds.All);
            web.WebResourceRequested += (_, args) =>
            {
                string path = new Uri(args.Request.Uri).AbsolutePath;
                Stream asset = OpenAsset(path);
                string mime = path.EndsWith(".mjs", StringComparison.Ordinal) ? "text/javascript; charset=utf-8"
                    : path.EndsWith(".css", StringComparison.Ordinal) ? "text/css; charset=utf-8"
                    : path.EndsWith(".png", StringComparison.Ordinal) ? "image/png"
                    : path.EndsWith(".svg", StringComparison.Ordinal) ? "image/svg+xml"
                    : "text/html; charset=utf-8";
                args.Response = asset == null
                    ? environment.CreateWebResourceResponse(null, 404, "Not Found", ResourceHeaders)
                    : environment.CreateWebResourceResponse(asset, 200, "OK", ResourceHeaders + "Content-Type: " + mime);
            };
            web.WebMessageReceived += (_, args) =>
            {
                if (!String.Equals(args.Source, document, StringComparison.Ordinal) || args.WebMessageAsJson.Length > 16_384) return;
                try
                {
                    using var request = JsonDocument.Parse(args.WebMessageAsJson, new JsonDocumentOptions { MaxDepth = 8 });
                    JsonElement root = request.RootElement;
                    if (root.ValueKind != JsonValueKind.Object ||
                        !root.TryGetProperty("id", out var id) || id.ValueKind != JsonValueKind.Number || !id.TryGetInt32(out int number) || number < 1 ||
                        !root.TryGetProperty("method", out var method) || method.ValueKind != JsonValueKind.String) return;
                    try
                    {
                        if (method.GetString() == "getState") accessible = true;
                        object data = invoke(method.GetString(), root.TryGetProperty("arg", out var arg) ? arg : default);
                        web.PostWebMessageAsJson(JsonSerializer.Serialize(new { kind = "reply", id = number, data }));
                    }
                    catch (Exception error) when (error is ArgumentException or IOException or UnauthorizedAccessException
                        or InvalidOperationException or ExternalException)
                    {
                        web.PostWebMessageAsJson(JsonSerializer.Serialize(new { kind = "reply", id = number, error = error.Message }));
                    }
                }
                catch (JsonException) { }
            };
            await web.AddScriptToExecuteOnDocumentCreatedAsync(Bridge);
            if (!disposed) web.Navigate(document);
        }

        internal void Publish(JsonElement notice)
        {
            if (!disposed && accessible)
                control.CoreWebView2.PostWebMessageAsJson(JsonSerializer.Serialize(new { kind = "event", data = notice }));
        }

        internal static Stream OpenAsset(string path)
        {
            if (String.IsNullOrEmpty(path) || path[0] != '/' || path.Contains("..", StringComparison.Ordinal)
                || path.Contains('%') || path.Contains('\\'))
                return null;
            return Assembly.GetExecutingAssembly().GetManifestResourceStream(ResourcePrefix + path[1..]);
        }

        internal static string PublicAddress(Uri api, bool docs = false)
        {
            string endpoint = api.GetComponents(UriComponents.SchemeAndServer | UriComponents.Path, UriFormat.UriEscaped);
            return $"{SourceOrigin}/{(docs ? "api.html" : "")}?api={Uri.EscapeDataString(endpoint)}&port={api.Port}";
        }

        public void Dispose()
        {
            if (disposed) return;
            disposed = true;
            control.Dispose();
        }

        private const string Bridge = """
            (() => {
              if (window !== window.top || location.origin !== "https://app.nowsub.invalid") return;
              const pending = new Map();
              const listeners = new Set();
              let count = 0;
              chrome.webview.addEventListener("message", ({data: msg}) => {
                if (msg?.kind === "event") {
                  for (const listener of listeners) listener(msg.data);
                } else if (msg?.kind === "reply") {
                  const call = pending.get(msg.id);
                  if (!call) return;
                  pending.delete(msg.id);
                  if (msg.error) call.reject(new Error(msg.error));
                  else call.resolve(msg.data);
                }
              });
              const call = (method, arg = null) => new Promise((resolve, reject) => {
                const id = ++count;
                pending.set(id, {resolve, reject});
                chrome.webview.postMessage({id, method, arg});
              });
              const subscribe = (fn) => {
                if (typeof fn !== "function") throw new TypeError("listener");
                listeners.add(fn);
                return () => listeners.delete(fn);
              };
              Object.defineProperty(window, "nowsub", {value: Object.freeze({
                subscribe, getState: () => call("getState"), getFonts: () => call("getFonts"),
                setStyle: value => call("setStyle", value), setLanguage: value => call("setLanguage", value),
                getInputs: () => call("getInputs"), setInput: value => call("setInput", value),
                setTranslation: value => call("setTranslation", value), copySource: () => call("copySource"),
                openApiDocs: () => call("openApiDocs"), hideWindow: () => call("hideWindow"),
                showSettings: () => call("showSettings"), moveWindow: () => call("moveWindow")
              })});
            })();
            """;
    }
}
