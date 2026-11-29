#include <winsock2.h>
#include <windows.h>
#include "audcore_fx.h"
#include "audcore_fx_editor.h"
#include <algorithm>
#include <array>
#include <atomic>
#include <cstddef>
#include <cstring>
#include <filesystem>
#include <memory>
#include <mutex>
#include <string>
#include <string_view>
#include <thread>
#include <unordered_map>

namespace {
namespace fs = std::filesystem;
constexpr char code[] = "SUBTITLE";
constexpr char fuid[] = "730817AE51FC4734854DF8DF317646D2";
constexpr char definition[] = R"({"code":"SUBTITLE","vendor":"声核","label":{"zh-CN":"实时字幕","en":"Live Captions","ja":"字幕"},"fuid":"730817AE51FC4734854DF8DF317646D2","state":"SubtitleState","primary":"","sidechain":false,"parameters":[],"groups":[],"actions":[{"id":"open_subtitle","label":{"zh-CN":"打开实时字幕","en":"Open Captions","ja":"字幕を開く"}}],"visual":{"component":"none"}})";
constexpr uint32_t capacity = 1u << 19;
constexpr size_t mappingBytes = 256 + size_t(capacity) * 2 * sizeof(float);
constexpr float signature = 5829103.f;
static_assert(std::atomic<uint64_t>::is_always_lock_free);
static_assert(std::atomic<bool>::is_always_lock_free);

struct Header {
    uint32_t magic = 0x4D435041, version = 1, header = 256, format = 1;
    uint32_t rate = 0, channels = 1, sampleBytes = 4, frames = capacity;
    uint64_t reserved = 0;
    std::atomic<uint64_t> write{0}, sequence{0};
};
static_assert(offsetof(Header, write) == 40 && offsetof(Header, sequence) == 48);

struct Handle {
    HANDLE value = nullptr;
    ~Handle() { reset(); }
    Handle() = default;
    Handle(const Handle&) = delete;
    Handle& operator=(const Handle&) = delete;
    void reset(HANDLE next = nullptr) { if (value) CloseHandle(value); value = next; }
    bool running() const { return value && WaitForSingleObject(value, 0) == WAIT_TIMEOUT; }
};

HMODULE module() {
    HMODULE result = nullptr;
    GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
        reinterpret_cast<LPCWSTR>(&definition), &result);
    return result;
}

// 识别模型与运行库由 NowSub 单独安装，FX 只负责宿主取音和进程生命周期。
fs::path runtimeDirectory() {
    std::array<wchar_t, 32768> path{};
    const DWORD custom = GetEnvironmentVariableW(L"NOWSUB_HOME", path.data(), DWORD(path.size()));
    if (custom != 0 && custom < path.size()) return fs::path(path.data());
    const DWORD local = GetEnvironmentVariableW(L"LOCALAPPDATA", path.data(), DWORD(path.size()));
    if (!local || local >= path.size()) return {};
    return fs::path(path.data()) / L"NowSub" / L"runtime";
}

fs::path desktopExecutable(const fs::path& directory) {
    const auto installed = directory / L"nowsub.exe";
    if (fs::is_regular_file(installed)) return installed;
    constexpr std::wstring_view prefix = L"NowSub-v", suffix = L"-portable.exe";
    for (const auto& item : fs::directory_iterator(directory)) {
        const auto name = item.path().filename().wstring();
        if (item.is_regular_file() && name.size() > prefix.size() + suffix.size()
            && name.compare(0, prefix.size(), prefix) == 0
            && name.compare(name.size() - suffix.size(), suffix.size(), suffix) == 0) return item.path();
    }
    return {};
}

struct PortReservation {
    SOCKET socket = INVALID_SOCKET;
    ~PortReservation() { release(); }
    void release() { if (socket != INVALID_SOCKET) closesocket(socket); socket = INVALID_SOCKET; }
    uint16_t reserve() {
        socket = ::socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
        if (socket == INVALID_SOCKET) return 0;
        sockaddr_in addr{};
        addr.sin_family = AF_INET;
        addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
        int length = sizeof(addr);
        if (bind(socket, reinterpret_cast<sockaddr*>(&addr), length) || getsockname(socket, reinterpret_cast<sockaddr*>(&addr), &length)) return 0;
        return ntohs(addr.sin_port);
    }
};

bool startChild(const fs::path& file, const fs::path& directory, std::wstring arguments, HANDLE job, Handle& process) {
    std::wstring command = L"\"" + file.wstring() + L"\" " + arguments;
    STARTUPINFOW startup{};
    startup.cb = sizeof(startup);
    PROCESS_INFORMATION info{};
    if (!CreateProcessW(file.c_str(), command.data(), nullptr, nullptr, FALSE,
        CREATE_SUSPENDED | CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS, nullptr, directory.c_str(), &startup, &info)) return false;
    Handle thread;
    thread.reset(info.hThread);
    process.reset(info.hProcess);
    if (!AssignProcessToJobObject(job, process.value) || ResumeThread(thread.value) == DWORD(-1)) {
        TerminateProcess(process.value, 1);
        process.reset();
        return false;
    }
    return true;
}

