//! Application Fluent catalogs and locale-aware display text.

use std::sync::{LazyLock, OnceLock};

use enzui_core::localization::{
    self, Arguments, Catalog, CatalogBuilder, Locale, LocaleCategory, Localizer,
};

const ENGLISH: &str = include_str!("../assets/locales/en-US.ftl");

const CATALOGS: [(&str, &str); 10] = [
    ("en-US", ENGLISH),
    ("de", include_str!("../assets/locales/de.ftl")),
    ("es", include_str!("../assets/locales/es.ftl")),
    ("fr", include_str!("../assets/locales/fr.ftl")),
    ("hu", include_str!("../assets/locales/hu.ftl")),
    ("it", include_str!("../assets/locales/it.ftl")),
    ("nl", include_str!("../assets/locales/nl.ftl")),
    ("pl", include_str!("../assets/locales/pl.ftl")),
    ("pt-BR", include_str!("../assets/locales/pt-BR.ftl")),
    ("sv", include_str!("../assets/locales/sv.ftl")),
];

static CATALOG: LazyLock<Catalog> = LazyLock::new(|| {
    let mut builder = CatalogBuilder::new();
    for (locale, resource) in CATALOGS {
        builder
            .add_resource(locale, resource)
            .expect("valid bundled Music catalog");
    }
    builder.build()
});

static KEYS: LazyLock<Vec<String>> = LazyLock::new(|| {
    let mut keys: Vec<String> = ENGLISH
        .lines()
        .filter(|line| !line.starts_with([' ', '#', '-']))
        .filter_map(|line| line.split_once('=').map(|(key, _)| key.trim().to_owned()))
        .filter(|key| !key.is_empty())
        .collect();
    keys.sort();
    keys.dedup();
    keys
});

static STATIC_CACHE: [OnceLock<Vec<String>>; CATALOGS.len()] =
    [const { OnceLock::new() }; CATALOGS.len()];
