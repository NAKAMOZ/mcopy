//! The CLI runs in a fresh process for each step. No desktop or live profile.
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn run(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_mcopy"))
        .current_dir(dir)
        .env("MCOPY_PROFILE_DIR", dir.join("profile"))
        .env("MCOPY_LOG", "off")
        .env("LC_ALL", "tr_TR.UTF-8")
        .args(args)
        .output()
        .unwrap()
}

fn success(dir: &Path, args: &[&str]) -> String {
    let output = run(dir, args);
    assert!(output.status.success(), "{args:?} {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn settings_survive_restart_and_copy_overrides_are_temporary()
-> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    let file = dir.join("profile/settings.json");
    assert!(success(dir, &["settings"]).contains("Sınırsız"));
    assert!(!file.exists());
    success(
        dir,
        &[
            "settings",
            "set",
            "--language",
            "en",
            "--limit",
            "3",
            "--no-verify",
            "--history",
        ],
    );
    let settings = success(dir, &["settings"]);
    for key in [
        "English",
        "3 MiB/s",
        "Output verification · Off",
        "History · On",
        "No file paths",
    ] {
        assert!(settings.contains(key), "{settings}");
    }
    let saved = fs::read(&file)?;
    let src = "İğne-Şaşırtıcı-çözüm.txt";
    fs::write(dir.join(src), "Türkçe")?;
    let copied = success(
        dir,
        &[
            src,
            "çıktı",
            "--language=tr",
            "--limit",
            "0",
            "--verify",
            "--no-history",
            "--no-progress",
        ],
    );
    assert!(
        copied.contains("1 kopyalandı")
            && copied.contains("Toplam süre: ")
            && copied.contains(" sn"),
        "{copied}"
    );
    assert_eq!(fs::read_to_string(dir.join("çıktı").join(src))?, "Türkçe");
    assert_eq!(fs::read(&file)?, saved);
    assert!(!dir.join("profile/history.json").exists());
    success(dir, &[src, "backup", "--stream", "--no-progress"]);
    let history = success(dir, &["history"]);
    assert!(history.contains("Copy · Completed"), "{history}");
    assert!(!history.contains(src) && !history.contains("backup"));
    success(dir, &["history", "off"]);
    success(dir, &[src, "another", "--no-progress"]);
    assert_eq!(success(dir, &["history"]).matches("Completed").count(), 1);
    success(dir, &["history", "clear"]);
    assert!(!dir.join("profile/history.json").exists());
    assert_eq!(fs::read_to_string(dir.join(src))?, "Türkçe");
    success(dir, &["settings", "reset"]);
    assert!(success(dir, &["settings"]).contains("Varsayılan"));
    fs::write(&file, "{broken")?;
    assert!(success(dir, &["settings"]).contains("Geçmiş · Kapalı"));
    success(dir, &[src, "safe", "--no-progress"]);
    assert_eq!(fs::read_to_string(&file)?, "{broken");
    Ok(())
}

#[test]
fn translated_help_errors_and_conflicts_keep_command_spellings() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let help = success(root, &["--help"]);
    for text in [
        "Kullanım:",
        "Seçenekler:",
        "Çakışma olduğunda kullanıcıya sor",
        "--on-conflict",
        "paste",
        "--limit",
    ] {
        assert!(help.contains(text), "{help}");
    }
    let english = success(root, &["--language", "en", "paste", "--help"]);
    assert!(english.contains("Target folder") && english.contains("Usage:"));
    for (lang, word) in [("tr", "çakışıyor"), ("en", "overlaps")] {
        let output =
            run(root, &[".", "inside", "--language", lang, "--no-progress"]);
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(word),
            "{output:?}"
        );
        assert!(!root.join("inside").exists());
    }
    let invalid = run(root, &["--limit", "xyz"]);
    assert!(!invalid.status.success());
    assert!(
        String::from_utf8_lossy(&invalid.stderr).contains("geçersiz değer"),
        "{invalid:?}"
    );
}

#[test]
fn every_language_survives_restart_and_localizes_help() {
    use clap::ValueEnum;
    use mcopy::i18n::Language;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    for &language in Language::value_variants() {
        if language == Language::Auto {
            continue;
        }
        let code = language.code();
        success(root, &["settings", "set", "--language", code]);
        let settings = success(root, &["settings"]);
        let help = success(root, &["--help"]);
        assert!(settings.contains(language.name()), "{code}: {settings}");
        assert!(
            help.contains("--language") && help.contains("paste"),
            "{code}: {help}"
        );
        if language == Language::En {
            assert!(help.contains("Usage:"));
            continue;
        }
        let catalog: serde_json::Value = serde_json::from_slice(
            &fs::read(format!("locales/{code}.json")).unwrap(),
        )
        .unwrap();
        assert!(
            settings.starts_with(catalog["Language"].as_str().unwrap()),
            "{code}: {settings}"
        );
        for key in ["Usage:", "Commands:", "Options:", "Print help"] {
            assert!(
                help.contains(catalog[key].as_str().unwrap()),
                "{code}: {key} in {help}"
            );
        }
    }
}

#[test]
fn regional_aliases_and_temporary_language_work_with_unicode_paths() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    success(root, &["settings", "set", "--language", "ZH-Hant"]);
    assert!(success(root, &["settings"]).contains("語言 · 繁體中文"));
    assert!(success(root, &["--lang=zh-CN", "--help"]).contains("选项"));
    assert!(
        success(root, &["--language", "pt-BR", "--help"]).contains("Opções")
    );
    let invalid = run(root, &["--language=de", "--limit", "xyz"]);
    assert!(!invalid.status.success());
    assert!(
        String::from_utf8_lossy(&invalid.stderr).contains("Ungültiger Wert")
    );
    let name = "写真-{value}-ç.txt";
    fs::write(root.join(name), "Привет").unwrap();
    let copied =
        success(root, &[name, "出力", "--language=ja", "--no-progress"]);
    assert!(copied.contains("コピー"), "{copied}");
    assert_eq!(
        fs::read_to_string(root.join("出力").join(name)).unwrap(),
        "Привет"
    );
    assert!(success(root, &["settings"]).contains("語言 · 繁體中文"));
}
