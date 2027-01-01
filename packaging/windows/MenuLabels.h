#pragma once
#include <string_view>

struct MenuLabels {
    std::string_view code;
    const wchar_t* copy;
    const wchar_t* paste;
};

inline constexpr MenuLabels labels[] = {
    {"en", L"Copy with mcopy", L"Paste with mcopy"},
#include <menu-labels.inc>
};

// settings.json is written as compact JSON by mcopy. Never use arbitrary
// strings from the settings file as menu labels in Explorer.
inline const MenuLabels& menuLabels(std::string_view json, LANGID language) {
    constexpr std::string_view key = "\"language\":\"";
    auto start = json.find(key);
    if (start != json.npos) {
        auto rest = json.substr(start + key.size());
        auto end = rest.find('"');
        if (end != rest.npos) {
            for (const auto& row : labels)
                if (row.code == rest.substr(0, end)) return row;
        }
    }
    wchar_t name[LOCALE_NAME_MAX_LENGTH] = {};
    if (LCIDToLocaleName(MAKELCID(language, SORT_DEFAULT), name, LOCALE_NAME_MAX_LENGTH, 0) > 0) {
        const char primary[] = {static_cast<char>(name[0]), static_cast<char>(name[1]), 0};
        std::string_view code(primary);
        if (code == "zh" && (SUBLANGID(language) == SUBLANG_CHINESE_TRADITIONAL ||
                            SUBLANGID(language) == SUBLANG_CHINESE_HONGKONG ||
                            SUBLANGID(language) == SUBLANG_CHINESE_MACAU))
            code = "zh-TW";
        else if (name[2] && name[2] != L'-')
            return labels[0];
        for (const auto& row : labels)
            if (row.code == code) return row;
    }
    return labels[0];
}
