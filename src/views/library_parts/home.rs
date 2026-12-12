//! The Songs view and the capped track-list section it shares with Search.

use super::rows::{filter_chip, track_row};
use super::*;
use iced::widget::column;

// Home view

/// The Add Folder action's label (Songs titlebar, Settings › Library and
/// the empty library); opens the native XDG directory chooser.
pub const ADD_FOLDER_LABEL: &str = "Add Folder";

/// The Add Folder button's stable widget id; its icon label is not a
/// plain-text selector target.
pub const ADD_FOLDER_ID: &str = "music-app-add-folder";

/// The per-folder trash control's accessible label and tooltip, on the
/// Settings Library page.
pub const REMOVE_FOLDER_LABEL: &str = "Remove folder";

/// The label on the control that lifts a track list's page cap.
///
/// It carries the total, so the user learns how much was withheld.
pub fn format_show_all_tracks(total: usize) -> String {
    let mut args = enzui_core::localization::Arguments::new();
    args.set("total", total as u64);
    crate::i18n::text_with("music-show-all-tracks", &args)
}

/// The caption beside a track-list heading: `"50 of 120 shown"` while
/// truncated, `"120 shown"` when complete, never a clamped
/// `format!("{} shown", ids.len().min(50))`.
pub fn format_track_list_caption(visible: usize, total: usize) -> String {
    let mut args = enzui_core::localization::Arguments::new();
    args.set("total", total as u64);
    if visible < total {
        args.set("visible", visible as u64);
        crate::i18n::text_with("music-shown-of-total", &args)
    } else {
        crate::i18n::text_with("music-total-shown", &args)
    }
}

/// A heading, capped track list and disclosure of the cap, shared by Home's
/// library list and Search's `Tracks` section.
///
/// Whenever `visible < total`, the frame carries the
/// `"{visible} of {total} shown"` caption and a `Show all {total} tracks`
/// control that renders every remaining row.
#[allow(clippy::too_many_arguments)]
pub(crate) fn track_list_section<'a>(
    heading: &'static str,
    ids: &[u64],
    library: &'a Library,
    playback: &PlaybackState,
    enz_theme: &'a EnzTheme,
    scope: TrackListScope,
    expansion: TrackListExpansion,
) -> Element<'a, Message> {
    let tc = theme::text_color(enz_theme);
    let sc = theme::secondary_text_color(enz_theme);

    let total = ids.len();
    let visible = track_list_visible(total, expansion.is_expanded(scope));

    let mut section = column![].spacing(enz_theme.spacing.sm());
    let library_list = heading == "Tracks" && scope == TrackListScope::Library;
    let display_heading = match heading {
        "Tracks" => crate::i18n::text("music-section-tracks"),
        "Most Played" => crate::i18n::text("music-section-most-played"),
        "Recently Played" => crate::i18n::text("music-section-recently-played"),
        other => other.to_owned(),
    };
    if !library_list {
        section = section.push(
            row![
                enz_text(display_heading)
                    .size(TextSize::Title3)
                    .color(tc)
                    // Section rung under the page title in the titlebar.
                    .heading(HeadingLevel::Section),
                h_space(),
                enz_text(format_track_list_caption(visible, total))
                    .size(TextSize::Caption)
                    .color(sc),
            ]
            .align_y(Alignment::Center),
        );
    }
    // The library list's count is the header's stats line, and the `Show all`
    // control at the list's end discloses the cap, so it takes no caption row.
    let rows = ids.iter().take(visible).enumerate().fold(
        column![].spacing(enz_theme.spacing.space0),
        |col, (i, &id)| {
            if let Some(track) = library.tracks.get(&id) {
                let is_playing = playback.current_track_id == Some(id);
                col.push(track_row(
                    heading,
                    i,
                    track,
                    is_playing,
                    library.availability_of(id),
                    enz_theme,
                ))
            } else {
                col
            }
        },
    );
    section = section.push(rows);

    // Shown only while rows are withheld.
    if visible < total {
        section = section.push(show_all(total, scope));
    }

    section.into()
}