static RATING_OPTIONS_CACHE: [OnceLock<[&'static str; 6]>; CATALOGS.len()] =
    [const { OnceLock::new() }; CATALOGS.len()];
static TRACK_PAGE_OPTIONS_CACHE: [OnceLock<[&'static str; 3]>; CATALOGS.len()] =
    [const { OnceLock::new() }; CATALOGS.len()];
static SLEEP_PRESET_LABELS_CACHE: [OnceLock<[&'static str; 7]>; CATALOGS.len()] =
    [const { OnceLock::new() }; CATALOGS.len()];

pub(crate) fn localizer() -> Localizer {
    let localizer = Localizer::new(
        CATALOG.clone(),
        localization::preferred_locales(),
        Locale::default(),
    );
    for category in LocaleCategory::ALL {
        let locale =
            localization::category_locale_from_env(category, |key| std::env::var(key).ok());
        let _ = localizer.set_category_locale(category, locale);
    }
    localizer
}

#[cfg(test)]
pub(crate) fn for_locale(tag: &str) -> Localizer {
    Localizer::new(
        CATALOG.clone(),
        vec![tag.parse().expect("valid test locale")],
        Locale::default(),
    )
}

pub(crate) fn current() -> Localizer {
    localization::scoped().unwrap_or_else(localizer)
}

pub(crate) fn text(key: &str) -> String {
    current().text(key)
}

pub(crate) fn text_with(key: &str, arguments: &Arguments<'_>) -> String {
    current().text_with(key, arguments)
}

pub(crate) fn text_pairs(
    key: &str,
    pairs: &[(&str, enzui_core::localization::Value<'_>)],
) -> String {
    let mut args = Arguments::new();
    for (name, value) in pairs {
        args.set((*name).to_owned(), value.clone());
    }
    current().text_with(key, &args)
}

fn active_tag_index() -> usize {
    let locale = current().locale().to_string();
    let base = locale.split("-u-").next().unwrap_or_default();
    let language = base.split('-').next().unwrap_or_default();
    CATALOGS
        .iter()
        .position(|(tag, _)| tag.eq_ignore_ascii_case(base))
        .or_else(|| {
            CATALOGS
                .iter()
                .position(|(tag, _)| tag.split('-').next() == Some(language))
        })
        .unwrap_or(0)
}

/// Resolves a zero-argument catalog key to a cached `&'static str` for the active locale.
pub(crate) fn tr(key: &'static str) -> &'static str {
    let Ok(index) = KEYS.binary_search_by(|candidate| candidate.as_str().cmp(key)) else {
        return key;
    };
    let slot = active_tag_index();
    let tag = CATALOGS[slot].0;
    let table = STATIC_CACHE[slot].get_or_init(|| {
        let loc = Localizer::new(
            CATALOG.clone(),
            vec![tag.parse().expect("bundled locale tag")],
            Locale::default(),
        );
        KEYS.iter().map(|id| loc.text(id)).collect()
    });
    &table[index]
}

pub(crate) fn rating_options() -> &'static [&'static str] {
    let slot = active_tag_index();
    RATING_OPTIONS_CACHE[slot].get_or_init(|| [tr("music-unrated"), "1", "2", "3", "4", "5"])
}

pub(crate) fn track_page_options() -> &'static [&'static str] {
    let slot = active_tag_index();
    TRACK_PAGE_OPTIONS_CACHE[slot].get_or_init(|| {
        [
            tr("music-track-tab-info"),
            tr("music-track-tab-lyrics"),
            tr("music-track-tab-tags"),
        ]
    })
}

pub(crate) fn sleep_preset_labels() -> &'static [&'static str] {
    let slot = active_tag_index();
    SLEEP_PRESET_LABELS_CACHE[slot].get_or_init(|| {
        [
            tr("music-sleep-5m"),
            tr("music-sleep-10m"),
            tr("music-sleep-15m"),
            tr("music-sleep-30m"),
            tr("music-sleep-45m"),
            tr("music-sleep-60m"),
            tr("music-sleep-end-of-track"),
        ]
    })
}

pub(crate) fn format_count(n: usize, singular: &str, plural: &str) -> String {
    let key = match (singular, plural) {
        ("track", "tracks") => Some("music-count-tracks"),
        ("album", "albums") => Some("music-count-albums"),
        ("artist", "artists") => Some("music-count-artists"),
        ("genre", "genres") => Some("music-count-genres"),
        ("tag", "tags") => Some("music-count-tags"),
        ("playlist", "playlists") => Some("music-count-playlists"),
        ("station", "stations") => Some("music-count-stations"),
        ("episode", "episodes") => Some("music-count-episodes"),
        ("podcast", "podcasts") => Some("music-count-podcasts"),
        ("song", "songs") => Some("music-count-songs"),
        _ => None,
    };
    if let Some(key) = key {
        let mut args = Arguments::new();
        args.set("count", n as u64);
        text_with(key, &args)
    } else {
        match n {
            0 => format!("No {plural}"),
            1 => format!("1 {singular}"),
            n => format!("{n} {plural}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{ContextAction, EqPreset, PickerTarget, PlaybackState, ReplayGainMode, SortMode, View};
    use crate::views;

    #[test]
    fn german_player_search_and_dialog_labels() {
        let german = for_locale("de-DE");
        german.scope(|| {
            let strip = |value: String| value.replace(['\u{2068}', '\u{2069}'], "");
            assert_eq!(text("music-app-title"), "Musik");
            assert_eq!(text("music-search-placeholder"), "Titel, Alben, Interpreten suchen");
            assert_eq!(strip(views::format_queue_count_sentence(1)), "1 Titel in der Warteschlange");
            assert_eq!(strip(views::format_queue_count_sentence(4)), "4 Titel in der Warteschlange");
            assert_eq!(strip(views::format_albums_header(0)), "Keine Alben");
            assert_eq!(strip(views::format_albums_header(1)), "1 Album");
            assert_eq!(strip(views::format_albums_header(3)), "3 Alben");
            assert_eq!(strip(views::format_artists_header(1)), "1 Interpret");
            assert_eq!(strip(views::format_artists_header(5)), "5 Interpreten");
            assert_eq!(strip(views::sort_trigger_label(SortMode::Album)), "Sortierung: Album");
            assert_eq!(strip(views::sort_trigger_label(SortMode::Artist)), "Sortierung: Interpret");
            assert_eq!(views::picker_prompt(PickerTarget::Track(1)), "Wählen Sie, wohin der Titel hinzugefügt werden soll");
            assert_eq!(View::Home.label(), "Titel");
            assert_eq!(View::Queue.label(), "Nächste Titel");
            assert_eq!(ContextAction::AddToPlaylist.label(), "Zur Wiedergabeliste hinzufügen…");
            assert_eq!(EqPreset::BassBoost.label(), "Bassverstärkung");
            assert_eq!(ReplayGainMode::Track.label(), "Titel");

            let mut playback = PlaybackState::default();
            playback.current_track_id = Some(1);
            playback.playing = true;
            assert_eq!(views::transport_status_label(&playback), Some("Aktuelle Wiedergabe"));
            playback.playing = false;
            assert_eq!(views::transport_status_label(&playback), Some("Pausiert"));
        });
    }
}
