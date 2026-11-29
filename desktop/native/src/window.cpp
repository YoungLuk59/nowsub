#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#define UNICODE
#define _UNICODE
#include <windows.h>
#include <windowsx.h>
#include <dcomp.h>
#include <commdlg.h>
#include <shellapi.h>
#include <shlwapi.h>
#include <wrl.h>
#include <WebView2.h>
#include <algorithm>
#include <atomic>
#include <cstring>
#include <set>
#include <string>

using Microsoft::WRL::Callback;
using Microsoft::WRL::ComPtr;

extern "C" void ns_message(void*, int, const char*);
extern "C" void ns_drain(void*);
extern "C" void ns_restart(void*);
extern "C" void ns_import(void*, const char*);
extern "C" const unsigned char* ns_asset(const char*, size_t*);

namespace {
constexpr UINT Wake = WM_APP + 1, Tray = WM_APP + 2, ImportSkin = WM_APP + 3;
constexpr wchar_t Origin[] = L"https://app.nowsub.invalid";
constexpr wchar_t ClassName[] = L"NowSub.ChromeCaption";
std::atomic<HWND> wake_window;

std::wstring wide(const char* value) {
    if (!value || !*value) return {};
    int size = MultiByteToWideChar(CP_UTF8, 0, value, -1, nullptr, 0);
    if (size < 1) return {};
    std::wstring out(size, L'\0');
    MultiByteToWideChar(CP_UTF8, 0, value, -1, out.data(), size);
    out.pop_back();
    return out;
}

std::string utf8(const wchar_t* value) {
    if (!value || !*value) return {};
    int size = WideCharToMultiByte(CP_UTF8, 0, value, -1, nullptr, 0, nullptr, nullptr);
    if (size < 1) return {};
    std::string out(size, '\0');
    WideCharToMultiByte(CP_UTF8, 0, value, -1, out.data(), size, nullptr, nullptr);
    out.pop_back();
    return out;
}

struct Host;
struct View {
    Host* host{};
    int mode{};
    HWND hwnd{};
    unsigned generation{};
    bool wanted{}, ready{}, pending{};
    bool locked{}, through{};
    ComPtr<ICoreWebView2Controller> controller;
    ComPtr<ICoreWebView2CompositionController> composition;
    ComPtr<ICoreWebView2> web;
    ComPtr<IDCompositionDevice> device;
    ComPtr<IDCompositionTarget> target;
    ComPtr<IDCompositionVisual> visual;
    std::wstring document() const {
        return std::wstring(Origin) + L"/index.html?view=" + (mode ? L"settings" : L"caption");
    }
    void resize() {
        RECT rect{};
        if (controller && GetClientRect(hwnd, &rect)) controller->put_Bounds(rect);
    }
    void release() {
        ++generation;
        pending = ready = false;
        if (composition) composition->put_RootVisualTarget(nullptr);
        if (controller) controller->Close();
        web.Reset();
        composition.Reset();
        controller.Reset();
        if (target) target->SetRoot(nullptr);
        if (device) device->Commit();
        visual.Reset();
        target.Reset();
        device.Reset();
    }
    void hide() {
        ShowWindow(hwnd, SW_HIDE);
        wanted = false;
        release();
    }
};

struct Host {
    void* app{};
    HWND dispatch{};
    bool standalone{}, owns_service{}, exiting{}, hover_dismissed{};
    std::wstring runtime, state, profile;
    View caption, settings;
    ComPtr<ICoreWebView2Environment> environment;
    NOTIFYICONDATAW tray{};
    Host() { caption.host = settings.host = this; settings.mode = 1; }
    void open(View& view, bool active);
    void start(View& view);
    HRESULT init(View& view, unsigned serial, ICoreWebView2Controller*, ICoreWebView2CompositionController*);
    void menu();
    void exit() {
        if (exiting) return;
        exiting = true;
        wake_window.store(nullptr);
        KillTimer(dispatch, 1);
        Shell_NotifyIconW(NIM_DELETE, &tray);
        caption.hide();
        settings.hide();
        PostQuitMessage(0);
    }
    void error(HRESULT code) {
        if (exiting) return;
        wchar_t message[160];
        swprintf_s(message, L"无法打开实时字幕界面，请检查 Microsoft Edge WebView2 运行时。\n错误 0x%08X", static_cast<unsigned>(code));
        MessageBoxW(caption.hwnd, message, L"NowSub", MB_OK | MB_ICONERROR);
    }
};

LRESULT CALLBACK window_proc(HWND hwnd, UINT message, WPARAM wparam, LPARAM lparam) {
    if (message == WM_NCCREATE) {
        auto view = static_cast<View*>(reinterpret_cast<CREATESTRUCTW*>(lparam)->lpCreateParams);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, reinterpret_cast<LONG_PTR>(view));
        view->hwnd = hwnd;
    }
    auto view = reinterpret_cast<View*>(GetWindowLongPtrW(hwnd, GWLP_USERDATA));
    if (!view) return DefWindowProcW(hwnd, message, wparam, lparam);
    auto& host = *view->host;
    switch (message) {
    case WM_ERASEBKGND: return 1;
    case WM_SIZE: view->resize(); return 0;
    case WM_MOVE:
        if (view->controller) view->controller->NotifyParentWindowPositionChanged();
        if (!view->mode && !host.standalone && host.settings.wanted)
            host.open(host.settings, false);
        return 0;
    case WM_DPICHANGED: {
        auto r = reinterpret_cast<const RECT*>(lparam);
        SetWindowPos(hwnd, nullptr, r->left, r->top, r->right-r->left, r->bottom-r->top, SWP_NOACTIVATE | SWP_NOZORDER);
        return 0;
    }
    case WM_CLOSE:
        if (view->mode || host.standalone) {
            if (view->mode) host.hover_dismissed = true;
            view->hide();
        } else host.exit();
        return 0;
    case WM_KEYDOWN:
        if (!view->mode && (wparam == VK_TAB || wparam == VK_SPACE)) { host.open(host.settings, true); return 0; }
        break;
    case WM_NCHITTEST:
        if (!view->mode) {
            if (view->through) return HTTRANSPARENT;
            if (!view->locked && !(GetWindowLongPtrW(hwnd, GWL_STYLE) & WS_CAPTION)) {
                RECT r{};
                GetWindowRect(hwnd, &r);
                const int x = GET_X_LPARAM(lparam), y = GET_Y_LPARAM(lparam);
                const int edge = MulDiv(7, GetDpiForWindow(hwnd), 96);
                const bool left = x < r.left + edge, right = x >= r.right - edge;
                const bool top = y < r.top + edge, bottom = y >= r.bottom - edge;
                if (left) return top ? HTTOPLEFT : bottom ? HTBOTTOMLEFT : HTLEFT;
                if (right) return top ? HTTOPRIGHT : bottom ? HTBOTTOMRIGHT : HTRIGHT;
                if (top || bottom) return top ? HTTOP : HTBOTTOM;
            }
        }
        break;
    case WM_SYSCOMMAND:
        if (!view->mode && view->locked && ((wparam & 0xfff0) == SC_MOVE || (wparam & 0xfff0) == SC_SIZE))
            return 0;
        break;
    case WM_RBUTTONUP:
    case WM_NCRBUTTONUP:
    case WM_CONTEXTMENU: host.menu(); return 0;
    case WM_LBUTTONDOWN:
        if (!view->mode && !view->locked) {
            POINT p{};
            GetCursorPos(&p);
            SendMessageW(hwnd, WM_NCLBUTTONDOWN, HTCAPTION, MAKELPARAM(p.x, p.y));
            return 0;
        }
        break;
    }
    return DefWindowProcW(hwnd, message, wparam, lparam);
}