pub(crate) fn show_all<'a>(total: usize, scope: TrackListScope) -> Element<'a, Message> {
    row![
        enz_button(
            format_show_all_tracks(total),
            Message::ExpandTrackList(scope),
        )
        .id(enzui_core::identity::derive_id(
            "music-expand-tracks",
            &format!("{scope:?}")
        ))
        .kind(ButtonKind::Quiet)
        .size(ButtonSize::Sm)
        .icon("chevron-down")
        .into_element(),
        h_space(),
    ]
    .align_y(Alignment::Center)
    .into()
}

#[derive(Debug, PartialEq)]
pub(crate) struct HomeProjection {
    ids: Vec<u64>,
    most_played: Vec<u64>,
    recently_played: Vec<u64>,
    total_duration_secs: f64,
}

#[derive(PartialEq, Eq)]
struct HomeProjectionKey {
    index_revision: u64,
    track_revision: u64,
    stats_revision: u64,
    sort_mode: SortMode,
    filter: LibraryFilter,
}

#[derive(Default)]
pub(crate) struct HomeProjectionCache {
    entry: Option<(HomeProjectionKey, HomeProjection)>,
}

impl HomeProjectionCache {
    pub(crate) fn get(
        &mut self,
        library: &Library,
        sort_mode: SortMode,
        filter: LibraryFilter,
    ) -> &HomeProjection {
        let key = HomeProjectionKey {
            index_revision: library.revision(),
            track_revision: library.track_identity_revision(),
            stats_revision: library.track_stats_revision(),
            sort_mode,
            filter,
        };
        // Playlist membership can change between library revisions.
        if matches!(filter, LibraryFilter::Playlist(_))
            || self.entry.as_ref().is_none_or(|(cached, _)| *cached != key)
        {
            return &self
                .entry
                .insert((key, HomeProjection::build(library, sort_mode, filter)))
                .1;
        }
        &self.entry.as_ref().expect("matching projection").1
    }
}

impl HomeProjection {
    fn build(library: &Library, sort_mode: SortMode, filter: LibraryFilter) -> Self {
        let ids = library.ordered_tracks(sort_mode, filter);
        let total_duration_secs = if filter == LibraryFilter::None {
            library.total_duration()
        } else {
            ids.iter()
                .filter_map(|id| library.tracks.get(id))
                .map(|t| t.duration_secs)
                .sum()
        };
        let most_played = if ids.is_empty() {
            Vec::new()
        } else {
            library.most_played_ids(filter, 10)
        };
        let recently_played = if ids.is_empty() {
            Vec::new()
        } else {
            library.recently_played_ids(filter, 10)
        };
        Self {
            ids,
            most_played,
            recently_played,
            total_duration_secs,
        }
    }
}

/// The Songs header's facts with their glyphs: the library's tracks, albums
/// and length, or a filter's tracks and length.
fn songs_stats_with_duration(
    library: &Library,
    track_count: usize,
    total_duration_secs: f64,
    filter: LibraryFilter,
) -> Vec<(&'static str, String)> {
    if filter == LibraryFilter::None {
        vec![
            (
                "music",
                format_count(library.track_count(), "track", "tracks"),
            ),
            (
                "disc",
                format_count(library.albums.len(), "album", "albums"),
            ),
            ("clock", format_duration(total_duration_secs)),
        ]
    } else {
        vec![
            ("music", format_count(track_count, "track", "tracks")),
            ("clock", format_duration(total_duration_secs)),
        ]
    }
}

