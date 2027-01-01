// Native, per-user Explorer verbs. All clipboard and file I/O stays in mcopy.
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <shlobj.h>
#include <shlwapi.h>
#include <wrl.h>
#include <memory>
#include <string>
#include <string_view>

using namespace Microsoft::WRL;
extern "C" IMAGE_DOS_HEADER __ImageBase;

#define RETURN_IF_FAILED(expr) do { HRESULT hr_ = (expr); if (FAILED(hr_)) return hr_; } while (0)

static HRESULT executable(std::wstring& exe) {
    exe.resize(32768);
    DWORD length = GetModuleFileNameW(reinterpret_cast<HMODULE>(&__ImageBase),
                                      exe.data(), static_cast<DWORD>(exe.size()));
    if (!length || length >= exe.size()) return HRESULT_FROM_WIN32(GetLastError());
    exe.resize(length);
    exe.resize(exe.find_last_of(L'\\') + 1);
    exe += L"mcopy.exe";
    return S_OK;
}

static HRESULT appendPath(IShellItem* item, std::wstring& line) {
    PWSTR raw = nullptr;
    RETURN_IF_FAILED(item->GetDisplayName(SIGDN_FILESYSPATH, &raw));
    std::unique_ptr<wchar_t, decltype(&CoTaskMemFree)> path(raw, CoTaskMemFree);
    std::wstring value(raw);
    if (value.empty() || value.find(L'"') != std::wstring::npos) return E_INVALIDARG;
    // Double trailing backslashes before the closing quote, including C:\ roots.
    line += L" \"" + value;
    for (auto it = value.rbegin(); it != value.rend() && *it == L'\\'; ++it)
        line += L'\\';
    line += L'"';
    return S_OK;
}

static HRESULT launch(const std::wstring& app, std::wstring& line) {
#ifdef MCOPY_STORE_FAMILY
    // Ask Windows to activate the installed package even if Explorer's COM
    // surrogate has no package identity. Pass just the CLI arguments.
    ComPtr<IApplicationActivationManager> manager;
    RETURN_IF_FAILED(CoCreateInstance(CLSID_ApplicationActivationManager, nullptr,
        CLSCTX_LOCAL_SERVER, IID_PPV_ARGS(&manager)));
    DWORD pid = 0;
    return manager->ActivateApplication(app.c_str(), line.c_str(), AO_NONE, &pid);
#else
    STARTUPINFOW startup{};
    startup.cb = sizeof(startup);
    PROCESS_INFORMATION process{};
    if (!CreateProcessW(app.c_str(), line.data(), nullptr, nullptr, FALSE, 0,
                        nullptr, nullptr, &startup, &process))
        return HRESULT_FROM_WIN32(GetLastError());
    CloseHandle(process.hThread);
    CloseHandle(process.hProcess);
    return S_OK;
#endif
}

enum class Verb { Copy, Paste, Background };

template<class Derived, Verb verb>
class Command : public RuntimeClass<RuntimeClassFlags<ClassicCom>, IExplorerCommand, IObjectWithSite> {
    ComPtr<IUnknown> site;