LRESULT CALLBACK dispatch_proc(HWND hwnd, UINT message, WPARAM wparam, LPARAM lparam) {
    if (message == WM_NCCREATE)
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, reinterpret_cast<LONG_PTR>(reinterpret_cast<CREATESTRUCTW*>(lparam)->lpCreateParams));
    auto host = reinterpret_cast<Host*>(GetWindowLongPtrW(hwnd, GWLP_USERDATA));
    if (!host) return DefWindowProcW(hwnd, message, wparam, lparam);
    switch (message) {
    case Wake: ns_drain(host->app); return 0;
    case ImportSkin: {
        wchar_t file[32768]{};
        OPENFILENAMEW dialog{};
        dialog.lStructSize = sizeof(dialog);
        dialog.hwndOwner = host->settings.hwnd;
        dialog.lpstrFilter = L"NowSub 皮肤 (*.skin.nowsub)\0*.skin.nowsub\0";
        dialog.lpstrFile = file;
        dialog.nMaxFile = _countof(file);
        dialog.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;
        if (GetOpenFileNameW(&dialog)) ns_import(host->app, utf8(file).c_str());
        return 0;
    }
    case Tray:
        if (lparam == WM_RBUTTONUP) host->menu();
        if (lparam == WM_LBUTTONUP) {
            if (host->caption.wanted) host->caption.hide(); else host->open(host->caption, true);
        }
        return 0;
    case WM_TIMER:
        if (!host->standalone && host->caption.wanted) {
            POINT cursor{};
            RECT rect{}, settings{};
            GetCursorPos(&cursor);
            GetWindowRect(host->caption.hwnd, &rect);
            GetWindowRect(host->settings.hwnd, &settings);
            if (PtInRect(&rect, cursor)) {
                if (!host->hover_dismissed && !host->settings.wanted && GetForegroundWindow() == host->caption.hwnd)
                    host->open(host->settings, false);
            } else {
                if (host->settings.wanted && !PtInRect(&settings, cursor) && GetForegroundWindow() != host->settings.hwnd)
                    host->settings.hide();
                host->hover_dismissed = false;
            }
        }
        return 0;
    case WM_CLOSE: host->exit(); return 0;
    }
    return DefWindowProcW(hwnd, message, wparam, lparam);
}