struct Effect {
    uint32_t id = 0, maxFrames = 0;
    std::wstring mappingName;
    Handle mapping, job, preview;
    Header* header = nullptr;
    float* samples = nullptr;
    uint16_t apiPort = 0, sourcePort = 0;
    std::atomic<bool> starting{false}, ending{false};
    std::atomic<uint32_t> launchStatus{0};
    std::thread worker;

    ~Effect() {
        ending.store(true);
        if (worker.joinable()) worker.join();
        job.reset();
        if (header) UnmapViewOfFile(header);
    }

    bool openMapping() {
        mappingName = L"Local\\AudioCorePCM_SUBTITLE" + std::to_wstring(GetCurrentProcessId()) + L"X" + std::to_wstring(GetTickCount64()) + L"X" + std::to_wstring(id);
        mapping.reset(CreateFileMappingW(INVALID_HANDLE_VALUE, nullptr, PAGE_READWRITE, 0, DWORD(mappingBytes), mappingName.c_str()));
        if (!mapping.value || GetLastError() == ERROR_ALREADY_EXISTS) return false;
        void* view = MapViewOfFile(mapping.value, FILE_MAP_WRITE, 0, 0, mappingBytes);
        if (!view) return false;
        std::memset(view, 0, mappingBytes);
        header = new (view) Header;
        samples = reinterpret_cast<float*>(static_cast<char*>(view) + 256);
        return true;
    }

    bool launch() {
        const auto directory = runtimeDirectory();
        if (!directory.is_absolute() || ending.load() || !fs::is_directory(directory)
            || !fs::is_regular_file(directory / L"nowsub-core.exe")) return false;
        const auto desktop = desktopExecutable(directory);
        if (desktop.empty()) return false;
        if (preview.running()) return true;
        if (!job.value) {
            job.reset(CreateJobObjectW(nullptr, nullptr));
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION limits{};
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if (!job.value || !SetInformationJobObject(job.value, JobObjectExtendedLimitInformation, &limits, sizeof(limits))) {
                job.reset();
                return false;
            }
        }
        WSADATA ws{};
        if (WSAStartup(MAKEWORD(2, 2), &ws)) return false;
        {
            PortReservation api, source;
            apiPort = api.reserve();
            sourcePort = source.reserve();
        }
        WSACleanup();
        if (!apiPort || !sourcePort || ending.load()) return false;
        return startChild(desktop, directory, L"--host-input --api-port " + std::to_wstring(apiPort)
            + L" --source-port " + std::to_wstring(sourcePort) + L" --pcm-shared \"" + mappingName + L"\"", job.value, preview);
    }

    void open() {
        if (starting.exchange(true)) return;
        if (worker.joinable()) worker.join();
        try {
            worker = std::thread([this] {
                bool ok = false;
                try { ok = launch(); } catch (...) {}
                launchStatus.store(ok ? 1u : 2u);
                starting.store(false);
            });
        } catch (...) {
            launchStatus.store(2);
            starting.store(false);
        }
    }
};

std::mutex registryLock;
std::unordered_map<uint32_t, Effect*> registry;
uint32_t nextId = 0;

void* create() {
    try {
        auto effect = std::make_unique<Effect>();
        const std::lock_guard guard(registryLock);
        do { effect->id = ++nextId; } while (!effect->id || registry.count(effect->id));
        if (!effect->openMapping()) return nullptr;
        registry.emplace(effect->id, effect.get());
        return effect.release();
    } catch (...) { return nullptr; }
}

void destroy(void* value) {
    std::unique_ptr<Effect> effect(static_cast<Effect*>(value));
    if (!effect) return;
    const std::lock_guard guard(registryLock);
    registry.erase(effect->id);
}

int prepare(void* value, uint32_t rate, uint32_t frames, uint32_t channels, uint32_t* latency) {
    if (!value || !latency || rate < 8000 || rate > 384000 || !frames || channels < 1 || channels > 2) return 0;
    auto& effect = *static_cast<Effect*>(value);
    effect.maxFrames = frames;
    effect.header->sequence.fetch_add(1);
    effect.header->rate = rate;
    effect.header->channels = channels;
    effect.header->sequence.fetch_add(1);
    *latency = 0;
    return 1;
}

void process(void* value, float* audio, const float*, uint32_t frames, double) {
    if (!value || !audio || !frames) return;
    auto& effect = *static_cast<Effect*>(value);
    if (frames > effect.maxFrames) return;
    auto& header = *effect.header;
    const auto start = header.write.load(std::memory_order_relaxed);
    header.sequence.fetch_add(1);
    for (uint32_t frame = 0; frame < frames; ++frame) {
        const auto slot = ((start + frame) & (capacity - 1)) * header.channels;
        effect.samples[slot] = audio[size_t(frame) * 2];
        if (header.channels == 2) effect.samples[slot + 1] = audio[size_t(frame) * 2 + 1];
    }
    header.write.store(start + frames, std::memory_order_release);
    header.sequence.fetch_add(1);
}

