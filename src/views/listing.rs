//! One keyed scroll surface for the sections of a large library or result set.
use super::*;
use enzui_core::virtual_sequence::VariableHeightModel;
use enzui_widgets::scroll_view::ScrollTranslation;
use std::rc::Rc;

#[derive(Clone, Copy, Debug)]
enum Entry {
    Heading(&'static str),
    Tracks(usize, usize),
    Artist(u64),
    Album(u64),
    Track(&'static str, u64),
    More(usize),
}

struct Rows(Vec<Entry>);
impl ItemProvider<Entry> for Rows {
    fn len(&self) -> u64 {
        self.0.len() as u64
    }
    fn item(&self, index: u64) -> Option<Entry> {
        self.0.get(index as usize).copied()
    }
}
impl KeyedProvider<Entry> for Rows {
    fn key(&self, index: u64) -> Option<SequenceKey> {
        self.item(index)
            .map(|row| SequenceKey::new(format!("{row:?}")))
    }
}

struct Listing {
    rows: Rc<Rows>,
    geometry: Rc<VariableHeightModel>,
}

impl Listing {
    fn new(library: &Library, rows: Vec<Entry>) -> Self {
        let geometry = VariableHeightModel::new(rows.iter().map(|entry| match entry {
            Entry::Heading(_) | Entry::Tracks(..) | Entry::More(_) => 44.0,
            Entry::Track(_, id) => track_row_height(!library.is_present(*id)),
            _ => track_row_height(false),
        }));
        Self {
            rows: Rc::new(Rows(rows)),
            geometry: Rc::new(geometry),
        }
    }

    fn view<'a>(
        &self,
        library: &'a Library,
        current: Option<u64>,
        theme: &'a EnzTheme,
        scroll: ScrollTranslation,
    ) -> Element<'a, Message> {
        let rows = self.rows.clone();
        let geometry = self.geometry.clone();
        iced::widget::responsive(move |available| {
            enzui_widgets::virtual_list::enz_virtual_list_with_geometry(
                rows.clone(),
                geometry.clone(),
                move |index, row| {
                    let empty = || Space::new().into();
                    match *row {
                        Entry::Heading(label) => container(
                            enz_text(crate::i18n::text(label))
                                .size(TextSize::Title3)
                                .heading(HeadingLevel::Section),
                        )
                        .center_y(Length::Fill)
                        .into(),
                        Entry::Tracks(visible, total) => iced::widget::row![
                            enz_text(crate::i18n::text("music-section-tracks"))
                                .size(TextSize::Title3)
                                .heading(HeadingLevel::Section),
                            h_space(),
                            enz_text(library::format_track_list_caption(visible, total))
                                .size(TextSize::Caption)
                                .color(theme::secondary_text_color(theme)),
                        ]
                        .align_y(Alignment::Center)
                        .into(),
                        Entry::Artist(id) => library
                            .artist(id)
                            .map(|artist| discovery::artist_result(artist, theme))
                            .unwrap_or_else(empty),
                        Entry::Album(id) => library
                            .album(id)
                            .map(|album| discovery::album_result(album, theme))
                            .unwrap_or_else(empty),
                        Entry::Track(section, id) => library
                            .tracks
                            .get(&id)
                            .map(|track| {
                                track_row(
                                    section,
                                    index as usize,
                                    track,
                                    current == Some(id),
                                    library.availability_of(id),
                                    theme,
                                )
                            })
                            .unwrap_or_else(empty),
                        Entry::More(total) => library::show_all(total, TrackListScope::Search),
                    }
                },
            )
            .viewport_height(available.height)
            .self_scrolling(scroll.clone())
            .into_element()
        })
        .into()
    }
}

type SearchCache = (String, SearchResults, Option<(bool, Listing)>);

#[derive(Default)]
pub(crate) struct BrowseCache {
    songs: Option<Listing>,
    order: Option<(SortMode, LibraryFilter, u64)>,
    search: Option<SearchCache>,
    revision: (u64, u64, u64),
    song_scroll: ScrollTranslation,
    search_scroll: ScrollTranslation,
}

impl BrowseCache {
    pub fn refresh(&mut self, library: &Library) {
        let revision = (
            library.revision(),
            library.track_identity_revision(),
            library.availability.revision,
        );
        if revision != self.revision {
            self.revision = revision;
            self.songs = None;
            self.search = None;
        }
    }

    pub fn order(&mut self, sort: SortMode, filter: LibraryFilter, stats: u64) {
        let key = (sort, filter, stats);
        if self.order != Some(key) || matches!(filter, LibraryFilter::Playlist(_)) {
            if self
                .order
                .is_some_and(|(old_sort, old_filter, _)| (old_sort, old_filter) != (sort, filter))
            {
                self.song_scroll.set(iced::Vector::ZERO);
            }
            self.songs = None;
            self.order = Some(key);
        }
    }

    pub fn songs<'a>(
        &mut self,
        library: &'a Library,
        current: Option<u64>,
        theme: &'a EnzTheme,
        tracks: &[u64],
        most: &[u64],
        recent: &[u64],
    ) -> Element<'a, Message> {
        self.songs
            .get_or_insert_with(|| {
                let mut rows: Vec<_> = tracks
                    .iter()
                    .map(|&id| Entry::Track("Tracks", id))
                    .collect();
                for (section, heading, ids) in [
                    ("Most Played", "music-section-most-played", most),
                    ("Recently Played", "music-section-recently-played", recent),
                ] {
                    if !ids.is_empty() {
                        rows.push(Entry::Heading(heading));
                        rows.extend(ids.iter().map(|&id| Entry::Track(section, id)));
                    }
                }
                Listing::new(library, rows)
            })
            .view(library, current, theme, self.song_scroll.clone())
    }

    pub fn results<'a>(&'a mut self, library: &Library, query: &str) -> &'a SearchResults {
        if self.search.as_ref().is_none_or(|(q, ..)| q != query) {
            self.search_scroll.set(iced::Vector::ZERO);
            self.search = Some((query.to_owned(), library.search(query), None));
        }
        &self.search.as_ref().unwrap().1
    }

    pub fn search<'a>(
        &mut self,
        library: &'a Library,
        current: Option<u64>,
        theme: &'a EnzTheme,
        expanded: bool,
    ) -> Element<'a, Message> {
        let (_, results, cached) = self.search.as_mut().expect("query resolved");
        if cached
            .as_ref()
            .is_none_or(|(previous, _)| *previous != expanded)
        {
            let mut rows = Vec::new();
            if !results.artists.is_empty() {
                rows.push(Entry::Heading("music-view-artists"));
                rows.extend(results.artists.iter().copied().map(Entry::Artist));
            }
            if !results.albums.is_empty() {
                rows.push(Entry::Heading("music-view-albums"));
                rows.extend(results.albums.iter().copied().map(Entry::Album));
            }
            let total = results.tracks.len();
            if total > 0 {
                let visible = track_list_visible(total, expanded);
                rows.push(Entry::Tracks(visible, total));
                rows.extend(
                    results.tracks[..visible]
                        .iter()
                        .map(|&id| Entry::Track("Tracks", id)),
                );
                if visible < total {
                    rows.push(Entry::More(total));
                }
            }
            *cached = Some((expanded, Listing::new(library, rows)));
        }
        cached
            .as_ref()
            .unwrap()
            .1
            .view(library, current, theme, self.search_scroll.clone())
    }
}