void Host::menu() {
    HMENU items = CreatePopupMenu();
    AppendMenuW(items, MF_STRING, 1, caption.wanted ? L"隐藏实时字幕" : L"显示实时字幕");
    AppendMenuW(items, MF_STRING, 2, L"设置");
    AppendMenuW(items, MF_SEPARATOR, 0, nullptr);
    AppendMenuW(items, MF_STRING | (owns_service ? 0 : MF_GRAYED), 3, L"重启服务");
    AppendMenuW(items, MF_STRING, 4, L"打开程序目录");
    AppendMenuW(items, MF_STRING, 5, L"打开配置目录");
    AppendMenuW(items, MF_SEPARATOR, 0, nullptr);
    AppendMenuW(items, MF_STRING, 6, L"退出 NowSub");
    POINT p{};
    GetCursorPos(&p);
    HWND owner = caption.wanted ? caption.hwnd : dispatch;
    SetForegroundWindow(owner);
    UINT command = TrackPopupMenu(items, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, p.x, p.y, 0, owner, nullptr);
    DestroyMenu(items);
    PostMessageW(owner, WM_NULL, 0, 0);
    if (command == 1) { if (caption.wanted) caption.hide(); else open(caption, true); }
    if (command == 2) { hover_dismissed = false; open(settings, true); }
    if (command == 3 && owns_service) ns_restart(app);
    if (command == 4 || command == 5)
        ShellExecuteW(owner, L"open", (command == 4 ? runtime : state).c_str(), nullptr, nullptr, SW_SHOWNORMAL);
    if (command == 6) exit();
}

void Host::open(View& view, bool active) {
    if (exiting || !view.hwnd) return;
    if (view.mode && !standalone && caption.wanted) {
        RECT anchor{};
        GetWindowRect(caption.hwnd, &anchor);
        const UINT dpi = GetDpiForWindow(caption.hwnd);
        const int width = MulDiv(860, dpi, 96), height = MulDiv(720, dpi, 96);
        MONITORINFO monitor{sizeof(monitor)};
        GetMonitorInfoW(MonitorFromWindow(caption.hwnd, MONITOR_DEFAULTTONEAREST), &monitor);
        const auto work = monitor.rcWork;
        const int x = std::clamp<int>(anchor.left + ((anchor.right-anchor.left)-width)/2, work.left, std::max<int>(work.left, work.right-width));
        const int y = std::clamp<int>(anchor.top+10, work.top, std::max<int>(work.top, work.bottom-height));
        SetWindowPos(view.hwnd, HWND_TOP, x, y, width, height, SWP_NOACTIVATE);
    }
    if (!view.wanted) {
        view.wanted = true;
        ShowWindow(view.hwnd, active ? SW_SHOWNORMAL : SW_SHOWNOACTIVATE);
        start(view);
    }
    if (active) SetForegroundWindow(view.hwnd);
}