float get(void*, uint32_t) { return 0; }
int set(void*, uint32_t, float) { return 0; }
uint32_t save(void*, uint8_t* data, uint32_t size) { if (data && size) data[0] = 1; return !data || size ? 1 : 0; }
int restore(void*, const uint8_t* data, uint32_t size) { return size == 0 || (size == 1 && data && data[0] == 1); }
void visualActive(void*, int) {}
uint32_t visual(void* value, float* data, uint32_t size) {
    if (!data || size < 4) return 0;
    const auto& effect = *static_cast<Effect*>(value);
    data[0] = signature;
    data[1] = float(effect.id & 0xffff);
    data[2] = float(effect.id >> 16);
    data[3] = float(effect.launchStatus.load());
    return 4;
}

struct Editor { HWND button = nullptr; WNDPROC base = nullptr; uint32_t id = 0, status = 0; };

LRESULT CALLBACK buttonWindow(HWND hwnd, UINT message, WPARAM w, LPARAM l) {
    auto* editor = reinterpret_cast<Editor*>(GetWindowLongPtrW(hwnd, GWLP_USERDATA));
    if (message == WM_LBUTTONUP || (message == WM_KEYUP && (w == VK_SPACE || w == VK_RETURN))) {
        const std::lock_guard guard(registryLock);
        const auto found = registry.find(editor->id);
        if (found != registry.end()) found->second->open();
    }
    return CallWindowProcW(editor->base, hwnd, message, w, l);
}

void* createEditor(void* parent, const double*, size_t, int32_t width, int32_t height, float, AudcoreFxEdit, void*) {
    try {
        auto editor = std::make_unique<Editor>();
        editor->button = CreateWindowExW(0, L"BUTTON", L"打开实时字幕", WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON,
            0, 0, width, height, static_cast<HWND>(parent), nullptr, module(), nullptr);
        if (!editor->button) return nullptr;
        SetWindowLongPtrW(editor->button, GWLP_USERDATA, reinterpret_cast<LONG_PTR>(editor.get()));
        editor->base = reinterpret_cast<WNDPROC>(SetWindowLongPtrW(editor->button, GWLP_WNDPROC, reinterpret_cast<LONG_PTR>(buttonWindow)));
        SendMessageW(editor->button, WM_SETFONT, reinterpret_cast<WPARAM>(GetStockObject(DEFAULT_GUI_FONT)), TRUE);
        return editor.release();
    } catch (...) { return nullptr; }
}

void destroyEditor(void* value) {
    std::unique_ptr<Editor> editor(static_cast<Editor*>(value));
    if (editor && IsWindow(editor->button)) DestroyWindow(editor->button);
}
void resizeEditor(void* value, int32_t width, int32_t height, float) {
    auto& editor = *static_cast<Editor*>(value);
    MoveWindow(editor.button, 0, 0, width, height, TRUE);
}
void parameter(void*, size_t, double) {}
void updateEditor(void* value, const float* data, size_t count) {
    if (!data || count != 4 || data[0] != signature) return;
    auto& editor = *static_cast<Editor*>(value);
    const uint32_t id = uint32_t(data[1]) | (uint32_t(data[2]) << 16);
    if (editor.id != id) editor.id = id;
    const auto status = uint32_t(data[3]);
    if (editor.status != status) {
        editor.status = status;
        SetWindowTextW(editor.button, status == 2 ? L"启动失败，点此重试" : L"打开实时字幕");
    }
}
void translate(void*, AudcoreFxTranslate, void*) {}

const AudcoreFxRack rack{sizeof(AudcoreFxRack), 2, code, fuid, NOWSUB_VERSION, create, destroy, prepare, process,
    get, set, save, restore, visualActive, visual};
const AudcoreFxEditor editor{sizeof(AudcoreFxEditor), 1, 280, 72, createEditor, destroyEditor, resizeEditor, parameter, updateEditor, translate};
}

extern "C" const AudcoreFxRack* audcore_fx_get_rack(uint32_t abi) { return abi == 2 ? &rack : nullptr; }
extern "C" const char* audcore_fx_get_definition(uint32_t abi, uint32_t* size) {
    if (abi != 1 || !size) return nullptr;
    *size = sizeof(definition) - 1;
    return definition;
}
extern "C" AUDCORE_FX_EXPORT const AudcoreFxEditor* audcore_fx_get_editor(uint32_t abi) { return abi == 1 ? &editor : nullptr; }
extern "C" AUDCORE_FX_EXPORT int audcore_fx_rack_action(void* value, const char* command) {
    if (!value || !command || std::strcmp(command, "open_subtitle") != 0) return 0;
    static_cast<Effect*>(value)->open();
    return 1;
}
