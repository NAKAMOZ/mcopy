//! Resolve the interface language once for the CLI, GPUI and worker threads.
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

include!(concat!(env!("OUT_DIR"), "/translations.rs"));

// The CLI, settings.json and locale catalogs use the same stable codes.
macro_rules! languages {
    ($($variant:ident => $code:literal, $name:literal $(, [$($alias:literal),+])?;)+) => {
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
        #[repr(usize)]
        pub enum Language {
            #[default]
            #[serde(rename = "auto")]
            Auto,
            $(
                #[serde(rename = $code $(, $(alias = $alias),+)?)]
                #[value(name = $code $(, $(alias = $alias),+)?)]
                $variant,
            )+
        }

        impl Language {
            pub(crate) const ALL: &[Self] = &[Self::Auto, $(Self::$variant,)+];
            pub fn code(self) -> &'static str {
                match self {
                    Self::Auto => "auto",
                    $(Self::$variant => $code,)+
                }
            }

            pub fn name(self) -> &'static str {
                match self {
                    Self::Auto => t("System"),
                    $(Self::$variant => $name,)+
                }
            }
        }
    };
}

languages! {
    En => "en", "English";
    Tr => "tr", "Türkçe";
    De => "de", "Deutsch";
    Es => "es", "Español";
    It => "it", "Italiano";
    Nl => "nl", "Nederlands";
    Ru => "ru", "Русский";
    Fr => "fr", "Français";
    Zh => "zh", "简体中文", ["zh-cn", "zh-hans"];
    ZhTw => "zh-TW", "繁體中文", ["zh-tw", "zh-hant", "zh-hk"];
    Ja => "ja", "日本語";
    Pt => "pt", "Português (Brasil)", ["pt-br"];
    Ko => "ko", "한국어";
    Pl => "pl", "Polski";
    Uk => "uk", "Українська";
    Id => "id", "Bahasa Indonesia";
    Ar => "ar", "العربية";
    Hi => "hi", "हिन्दी";
    Vi => "vi", "Tiếng Việt";
    Bn => "bn", "বাংলা";
    Th => "th", "ไทย";
    Ur => "ur", "اردو";
}

static LANGUAGE: AtomicUsize = AtomicUsize::new(Language::En as usize);

impl Language {
    pub(crate) fn translate(self, english: &str) -> &str {
        lookup(self.code(), english)
    }

    pub fn select(self) {
        let resolved = match self {
            Self::Auto => system_language(),
            explicit => explicit,
        };
        LANGUAGE.store(resolved as usize, Ordering::Relaxed);
    }

    fn from_locale(tag: &str) -> Self {
        let locale = tag.trim().split(['.', '@']).next().unwrap_or_default();
        let mut parts = locale.split(['-', '_']);
        let primary = parts.next().unwrap_or_default();
        if primary.eq_ignore_ascii_case("zh") {
            let mut traditional = false;
            for part in parts {
                match part.to_ascii_lowercase().as_str() {
                    "hant" => return Self::ZhTw,
                    "hans" => return Self::Zh,
                    "tw" | "hk" | "mo" => traditional = true,
                    _ => {},
                }
            }
            return if traditional { Self::ZhTw } else { Self::Zh };
        }
        Self::ALL
            .iter()
            .copied()
            .find(|l| {
                *l != Self::Auto && l.code().eq_ignore_ascii_case(primary)
            })
            .unwrap_or(Self::En)
    }
}

fn system_language() -> Language {
    for key in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(value) = std::env::var(key)
            && !value.trim().is_empty()
        {
            return Language::from_locale(&value);
        }
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Globalization::{
            GetUserDefaultUILanguage, LCIDToLocaleName,
        };
        let mut buf = [0u16; 85];
        // SAFETY: a LANGID plus the default sort is an LCID. The API receives
        // the writable size in UTF-16 code units and counts the terminator.
        let n = unsafe {
            LCIDToLocaleName(
                GetUserDefaultUILanguage().into(),
                buf.as_mut_ptr(),
                buf.len() as i32,
                0,
            )
        };
        if n > 1 {
            return Language::from_locale(&String::from_utf16_lossy(
                &buf[..n as usize - 1],
            ));
        }
    }
    #[cfg(target_os = "macos")]
    if let Ok(output) = std::process::Command::new("/usr/bin/defaults")
        .args(["read", "-g", "AppleLocale"])
        .output()
    {
        return Language::from_locale(&String::from_utf8_lossy(&output.stdout));
    }
    Language::En
}