    HRESULT backgroundPath(std::wstring& line) {
        // A background invocation has no selected item. Ask the view for its folder.
        ComPtr<IFolderView> view;
        RETURN_IF_FAILED(IUnknown_QueryService(site.Get(), SID_SFolderView, IID_PPV_ARGS(&view)));
        ComPtr<IPersistFolder2> folder;
        RETURN_IF_FAILED(view->GetFolder(IID_PPV_ARGS(&folder)));
        PIDLIST_ABSOLUTE id = nullptr;
        RETURN_IF_FAILED(folder->GetCurFolder(&id));
        ComPtr<IShellItem> item;
        HRESULT hr = SHCreateItemFromIDList(id, IID_PPV_ARGS(&item));
        CoTaskMemFree(id);
        RETURN_IF_FAILED(hr);
        return appendPath(item.Get(), line);
    }

public:
    IFACEMETHODIMP SetSite(IUnknown* source) override { site = source; return S_OK; }
    IFACEMETHODIMP GetSite(REFIID iid, void** result) override {
        if (!site) return E_FAIL;
        return site->QueryInterface(iid, result);
    }
    IFACEMETHODIMP GetTitle(IShellItemArray*, PWSTR* title) override try {
        bool turkish = PRIMARYLANGID(GetUserDefaultUILanguage()) == LANG_TURKISH;
#ifdef MCOPY_STORE_FAMILY
        // Read only the language from the compact settings written by mcopy.
        // Explorer can be hosted outside the package's application identity.
        PWSTR local = nullptr;
        if (SUCCEEDED(SHGetKnownFolderPath(FOLDERID_LocalAppData,
                KF_FLAG_NO_PACKAGE_REDIRECTION, nullptr, &local))) {
            std::unique_ptr<wchar_t, decltype(&CoTaskMemFree)> base(local, CoTaskMemFree);
            auto path = std::wstring(local) + L"\\Packages\\" MCOPY_STORE_FAMILY
                L"\\LocalState\\mcopy\\settings.json";
            HANDLE file = CreateFileW(path.c_str(), GENERIC_READ,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr,
                OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr);
            if (file != INVALID_HANDLE_VALUE) {
                char bytes[512];
                DWORD count = 0;
                BOOL ok = ReadFile(file, bytes, sizeof(bytes), &count, nullptr);
                CloseHandle(file);
                if (ok) {
                    std::string_view json(bytes, count);
                    if (json.find("\"language\":\"tr\"") != json.npos) turkish = true;
                    if (json.find("\"language\":\"en\"") != json.npos) turkish = false;
                }
            }
        }
#else
        // Use the same localized titles as the classic menu.
        wchar_t label[128] = {};
        DWORD size = sizeof(label);
        auto key = verb == Verb::Copy ? L"Software\\Classes\\*\\shell\\mcopy_copy"
            : L"Software\\Classes\\Directory\\Background\\shell\\mcopy_paste";
        if (RegGetValueW(HKEY_CURRENT_USER, key, nullptr, RRF_RT_REG_SZ, nullptr,
                label, &size) == ERROR_SUCCESS && label[0]) return SHStrDupW(label, title);
#endif
        if (turkish)
            return SHStrDupW(verb == Verb::Copy ? L"mcopy ile kopyala" : L"mcopy ile yap\u0131\u015ft\u0131r", title);
        return SHStrDupW(verb == Verb::Copy ? L"Copy with mcopy" : L"Paste with mcopy", title);
    } catch (...) { return E_OUTOFMEMORY; }
    IFACEMETHODIMP GetIcon(IShellItemArray*, PWSTR* icon) override try {
        std::wstring exe;
        RETURN_IF_FAILED(executable(exe));
        return SHStrDupW((exe + L",0").c_str(), icon);
    } catch (...) { return E_OUTOFMEMORY; }
    IFACEMETHODIMP GetToolTip(IShellItemArray*, PWSTR* text) override {
        *text = nullptr;
        return E_NOTIMPL;
    }
    IFACEMETHODIMP GetCanonicalName(GUID* id) override {
        *id = __uuidof(Derived);
        return S_OK;
    }
    IFACEMETHODIMP GetState(IShellItemArray* items, BOOL, EXPCMDSTATE* state) override {
        *state = ECS_HIDDEN;
        if (verb != Verb::Background) {
            DWORD count = 0;
            if (!items || FAILED(items->GetCount(&count)) || !count ||
                (verb == Verb::Paste && count != 1)) return S_OK;
        }
        if (verb != Verb::Copy) {
#ifdef MCOPY_STORE_FAMILY
            // Explorer may load this in a surrogate. Read the package's local
            // state even when the host process has no package identity.
            PWSTR local = nullptr;
            if (FAILED(SHGetKnownFolderPath(FOLDERID_LocalAppData,
                    KF_FLAG_NO_PACKAGE_REDIRECTION, nullptr, &local))) return S_OK;
            std::unique_ptr<wchar_t, decltype(&CoTaskMemFree)> base(local, CoTaskMemFree);
            try {
                auto path = std::wstring(local) + L"\\Packages\\" MCOPY_STORE_FAMILY
                    L"\\LocalState\\mcopy\\payload.v3";
                DWORD attributes = GetFileAttributesW(path.c_str());
                if (attributes == INVALID_FILE_ATTRIBUTES ||
                    (attributes & FILE_ATTRIBUTE_DIRECTORY)) return S_OK;
            } catch (...) { return E_OUTOFMEMORY; }
#else
            // Reuse the visibility bit maintained by copy, clear and finish_paste.
            HKEY key;
            if (RegOpenKeyExW(HKEY_CURRENT_USER,
                L"Software\\Classes\\Directory\\Background\\shell\\mcopy_paste",
                0, KEY_QUERY_VALUE, &key) != ERROR_SUCCESS) return S_OK;
            auto status = RegQueryValueExW(key, L"LegacyDisable", nullptr, nullptr, nullptr, nullptr);
            RegCloseKey(key);
            if (status != ERROR_FILE_NOT_FOUND) return S_OK;
#endif
        }
        *state = ECS_ENABLED;
        return S_OK;
    }
    IFACEMETHODIMP Invoke(IShellItemArray* items, IBindCtx*) override try {
        std::wstring app, prefix;
#ifdef MCOPY_STORE_FAMILY
        app = MCOPY_STORE_FAMILY L"!" MCOPY_STORE_APP;
#else
        RETURN_IF_FAILED(executable(app));
        prefix = L"\"" + app + L"\" ";
#endif
        prefix += verb == Verb::Copy ? L"copy --append --shell --" : L"paste --";
        std::wstring line = prefix;
        if (verb == Verb::Background && site) {
            RETURN_IF_FAILED(backgroundPath(line));
        } else {
            if (!items) return E_INVALIDARG;
            DWORD count = 0;
            RETURN_IF_FAILED(items->GetCount(&count));
            if (!count || (verb != Verb::Copy && count != 1)) return E_INVALIDARG;
            for (DWORD i = 0; i < count; ++i) {
                ComPtr<IShellItem> item;
                RETURN_IF_FAILED(items->GetItemAt(i, &item));
                std::wstring argument;
                RETURN_IF_FAILED(appendPath(item.Get(), argument));
                if (prefix.size() + argument.size() >= 32767)
                    return HRESULT_FROM_WIN32(ERROR_FILENAME_EXCED_RANGE);
                if (line.size() + argument.size() >= 32767) {
                    RETURN_IF_FAILED(launch(app, line));
                    line = prefix;
                }
                line += argument;
            }
        }
        return launch(app, line);
    } catch (...) { return E_OUTOFMEMORY; }
    IFACEMETHODIMP GetFlags(EXPCMDFLAGS* flags) override {
        *flags = ECF_DEFAULT;
        return S_OK;
    }
    IFACEMETHODIMP EnumSubCommands(IEnumExplorerCommand** commands) override {
        *commands = nullptr;
        return E_NOTIMPL;
    }
};

class __declspec(uuid("72ACFD1F-42F1-4FB8-9075-FEB3A865272C")) CopyCommand :
    public Command<CopyCommand, Verb::Copy> {};
class __declspec(uuid("36D237A3-A30E-441E-AFB7-6C48591E603B")) PasteCommand :
    public Command<PasteCommand, Verb::Paste> {};
class __declspec(uuid("521AE682-ADDC-4940-A2A4-E22336E168C8")) BackgroundCommand :
    public Command<BackgroundCommand, Verb::Background> {};

CoCreatableClass(CopyCommand);
CoCreatableClass(PasteCommand);
CoCreatableClass(BackgroundCommand);

#pragma comment(linker, "/export:DllGetClassObject,PRIVATE")
#pragma comment(linker, "/export:DllCanUnloadNow,PRIVATE")

STDAPI DllGetClassObject(
    REFCLSID clsid, REFIID iid, void** object) {
    return Module<InProc>::GetModule().GetClassObject(clsid, iid, object);
}
STDAPI DllCanUnloadNow() {
    return Module<InProc>::GetModule().GetObjectCount() ? S_FALSE : S_OK;
}
