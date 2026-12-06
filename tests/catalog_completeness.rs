//! Every bundled translation carries every English message with the same variables and markup.

use enzui_core::localization::coverage;
use std::collections::BTreeSet;
use std::path::Path;

const LOCALES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/assets/locales");
const OVERLAYS: &[&str] = &["en-GB"];

fn messages(resource: &str) -> Vec<(String, String)> {
    let mut messages: Vec<(String, String)> = Vec::new();
    let mut open = false;
    for line in resource.lines() {
        if open && (line.starts_with(' ') || line.trim() == "}") {
            if let Some((_, text)) = messages.last_mut() {
                text.push('\n');
                text.push_str(line.trim());
            }
            continue;
        }
        open = false;
        if line.starts_with('#') || line.starts_with('-') {
            continue;
        }
        if let Some((key, value)) = line.split_once('=')
            && !key.trim().is_empty()
            && !key.starts_with(' ')
        {
            messages.push((key.trim().to_owned(), value.trim().to_owned()));
            open = true;
        }
    }
    messages
}

fn placeables(text: &str) -> (BTreeSet<String>, Vec<String>) {
    let mut variables = BTreeSet::new();
    let mut tags = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find(['$', '<']) {
        let tail = &rest[start + 1..];
        if rest[start..].starts_with('$') {
            let end = tail
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
                .unwrap_or(tail.len());
            variables.insert(tail[..end].to_owned());
            rest = &tail[end..];
        } else if let Some(end) = tail.find('>')
            && tail[..end]
                .trim_start_matches('/')
                .starts_with(|c: char| c.is_ascii_alphabetic())
        {
            tags.push(tail[..end].to_owned());
            rest = &tail[end..];
        } else {
            rest = tail;
        }
    }
    tags.sort();
    (variables, tags)
}

#[test]
fn every_translation_has_every_message_with_its_placeables() {
    let read = |name: &str| std::fs::read_to_string(Path::new(LOCALES).join(name)).unwrap();
    let english = read("en-US.ftl");
    let reference: Vec<_> = messages(&english);
    let mut failures = Vec::new();
    let mut languages = 0;
    for entry in std::fs::read_dir(LOCALES).unwrap() {
        let path = entry.unwrap().path();
        let Some(tag) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        if path.extension().is_none_or(|extension| extension != "ftl") || tag == "en-US" {
            continue;
        }
        languages += 1;
        let translation = read(&format!("{tag}.ftl"));
        let report = coverage(&english, &translation)
            .unwrap_or_else(|error| panic!("{tag}.ftl is not valid Fluent: {error:?}"));
        if !OVERLAYS.contains(&tag) {
            failures.extend(
                report
                    .missing
                    .iter()
                    .map(|key| format!("{tag}: missing {key}")),
            );
        }
        failures.extend(
            report
                .obsolete
                .iter()
                .map(|key| format!("{tag}: obsolete {key}")),
        );
        let translated = messages(&translation);
        for (key, source) in &reference {
            if let Some((_, text)) = translated.iter().find(|(other, _)| other == key)
                && placeables(source) != placeables(text)
            {
                failures.push(format!(
                    "{tag}/{key}: placeables {:?}, expected {:?}",
                    placeables(text),
                    placeables(source)
                ));
            }
        }
    }
    assert_eq!(languages, 9, "expected 9 non-English translations in {LOCALES}");
    assert!(
        failures.is_empty(),
        "{} catalog problems:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn every_source_lookup_key_exists_in_english_catalog() {
    let english = std::fs::read_to_string(Path::new(LOCALES).join("en-US.ftl")).unwrap();
    let known: BTreeSet<String> = messages(&english).into_iter().map(|(key, _)| key).collect();
    let mut missing = Vec::new();
    let src_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut stack = vec![src_root];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                if path.file_name().is_some_and(|name| name == "tests") {
                    continue;
                }
                stack.push(path);
                continue;
            }
            if path.extension().is_none_or(|ext| ext != "rs")
                || path.file_name().is_some_and(|name| name == "tests.rs")
            {
                continue;
            }
            let content = std::fs::read_to_string(&path).unwrap();
            for marker in [
                "i18n::text(\"music-",
                "i18n::text_with(\"music-",
                "i18n::text_pairs(\"music-",
                "i18n::tr(\"music-",
            ] {
                let mut rest = content.as_str();
                while let Some(pos) = rest.find(marker) {
                    let key_start = pos + marker.len() - "music-".len();
                    let tail = &rest[key_start..];
                    if let Some(end) = tail.find('"') {
                        let key = &tail[..end];
                        if !known.contains(key) {
                            missing.push(format!("{}: missing {key}", path.display()));
                        }
                        rest = &tail[end + 1..];
                    } else {
                        break;
                    }
                }
            }
        }
    }
    assert!(
        missing.is_empty(),
        "source references unknown Fluent keys:\n{}",
        missing.join("\n")
    );
}
