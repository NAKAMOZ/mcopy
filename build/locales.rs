//! Compile the UTF-8 dictionaries into static strings and checked format!
//! calls. No file I/O, JSON parsing or interpolation of paths at runtime.
use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::PathBuf;

type Catalog = BTreeMap<String, String>;

fn fields(text: &str) -> Vec<&str> {
    let mut fields: Vec<_> = text
        .split('{')
        .skip(1)
        .map(|s| s.split_once('}').expect("unclosed placeholder").0)
        .collect();
    fields.sort_unstable();
    fields
}

pub fn compile() {
    println!("cargo:rerun-if-changed=locales");
    println!("cargo:rerun-if-changed=build/locales.rs");
    let mut catalogs = BTreeMap::new();
    for entry in std::fs::read_dir("locales").unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|ext| ext != "json") {
            continue;
        }
        let code = path.file_stem().unwrap().to_str().unwrap().to_owned();
        let data = std::fs::read_to_string(&path).unwrap();
        let catalog: Catalog = serde_json::from_str(&data)
            .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        catalogs.insert(code, catalog);
    }
    let reference = &catalogs["tr"];
    for (code, catalog) in &catalogs {
        for (key, value) in catalog {
            assert!(reference.contains_key(key), "{code}: unknown key {key}");
            assert!(
                !value.trim().is_empty(),
                "{code}: empty translation for {key}"
            );
            assert_eq!(
                fields(key),
                fields(value),
                "{code}: invalid placeholders in {key}"
            );
        }
        for key in reference.keys() {
            assert!(catalog.contains_key(key), "{code}: missing {key}");
        }
    }

    let codes: Vec<_> = catalogs.keys().collect();
    let mut out =
        format!("#[cfg(test)] const CATALOGS: &[&str] = &{codes:?};\n");
    out.push_str("fn lookup<'a>(code: &str, english: &'a str) -> &'a str { match code {\n");
    for (code, catalog) in &catalogs {
        writeln!(out, "{code:?} => match english {{").unwrap();
        for (key, value) in catalog {
            if !key.contains('{') {
                writeln!(out, "{key:?} => {value:?},").unwrap();
            }
        }
        out.push_str("_ => english, },\n");
    }
    out.push_str("_ => english, } }\n");

    // Using Rust's own formatter preserves debug formatting and padding.
    // Named arguments are passed explicitly so translations can reorder them.
    out.push_str("#[macro_export] macro_rules! tf {\n");
    for key in reference.keys().filter(|k| k.contains('{')) {
        writeln!(out, "({key:?}, $($args:tt)*) => {{ match $crate::i18n::current().code() {{").unwrap();
        for (code, catalog) in &catalogs {
            writeln!(
                out,
                "{code:?} => format!({:?}, $($args)*),",
                catalog[key]
            )
            .unwrap();
        }
        writeln!(out, "_ => format!({key:?}, $($args)*), }} }};").unwrap();
    }
    out.push_str("}\n");
    let path = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    std::fs::write(path.join("translations.rs"), out).unwrap();
}