void Host::start(View& view) {
    if (!environment || !view.wanted || view.controller || view.pending || exiting) return;
    view.pending = true;
    const unsigned serial = ++view.generation;
    HRESULT hr;
    if (!view.mode) {
        ComPtr<ICoreWebView2Environment3> version;
        hr = environment.As(&version);
        if (SUCCEEDED(hr)) hr = version->CreateCoreWebView2CompositionController(view.hwnd,
            Callback<ICoreWebView2CreateCoreWebView2CompositionControllerCompletedHandler>(
                [this, &view, serial](HRESULT result, ICoreWebView2CompositionController* comp) {
                    ComPtr<ICoreWebView2Controller> control;
                    if (SUCCEEDED(result) && comp) result = comp->QueryInterface(IID_PPV_ARGS(&control));
                    if (SUCCEEDED(result) && control) result = init(view, serial, control.Get(), comp);
                    if (FAILED(result) && view.generation == serial) { view.hide(); error(result); }
                    return S_OK;
                }).Get());
    } else {
        hr = environment->CreateCoreWebView2Controller(view.hwnd,
            Callback<ICoreWebView2CreateCoreWebView2ControllerCompletedHandler>(
                [this, &view, serial](HRESULT result, ICoreWebView2Controller* control) {
                    if (SUCCEEDED(result) && control) result = init(view, serial, control, nullptr);
                    if (FAILED(result) && view.generation == serial) { view.hide(); error(result); }
                    return S_OK;
                }).Get());
    }
    if (FAILED(hr)) { view.hide(); error(hr); }
}