pub fn current() -> Language {
    Language::ALL[LANGUAGE.load(Ordering::Relaxed)]
}

pub fn t(english: &str) -> &str {
    current().translate(english)
}

pub fn decimal(value: String) -> String {
    use Language::*;
    match current() {
        Tr | De | Es | It | Nl | Ru | Fr | Pt | Pl | Uk | Id | Vi => {
            value.replace('.', ",")
        },
        _ => value,
    }
}

pub fn duration(ms: u64) -> String {
    let seconds = decimal(format!("{:.2}", ms as f64 / 1000.0));
    tf!("{seconds} s", seconds = seconds)
}

pub fn format_timestamp(time: Option<SystemTime>) -> String {
    let Some(time) = time else {
        return t("unknown time").to_string();
    };
    let Ok(duration) = time.duration_since(UNIX_EPOCH) else {
        return t("unknown time").to_string();
    };
    let secs = duration.as_secs() as i64;
    let days = secs.div_euclid(86_400);
    let tod = secs.rem_euclid(86_400);
    let hour = tod / 3600;
    let minute = (tod % 3600) / 60;
    let (year, month, day) = civil_from_days(days);
    tf!(
        "{year:04}-{month:02}-{day:02} {hour:02}:{minute:02} UTC",
        year = year,
        month = month,
        day = day,
        hour = hour,
        minute = minute
    )
}

/// Howard Hinnant's civil-from-days algorithm (Euclidean proleptic Gregorian).
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    (y + i64::from(m <= 2), m, d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::ValueEnum;

    #[test]
    fn locale_variants_and_fallback() {
        use Language::*;
        for (tag, expected) in [
            ("tr", Tr),
            ("TR-tr", Tr),
            ("tr_TR.UTF-8", Tr),
            ("de_DE@euro", De),
            ("es-MX", Es),
            ("fr_CA", Fr),
            ("nl-BE", Nl),
            ("pt_BR", Pt),
            ("zh-HK", ZhTw),
            ("zh_TW.UTF-8", ZhTw),
            ("zh-MO", ZhTw),
            ("zh-Hant-CN", ZhTw),
            ("zh-Hans-TW", Zh),
            ("zh-SG", Zh),
            ("trouble", En),
            ("C", En),
            ("auto", En),
            ("", En),
        ] {
            assert_eq!(Language::from_locale(tag), expected, "{tag}");
        }
        assert_eq!(Tr.translate("Move down"), "Aşağı taşı");
        assert_eq!(Tr.translate("untranslated"), "untranslated");
    }

    #[test]
    fn languages_match_settings_cli_and_bundled_catalogs() {
        let mut codes = Vec::new();
        for &language in Language::ALL {
            let code = language.code();
            assert_eq!(Language::from_str(code, true), Ok(language));
            assert_eq!(serde_json::to_value(language).unwrap(), code);
            let saved = serde_json::Value::from(code);
            assert_eq!(
                serde_json::from_value::<Language>(saved).unwrap(),
                language
            );
            if matches!(language, Language::Auto | Language::En) {
                continue;
            }
            assert_eq!(Language::from_locale(code), language);
            codes.push(code);
            let copy = language.translate("Copy");
            let paste = language.translate("Paste");
            assert_ne!(copy, paste, "{code}");
            for label in [copy, paste] {
                assert!(!label.contains(['/', '\0', '\n']), "{code}: {label}");
            }
            for key in ["Copy with mcopy", "Paste with mcopy"] {
                assert!(language.translate(key).contains("mcopy"), "{code}");
            }
        }
        codes.sort_unstable();
        assert_eq!(codes, CATALOGS);
    }
}
