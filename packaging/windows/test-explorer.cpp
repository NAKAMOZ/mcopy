// Validate the actual DLL against each CLSID in the manifest, without
// registering it or touching Explorer, the clipboard or the user's menu.
#include <windows.h>
#include <shobjidl.h>
#include <wrl.h>
#include <cstdio>
#include <cwchar>

using Microsoft::WRL::ComPtr;

#define CHECK(expr) do { if (!(expr)) { std::fprintf(stderr, "Failed: %s\n", #expr); return 1; } } while (0)

int wmain(int argc, wchar_t** argv) {
    CHECK(argc >= 2);
    CHECK(SUCCEEDED(CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED)));
    auto dll = LoadLibraryExW(L".\\mcopyExplorer.dll", nullptr, 0);
    CHECK(dll);
    auto factoryFor = reinterpret_cast<decltype(&DllGetClassObject)>(
        GetProcAddress(dll, "DllGetClassObject"));
    auto canUnload = reinterpret_cast<decltype(&DllCanUnloadNow)>(
        GetProcAddress(dll, "DllCanUnloadNow"));
    CHECK(factoryFor && canUnload);
    for (int i = 1; i < argc; ++i) {
        CLSID clsid, canonical;
        CHECK(SUCCEEDED(CLSIDFromString(argv[i], &clsid)));
        ComPtr<IClassFactory> factory;
        CHECK(SUCCEEDED(factoryFor(clsid, IID_PPV_ARGS(&factory))));
        ComPtr<IExplorerCommand> command;
        CHECK(SUCCEEDED(factory->CreateInstance(nullptr, IID_PPV_ARGS(&command))));
        CHECK(canUnload() == S_FALSE);
        CHECK(SUCCEEDED(command->GetCanonicalName(&canonical)) && canonical == clsid);
        PWSTR title = nullptr;
        CHECK(SUCCEEDED(command->GetTitle(nullptr, &title)) && title);
        bool copy = _wcsicmp(argv[i], L"{72ACFD1F-42F1-4FB8-9075-FEB3A865272C}") == 0;
        CHECK(!wcscmp(title, copy ? L"Copy with mcopy" : L"Paste with mcopy") ||
              !wcscmp(title, copy ? L"mcopy ile kopyala" : L"mcopy ile yap\u0131\u015ft\u0131r"));
        char utf8[256];
        CHECK(WideCharToMultiByte(CP_UTF8, 0, title, -1, utf8, sizeof(utf8), nullptr, nullptr));
        std::printf("%ls %s\n", argv[i], utf8);
        CoTaskMemFree(title);
        PWSTR icon = nullptr;
        CHECK(SUCCEEDED(command->GetIcon(nullptr, &icon)) && icon);
        CHECK(wcsstr(icon, L"\\mcopy.exe,0"));
        CoTaskMemFree(icon);
        ComPtr<IObjectWithSite> site;
        CHECK(SUCCEEDED(command.As(&site)));
        CHECK(command->Invoke(nullptr, nullptr) == E_INVALIDARG);
    }
    CHECK(canUnload() == S_OK);
    FreeLibrary(dll);
    CoUninitialize();
    return 0;
}