HRESULT Host::init(View& view, unsigned serial, ICoreWebView2Controller* control, ICoreWebView2CompositionController* comp) {
    if (exiting || serial != view.generation || !view.wanted) { control->Close(); return S_OK; }
    view.pending = false;
    view.controller = control;
    view.composition = comp;
    ComPtr<ICoreWebView2Controller2> color;
    if (SUCCEEDED(view.controller.As(&color))) {
        color->put_DefaultBackgroundColor(view.mode ? COREWEBVIEW2_COLOR{255,24,24,24} : COREWEBVIEW2_COLOR{0,0,0,0});
    }
    if (comp) {
        HRESULT hr = DCompositionCreateDevice(nullptr, IID_PPV_ARGS(&view.device));
        if (FAILED(hr)) return hr;
        if (FAILED(hr = view.device->CreateTargetForHwnd(view.hwnd, TRUE, &view.target))) return hr;
        if (FAILED(hr = view.device->CreateVisual(&view.visual))) return hr;
        if (FAILED(hr = view.target->SetRoot(view.visual.Get()))) return hr;
        if (FAILED(hr = comp->put_RootVisualTarget(view.visual.Get()))) return hr;
        if (FAILED(hr = view.device->Commit())) return hr;
    }
    HRESULT hr = control->get_CoreWebView2(&view.web);
    if (FAILED(hr)) return hr;
    ComPtr<ICoreWebView2Settings> flags;
    if (SUCCEEDED(view.web->get_Settings(&flags))) {
        flags->put_AreHostObjectsAllowed(FALSE);
        flags->put_AreDefaultContextMenusEnabled(FALSE);
        flags->put_AreDevToolsEnabled(FALSE);
        flags->put_IsStatusBarEnabled(FALSE);
        ComPtr<ICoreWebView2Settings3> shortcuts;
        if (SUCCEEDED(flags.As(&shortcuts))) shortcuts->put_AreBrowserAcceleratorKeysEnabled(FALSE);
    }
    EventRegistrationToken token{};
    const auto document = view.document();
    view.web->add_NavigationStarting(Callback<ICoreWebView2NavigationStartingEventHandler>(
        [document, &view](ICoreWebView2*, ICoreWebView2NavigationStartingEventArgs* args) {
            LPWSTR uri{};
            if (SUCCEEDED(args->get_Uri(&uri))) {
                const bool same = uri && document == uri;
                args->put_Cancel(!same);
                if (same) view.ready = false;
                CoTaskMemFree(uri);
            }
            return S_OK;
        }).Get(), &token);
    view.web->add_NewWindowRequested(Callback<ICoreWebView2NewWindowRequestedEventHandler>(
        [](ICoreWebView2*, ICoreWebView2NewWindowRequestedEventArgs* args) { return args->put_Handled(TRUE); }).Get(), &token);
    view.web->add_PermissionRequested(Callback<ICoreWebView2PermissionRequestedEventHandler>(
        [](ICoreWebView2*, ICoreWebView2PermissionRequestedEventArgs* args) {
            return args->put_State(COREWEBVIEW2_PERMISSION_STATE_DENY);
        }).Get(), &token);
    ComPtr<ICoreWebView2_4> downloads;
    if (SUCCEEDED(view.web.As(&downloads)))
        downloads->add_DownloadStarting(Callback<ICoreWebView2DownloadStartingEventHandler>(
            [](ICoreWebView2*, ICoreWebView2DownloadStartingEventArgs* args) { return args->put_Cancel(TRUE); }).Get(), &token);
    view.web->AddWebResourceRequestedFilter(L"https://app.nowsub.invalid/*", COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL);
    view.web->add_WebResourceRequested(Callback<ICoreWebView2WebResourceRequestedEventHandler>(
        [this](ICoreWebView2*, ICoreWebView2WebResourceRequestedEventArgs* args) {
            ComPtr<ICoreWebView2WebResourceRequest> request;
            LPWSTR raw{};
            if (FAILED(args->get_Request(&request)) || FAILED(request->get_Uri(&raw))) return S_OK;
            std::string uri = utf8(raw);
            CoTaskMemFree(raw);
            const std::string prefix = "https://app.nowsub.invalid";
            if (uri.compare(0, prefix.size(), prefix) != 0) return S_OK;
            auto path = uri.substr(prefix.size());
            if (auto query = path.find('?'); query != std::string::npos) path.resize(query);
            size_t size{};
            const auto bytes = ns_asset(path.c_str(), &size);
            ComPtr<IStream> stream;
            if (bytes) stream.Attach(SHCreateMemStream(bytes, static_cast<UINT>(size)));
            auto ext = path.substr(path.find_last_of('.') == std::string::npos ? path.size() : path.find_last_of('.'));
            const wchar_t* mime = ext == ".mjs" ? L"text/javascript; charset=utf-8"
                : ext == ".css" ? L"text/css; charset=utf-8" : ext == ".svg" ? L"image/svg+xml"
                : ext == ".png" ? L"image/png" : L"text/html; charset=utf-8";
            std::wstring headers = L"Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n"
                L"Content-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self'; base-uri 'none'; form-action 'none'\r\nContent-Type: ";
            headers += mime;
            ComPtr<ICoreWebView2WebResourceResponse> response;
            if (SUCCEEDED(environment->CreateWebResourceResponse(stream.Get(), bytes ? 200 : 404, bytes ? L"OK" : L"Not Found", headers.c_str(), &response)))
                args->put_Response(response.Get());
            return S_OK;
        }).Get(), &token);
    view.web->add_WebMessageReceived(Callback<ICoreWebView2WebMessageReceivedEventHandler>(
        [this, &view, document](ICoreWebView2*, ICoreWebView2WebMessageReceivedEventArgs* args) {
            LPWSTR source{}, message{};
            if (SUCCEEDED(args->get_Source(&source)) && source && document == source
                && SUCCEEDED(args->get_WebMessageAsJson(&message)) && message && wcslen(message) <= 16384)
                ns_message(app, view.mode, utf8(message).c_str());
            CoTaskMemFree(source);
            CoTaskMemFree(message);
            return S_OK;
        }).Get(), &token);
    size_t bridge_size{};
    auto bridge = ns_asset("/desktop-bridge", &bridge_size);
    auto script = wide(std::string(reinterpret_cast<const char*>(bridge), bridge_size).c_str());
    view.resize();
    control->put_IsVisible(TRUE);
    return view.web->AddScriptToExecuteOnDocumentCreated(script.c_str(),
        Callback<ICoreWebView2AddScriptToExecuteOnDocumentCreatedCompletedHandler>(
            [&view, serial, document](HRESULT result, LPCWSTR) {
                if (SUCCEEDED(result) && view.generation == serial && view.web) view.web->Navigate(document.c_str());
                return S_OK;
            }).Get());
}

