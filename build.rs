//! Embed discovered Fluent locale catalogs.
use std::{collections::BTreeSet, env, fs, path::PathBuf};

fn is_valid_bcp47(tag: &str) -> bool {
    let mut parts = tag.split('-');
    let Some(lang) = parts.next() else {
        return false;
    };
    if !(2..=3).contains(&lang.len()) || !lang.bytes().all(|b| b.is_ascii_alphabetic()) {
        return false;
    }
    for sub in parts {
        if !(1..=8).contains(&sub.len()) || !sub.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return false;
        }
    }
    true
}

fn main() {
    let manifest_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("manifest dir"));
    let locales_dir = manifest_dir.join("assets/locales");
    println!("cargo:rerun-if-changed=assets/locales");

    let mut seen = BTreeSet::new();
    let mut entries: Vec<(String, PathBuf)> = fs::read_dir(&locales_dir)
        .expect("read assets/locales")
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            if !path.is_file() || path.extension().and_then(|e| e.to_str()) != Some("ftl") {
                return None;
            }
            let stem = path.file_stem()?.to_str()?.to_owned();

            if !is_valid_bcp47(&stem) {
                println!(
                    "cargo:warning=ignoring non-BCP-47 locale filename: {}",
                    path.display()
                );
                return None;
            }
            if !seen.insert(stem.to_ascii_lowercase()) {
                println!("cargo:warning=ignoring duplicate locale tag: {stem}");
                return None;
            }
            println!("cargo:rerun-if-changed={}", path.display());
            Some((stem, path))
        })
        .collect();
    entries.sort_by(|a, b| (a.0 != "en-US", &a.0).cmp(&(b.0 != "en-US", &b.0)));

    let mut out = format!("const CATALOGS: [(&str, &str); {}] = [\n", entries.len());
    for (tag, path) in &entries {
        let path_str = path.to_str().expect("UTF-8 locale path");
        out.push_str(&format!("    ({tag:?}, include_str!({path_str:?})),\n"));
    }
    out.push_str("];\n");

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    fs::write(out_dir.join("embedded_locales.rs"), out).expect("write embedded_locales.rs");
}