/// The Songs page. Its title, Play/Shuffle, Sort (with the rated filter)
/// and Add Folder live in the titlebar; library folders are managed in
/// Settings › Library.
#[allow(clippy::too_many_arguments)]
pub(crate) fn home_view<'a>(
    library: &'a Library,
    playback: &PlaybackState,
    enz_theme: &'a EnzTheme,
    filter: LibraryFilter,
    expansion: TrackListExpansion,
    progress: Option<crate::library_watch::ScanProgress>,
    browse: &mut BrowseCache,
    projection: &HomeProjection,
) -> Element<'a, Message> {
    let sc = theme::secondary_text_color(enz_theme);
    let ids = &projection.ids;
    let mut content = column![]
        .spacing(enz_theme.spacing.md())
        .padding(super::page_padding(enz_theme));

    if let Some(progress) = progress {
        let mut args = enzui_core::localization::Arguments::new();
        args.set("count", progress.count as u64);
        content = content.push(
            enz_text(format!(
                "{}… {}",
                crate::i18n::text("music-badge-checking"),
                crate::i18n::text_with("music-count-tracks", &args)
            ))
            .size(TextSize::Footnote)
            .color(sc),
        );
        if library.track_count() == 0 {
            for track in progress.sample.iter() {
                content = content.push(
                    row![
                        track_artwork(
                            track.cover.as_ref(),
                            track.display_album().to_string(),
                            enz_theme
                        ),
                        column![
                            enz_text(track.display_title().to_string())
                                .full_width()
                                .single_line_elided(),
                            enz_text(track.display_artist().to_string())
                                .size(TextSize::Footnote)
                                .color(sc)
                                .full_width()
                                .single_line_elided(),
                        ]
                        .width(Length::Fill),
                    ]
                    .spacing(layout::TrackRowLayout::SPACING)
                    .align_y(Alignment::Center),
                );
            }
            return crate::views::page_scroll(content);
        }
    }

    if library.track_count() > 0 {
        // Each fact led by its glyph, spaced apart rather than run together
        // with separators.
        let mut header = row![]
            .spacing(enz_theme.spacing.lg())
            .align_y(Alignment::Center);
        for (icon, fact) in
            songs_stats_with_duration(library, ids.len(), projection.total_duration_secs, filter)
        {
            header = header.push(
                row![
                    enz_icon(icon)
                        .size(enz_theme.sizing.icon_xs)
                        .tint(sc)
                        .into_element(),
                    enz_text(fact).size(TextSize::Footnote).color(sc),
                ]
                .spacing(enz_theme.spacing.xs())
                .align_y(Alignment::Center),
            );
        }
        header = header.push(h_space());
        // A genre is the titlebar's title (with its way back); only the
        // rated filter, toggled from the Sort menu, keeps a clearing chip.
        if filter == LibraryFilter::Rated
            && let Some(chip) = filter_chip(filter, library)
        {
            header = header.push(chip);
        }
        // On the rows' content edge.
        content = content.push(
            container(header).padding(
                Padding::new(0.0)
                    .left(layout::TrackRowLayout::PAD_L)
                    .right(layout::TrackRowLayout::PAD_L),
            ),
        );
    }

    if ids.len() > track_list_visible(ids.len(), false)
        && expansion.is_expanded(TrackListScope::Library)
    {
        browse.refresh(library);
        let rows = browse.songs(
            library,
            playback.current_track_id,
            enz_theme,
            ids,
            &projection.most_played,
            &projection.recently_played,
        );
        return content.push(rows).height(Length::Fill).into();
    }
    if !ids.is_empty() {
        content = content.push(track_list_section(
            "Tracks",
            ids,
            library,
            playback,
            enz_theme,
            TrackListScope::Library,
            expansion,
        ));
        if !projection.most_played.is_empty() {
            content = content.push(track_list_section(
                "Most Played",
                &projection.most_played,
                library,
                playback,
                enz_theme,
                TrackListScope::Library,
                expansion,
            ));
        }
        if !projection.recently_played.is_empty() {
            content = content.push(track_list_section(
                "Recently Played",
                &projection.recently_played,
                library,
                playback,
                enz_theme,
                TrackListScope::Library,
                expansion,
            ));
        }
    } else if library.track_count() > 0 && filter != LibraryFilter::None {
        content = content.push(empty_state_owned(
            "search",
            format_no_matches_for(&filter_display_value(filter, library).unwrap_or_default()),
            crate::i18n::text("music-try-clearing-filter"),
        ));
    } else if !library.folders.is_empty() {
        content = content.push(
            enz_status_page(crate::i18n::text("music-no-audio-files-found"))
                .icon("file-music")
                .description(crate::i18n::text("music-folders-empty-description"))
                .variant(StatusPageVariant::Inline)
                .primary_action(
                    Action::new(
                        "music.open-library-preferences",
                        Message::OpenLibraryPreferences,
                    )
                    .with_label(crate::i18n::text("music-manage-folders")),
                )
                .into_element(),
        );
    } else {
        content = content.push(
            enz_status_page(crate::i18n::text("music-library-empty-title"))
                .icon("music")
                .description(crate::i18n::text("music-library-empty-description"))
                .variant(StatusPageVariant::Inline)
                .primary_action(
                    Action::new("music.add-folder", Message::AddFolder)
                        .with_label(crate::i18n::text("music-add-folder")),
                )
                .into_element(),
        );
    }

    crate::views::page_scroll(content)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library_watch_tests::track;

    #[test]
    fn songs_refresh_after_library_and_view_changes() {
        let mut library = Library::new();
        let mut newer = track("/music/z.wav", "Z", 0);
        newer.added_at += 1;
        let z = library.add_track(newer);
        let a = library.add_track(track("/music/a.wav", "A", 0));
        library.reindex();
        let mut cache = HomeProjectionCache::default();
        let all = LibraryFilter::None;
        let title = SortMode::Title;
        assert_eq!(cache.get(&library, title, all).ids, [a, z]);
        assert_eq!(cache.get(&library, SortMode::Recent, all).ids, [z, a]);
        let projection = cache.get(&library, SortMode::MostPlayed, all);
        assert_eq!(projection.ids, [a, z]);
        assert!(projection.most_played.is_empty());
        assert!(projection.recently_played.is_empty());

        library.credit_play(z, 100);
        let projection = cache.get(&library, SortMode::MostPlayed, all);
        assert_eq!(projection.ids, [z, a]);
        assert_eq!(projection.most_played, [z]);
        assert_eq!(projection.recently_played, [z]);
        assert_eq!(cache.get(&library, title, all).ids, [a, z]);
        assert!(
            cache
                .get(&library, title, LibraryFilter::Rated)
                .ids
                .is_empty()
        );
        library.set_rating("/music/z.wav".into(), 5);
        assert_eq!(cache.get(&library, title, LibraryFilter::Rated).ids, [z]);
        assert_eq!(cache.get(&library, title, all).ids, [a, z]);

        let mut changed = track("/music/z.wav", "0", 0);
        changed.duration_secs = 75.0;
        assert_eq!(library.merge_scanned_track(changed), z);
        library.reindex();
        let projection = cache.get(&library, title, all);
        assert_eq!(projection.ids, [z, a]);
        assert_eq!(projection.total_duration_secs, 255.0);
        let b = library.add_track(track("/music/b.wav", "B", 0));
        assert_eq!(cache.get(&library, title, all).ids, [z, a, b]);
        assert!(library.remove_track(z));
        let projection = cache.get(&library, title, all);
        assert_eq!(projection.ids, [a, b]);
        assert!(projection.most_played.is_empty());
        assert!(projection.recently_played.is_empty());

        let playlist = library.create_playlist("Favorites".into()).unwrap();
        let filter = LibraryFilter::Playlist(playlist);
        assert!(cache.get(&library, title, filter).ids.is_empty());
        library.add_track_to_playlist(playlist, a);
        assert_eq!(cache.get(&library, title, filter).ids, [a]);
        library.remove_track_from_playlist(playlist, a);
        assert!(cache.get(&library, title, filter).ids.is_empty());
    }
}