void center(HWND hwnd, int width, int logical_height) {
    RECT area{};
    SystemParametersInfoW(SPI_GETWORKAREA, 0, &area, 0);
    const UINT dpi = GetDpiForWindow(hwnd);
    width = MulDiv(width, dpi, 96);
    const int height = MulDiv(logical_height, dpi, 96);
    SetWindowPos(hwnd, nullptr, (area.left+area.right-width)/2, (area.top+area.bottom-height)/2,
        width, height, SWP_NOACTIVATE | SWP_NOZORDER);
}
}

static Host* running{};
extern "C" void ns_wake() { if (auto hwnd = wake_window.load()) PostMessageW(hwnd, Wake, 0, 0); }

extern "C" int ns_run(void* app, const char* runtime, const char* state, bool standalone, bool owns) {
    if (FAILED(CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED))) return 1;
    {
        Host host;
        host.app = app;
        host.runtime = wide(runtime);
        host.state = wide(state);
        host.profile = host.state + L"\\webview2";
        host.standalone = standalone;
        host.owns_service = owns;
        HINSTANCE module = GetModuleHandleW(nullptr);
        HICON icon = LoadIconW(module, MAKEINTRESOURCEW(1));
        WNDCLASSW window{};
        window.hInstance = module;
        window.lpfnWndProc = window_proc;
        window.hIcon = icon;
        window.hCursor = LoadCursorW(nullptr, IDC_ARROW);
        window.lpszClassName = ClassName;
        RegisterClassW(&window);
        window.lpfnWndProc = dispatch_proc;
        window.lpszClassName = L"NowSub.Tray";
        RegisterClassW(&window);
        host.dispatch = CreateWindowW(L"NowSub.Tray", L"NowSub", WS_POPUP, 0, 0, 0, 0, nullptr, nullptr, module, &host);
        host.caption.hwnd = CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP | WS_EX_APPWINDOW, ClassName,
            L"NowSub 实时字幕", WS_POPUP, 0, 0, 900, 300, nullptr, nullptr, module, &host.caption);
        host.settings.hwnd = CreateWindowExW(WS_EX_TOOLWINDOW, ClassName,
            L"实时字幕设置", WS_POPUP, 0, 0, 900, 300, nullptr, nullptr, module, &host.settings);
        if (!host.dispatch || !host.caption.hwnd || !host.settings.hwnd) {
            CoUninitialize();
            return 1;
        }
        center(host.caption.hwnd, 900, 300);
        center(host.settings.hwnd, 860, 720);
        running = &host;
        wake_window.store(host.dispatch);
        if (standalone) {
            host.tray.cbSize = sizeof(host.tray);
            host.tray.hWnd = host.dispatch;
            host.tray.uID = 1;
            host.tray.uFlags = NIF_ICON | NIF_TIP | NIF_MESSAGE;
            host.tray.uCallbackMessage = Tray;
            host.tray.hIcon = icon;
            wcscpy_s(host.tray.szTip, L"NowSub 实时字幕");
            Shell_NotifyIconW(NIM_ADD, &host.tray);
        } else {
            host.open(host.caption, true);
            SetTimer(host.dispatch, 1, 25, nullptr);
        }
        HRESULT hr = CreateCoreWebView2EnvironmentWithOptions(nullptr, host.profile.c_str(), nullptr,
            Callback<ICoreWebView2CreateCoreWebView2EnvironmentCompletedHandler>(
                [&host](HRESULT result, ICoreWebView2Environment* env) {
                    if (SUCCEEDED(result) && env) {
                        host.environment = env;
                        host.start(host.caption);
                        host.start(host.settings);
                    } else { host.error(result); host.exit(); }
                    return S_OK;
                }).Get());
        if (FAILED(hr)) { host.error(hr); host.exit(); }
        ns_drain(app);
        MSG msg{};
        while (GetMessageW(&msg, nullptr, 0, 0) > 0) {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        running = nullptr;
        wake_window.store(nullptr);
        DestroyWindow(host.settings.hwnd);
        DestroyWindow(host.caption.hwnd);
        DestroyWindow(host.dispatch);
    }
    CoUninitialize();
    return 0;
}

extern "C" void ns_post(int mode, const char* json, bool event) {
    if (!running) return;
    for (auto view : {&running->caption, &running->settings}) {
        if (view->web && (mode == -1 || mode == view->mode) && (!event || view->ready))
            view->web->PostWebMessageAsJson(wide(json).c_str());
    }
}

extern "C" void ns_ready(int mode) {
    if (running) (mode ? running->settings : running->caption).ready = true;
}

extern "C" void ns_caption_options(bool frame, bool taskbar, bool locked, bool through) {
    if (!running) return;
    auto& view = running->caption;
    view.locked = locked;
    view.through = through;
    const auto oldStyle = GetWindowLongPtrW(view.hwnd, GWL_STYLE);
    const auto oldEx = GetWindowLongPtrW(view.hwnd, GWL_EXSTYLE);
    auto style = oldStyle & ~(WS_OVERLAPPEDWINDOW | WS_POPUP);
    style |= frame ? (WS_OVERLAPPEDWINDOW & ~(locked ? WS_THICKFRAME | WS_MAXIMIZEBOX : 0)) : WS_POPUP;
    auto extended = oldEx & ~(WS_EX_APPWINDOW | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT);
    extended |= taskbar ? WS_EX_APPWINDOW : WS_EX_TOOLWINDOW;
    if (through) extended |= WS_EX_TRANSPARENT;
    if (oldStyle == style && oldEx == extended) return;
    SetWindowLongPtrW(view.hwnd, GWL_STYLE, style);
    SetWindowLongPtrW(view.hwnd, GWL_EXSTYLE, extended);
    SetWindowPos(view.hwnd, nullptr, 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
}

extern "C" void ns_window(int mode, int command, const char* text) {
    if (!running) return;
    auto& view = mode ? running->settings : running->caption;
    if (command == 0) PostMessageW(view.hwnd, WM_CLOSE, 0, 0);
    if (command == 1) running->open(running->settings, true);
    if (command == 2 && (GetKeyState(VK_LBUTTON) & 0x8000)) {
        POINT point{}; GetCursorPos(&point);
        PostMessageW(view.hwnd, WM_NCLBUTTONDOWN, HTCAPTION, MAKELPARAM(point.x, point.y));
    }
    if (command == 3) ShellExecuteW(view.hwnd, L"open", wide(text).c_str(), nullptr, nullptr, SW_SHOWNORMAL);
    if (command == 4 && OpenClipboard(view.hwnd)) {
        auto s = wide(text);
        auto size = (s.size()+1)*sizeof(wchar_t);
        if (auto block = GlobalAlloc(GMEM_MOVEABLE, size)) {
            if (auto data = GlobalLock(block)) {
                memcpy(data, s.c_str(), size);
                GlobalUnlock(block);
                if (!EmptyClipboard() || !SetClipboardData(CF_UNICODETEXT, block)) GlobalFree(block);
            } else GlobalFree(block);
        }
        CloseClipboard();
    }
    if (command == 5) PostMessageW(running->dispatch, ImportSkin, 0, 0);
}

extern "C" const char* ns_fonts() {
    static std::string list;
    std::set<std::wstring> fonts;
    LOGFONTW filter{};
    filter.lfCharSet = DEFAULT_CHARSET;
    HDC dc = GetDC(nullptr);
    EnumFontFamiliesExW(dc, &filter, [](const LOGFONTW* font, const TEXTMETRICW*, DWORD, LPARAM storage) -> int {
        if (font->lfFaceName[0] != L'@') reinterpret_cast<std::set<std::wstring>*>(storage)->insert(font->lfFaceName);
        return 1;
    }, reinterpret_cast<LPARAM>(&fonts), 0);
    ReleaseDC(nullptr, dc);
    list.clear();
    for (auto& font : fonts) { list += utf8(font.c_str()); list += '\n'; }
    return list.c_str();
}

extern "C" void ns_error(const char* message) {
    MessageBoxW(nullptr, wide(message).c_str(), L"NowSub 实时字幕", MB_OK | MB_ICONERROR);
}
