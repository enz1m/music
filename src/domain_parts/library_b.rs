//! Library queries: recent plays and search.

use super::*;

impl Library {
    /// The most recently played track ids under a filter, newest first, capped
    /// at `limit`. Never-played tracks are excluded.
    pub fn recently_played_ids(&self, filter: LibraryFilter, limit: usize) -> Vec<u64> {
        let mut ids: Vec<u64> = self
            .ids_for_filter(filter)
            .into_iter()
            .filter(|id| {
                // A play counts once either the persisted `last_played_unix` or
                // the in-session `last_played_seq` is set.
                self.tracks
                    .get(id)
                    .map(|t| t.last_played_unix > 0 || t.last_played_seq > 0)
                    .unwrap_or(false)
            })
            .collect();
        ids.sort_by(|a, b| {
            let track_a = self.tracks.get(a);
            let track_b = self.tracks.get(b);
            let ua = track_a.map(|t| t.last_played_unix).unwrap_or(0);
            let ub = track_b.map(|t| t.last_played_unix).unwrap_or(0);
            let sa = track_a.map(|t| t.last_played_seq).unwrap_or(0);
            let sb = track_b.map(|t| t.last_played_seq).unwrap_or(0);
            // Wall-clock second first so order survives a restart; the session
            // seq breaks same-second ties, then title.
            ub.cmp(&ua).then_with(|| sb.cmp(&sa)).then_with(|| {
                let ta = self.sort_keys.get(a).map(|keys| keys.title.as_str());
                let tb = self.sort_keys.get(b).map(|keys| keys.title.as_str());
                ta.cmp(&tb)
            })
        });
        ids.truncate(limit);
        ids
    }

    pub fn rating(&self, id: u64) -> u8 {
        self.tracks
            .get(&id)
            .map(|track| self.rating_for_path(&track.path))
            .unwrap_or(0)
    }

    pub fn rating_for_path(&self, path: &std::path::Path) -> u8 {
        self.user_ratings.get(path).copied().unwrap_or(0)
    }

    pub fn ratings(&self) -> impl Iterator<Item = (&PathBuf, &u8)> {
        self.user_ratings.iter()
    }

    pub fn restore_ratings(&mut self, records: impl Iterator<Item = (PathBuf, u8)>) {
        let ratings: std::collections::BTreeMap<PathBuf, u8> = records
            .filter(|(path, rating)| {
                (1..=5).contains(rating) && path.as_os_str().len() <= MAX_PERSISTED_PATH_BYTES
            })
            .take(MAX_PERSISTED_TRACKS)
            .collect();
        if self.user_ratings != ratings {
            self.user_rating_bytes = ratings
                .keys()
                .map(|path: &PathBuf| path.as_os_str().len())
                .sum();
            self.user_ratings = ratings;
            self.track_stats_revision = self.track_stats_revision.saturating_add(1);
        }
    }

    pub fn set_rating(&mut self, path: PathBuf, rating: u8) -> bool {
        if rating > 5
            || path.as_os_str().len() > MAX_PERSISTED_PATH_BYTES
            || self.rating_for_path(&path) == rating
            || (rating > 0
                && !self.user_ratings.contains_key(&path)
                && (self.user_ratings.len() >= MAX_PERSISTED_TRACKS
                    || self
                        .user_rating_bytes
                        .saturating_add(path.as_os_str().len())
                        > MAX_AGGREGATE_STRING_BYTES))
        {
            return false;
        }
        if rating == 0 {
            self.user_rating_bytes -= path.as_os_str().len();
            self.user_ratings.remove(&path);
        } else {
            if !self.user_ratings.contains_key(&path) {
                self.user_rating_bytes += path.as_os_str().len();
            }
            self.user_ratings.insert(path, rating);
        }
        self.track_stats_revision = self.track_stats_revision.saturating_add(1);
        true
    }

    pub fn track_count(&self) -> usize {
        self.tracks.len()
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// The counter persistence compares instead of walking every track; see
    /// the `track_identity_revision` field.
    pub fn track_identity_revision(&self) -> u64 {
        self.track_identity_revision
    }

    pub fn album(&self, id: u64) -> Option<&Album> {
        self.album_positions
            .get(&id)
            .and_then(|&position| self.albums.get(position))
    }

    pub fn artist(&self, id: u64) -> Option<&Artist> {
        self.artist_positions
            .get(&id)
            .and_then(|&position| self.artists.get(position))
    }

    pub fn total_duration(&self) -> f64 {
        self.tracks.values().map(|t| t.duration_secs).sum()
    }

    /// Played tracks under the filter, in Most Played order, capped at `limit`.
    pub(crate) fn most_played_ids(&self, filter: LibraryFilter, limit: usize) -> Vec<u64> {
        if limit == 0 {
            return Vec::new();
        }
        let mut ids = self.ids_for_filter(filter);
        ids.retain(|id| {
            self.tracks
                .get(id)
                .is_some_and(|track| track.play_count > 0)
        });
        let compare = |a: &u64, b: &u64| self.compare_most_played(*a, *b);
        if ids.len() > limit {
            ids.select_nth_unstable_by(limit, compare);
            ids.truncate(limit);
        }
        ids.sort_unstable_by(compare);
        ids
    }

    fn compare_most_played(&self, a: u64, b: u64) -> std::cmp::Ordering {
        match (self.tracks.get(&a), self.tracks.get(&b)) {
            (Some(ta), Some(tb)) => tb
                .play_count
                .cmp(&ta.play_count)
                .then_with(|| track_tie_break(&self.sort_keys, (a, ta), (b, tb))),
            _ => a.cmp(&b),
        }
    }

    fn ids_for_filter(&self, filter: LibraryFilter) -> Vec<u64> {
        match filter {
            LibraryFilter::Rated => self
                .track_order
                .iter()
                .copied()
                .filter(|id| self.rating(*id) > 0)
                .collect(),
            LibraryFilter::None => self.track_order.clone(),
            LibraryFilter::Artist(aid) => self
                .artist(aid)
                .map(|a| a.track_ids.clone())
                .unwrap_or_default(),
            LibraryFilter::Album(aid) => self
                .album(aid)
                .map(|a| a.track_ids.clone())
                .unwrap_or_default(),
            LibraryFilter::Genre(gid) => self
                .genres
                .iter()
                .find(|g| g.id == gid)
                .map(|g| g.track_ids.clone())
                .unwrap_or_default(),
            LibraryFilter::Tag(tid) => self
                .tags
                .iter()
                .find(|t| t.id == tid)
                .map(|t| t.track_ids.clone())
                .unwrap_or_default(),
            LibraryFilter::Playlist(pid) => self
                .playlists
                .iter()
                .find(|p| p.id == pid)
                .map(|p| p.track_ids.clone())
                .unwrap_or_default(),
        }
    }

    /// Track ids in `sort` order, restricted by `filter`; the single source of
    /// the master track list ordering.
    pub fn ordered_tracks(&self, sort: SortMode, filter: LibraryFilter) -> Vec<u64> {
        let mut ids = self.ids_for_filter(filter);
        let tracks = &self.tracks;
        let keys = &self.sort_keys;
        // Every mode ends in the same title/path tie-break, so equal primary
        // keys never fall back to insertion or hash iteration order.
        let tie =
            |a: &u64, b: &u64, ta: &Track, tb: &Track| track_tie_break(keys, (*a, ta), (*b, tb));
        match sort {
            SortMode::Rating => ids.sort_by(|a, b| {
                self.rating(*b).cmp(&self.rating(*a)).then_with(|| {
                    match (tracks.get(a), tracks.get(b)) {
                        (Some(ta), Some(tb)) => tie(a, b, ta, tb),
                        _ => a.cmp(b),
                    }
                })
            }),
            SortMode::Album => ids.sort_by(|a, b| match (tracks.get(a), tracks.get(b)) {
                (Some(ta), Some(tb)) => keys
                    .get(a)
                    .map(|key| key.album.as_str())
                    .cmp(&keys.get(b).map(|key| key.album.as_str()))
                    .then(ta.disc_no.cmp(&tb.disc_no))
                    .then(ta.track_no.cmp(&tb.track_no))
                    .then_with(|| tie(a, b, ta, tb)),
                _ => a.cmp(b),
            }),
            SortMode::Artist => ids.sort_by(|a, b| match (tracks.get(a), tracks.get(b)) {
                (Some(ta), Some(tb)) => keys
                    .get(a)
                    .map(|key| (key.artist.as_str(), key.album.as_str()))
                    .cmp(
                        &keys
                            .get(b)
                            .map(|key| (key.artist.as_str(), key.album.as_str())),
                    )
                    .then(ta.disc_no.cmp(&tb.disc_no))
                    .then(ta.track_no.cmp(&tb.track_no))
                    .then_with(|| tie(a, b, ta, tb)),
                _ => a.cmp(b),
            }),
            SortMode::Title => ids.sort_by(|a, b| match (tracks.get(a), tracks.get(b)) {
                (Some(ta), Some(tb)) => tie(a, b, ta, tb),
                _ => a.cmp(b),
            }),
            SortMode::Recent => ids.sort_by(|a, b| match (tracks.get(a), tracks.get(b)) {
                (Some(ta), Some(tb)) => tb
                    .added_at
                    .cmp(&ta.added_at)
                    .then_with(|| tie(a, b, ta, tb)),
                _ => a.cmp(b),
            }),
            SortMode::MostPlayed => ids.sort_by(|a, b| self.compare_most_played(*a, *b)),
            // Shuffle is a deterministic hash permutation, so the render order is
            // stable across keystrokes; ties resolve by title and path.
            SortMode::Shuffle => ids.sort_by(|a, b| {
                let ka = shuffle_key(*a);
                let kb = shuffle_key(*b);
                match (tracks.get(a), tracks.get(b)) {
                    (Some(ta), Some(tb)) => ka.cmp(&kb).then_with(|| tie(a, b, ta, tb)),
                    _ => ka.cmp(&kb).then_with(|| a.cmp(b)),
                }
            }),
        }
        ids
    }

    // Playlists

    /// Install playlists restored from storage and reserve ids past the highest.
    ///
    /// Track ids start empty and [`Self::add_track`] resolves each stored path
    /// as scan results arrive. The persistence loader already refuses duplicate
    /// ids, so this installs the set as-is.
    pub(crate) fn restore_playlists(&mut self, playlists: Vec<Playlist>) {
        self.playlist_ids
            .reserve_past(playlists.iter().map(|p| p.id).max());
        self.playlists = playlists;
        self.rebuild_playlist_index();
        self.rebuild_playlist_positions();
    }

    /// Rebuild `playlist_index` from every playlist's saved paths, in playlist
    /// order so membership resolution is deterministic.
    fn rebuild_playlist_index(&mut self) {
        let mut index: HashMap<PathBuf, Vec<u64>> = HashMap::new();
        for playlist in &self.playlists {
            for path in &playlist.track_paths {
                let entry = index.entry(path.clone()).or_default();
                if !entry.contains(&playlist.id) {
                    entry.push(playlist.id);
                }
            }
        }
        self.playlist_index = index;
    }

    pub(crate) fn follow_moves(&mut self, moved: &HashMap<PathBuf, PathBuf>) {
        for playlist in &mut self.playlists {
            for path in &mut playlist.track_paths {
                if let Some(new) = moved.get(path) {
                    path.clone_from(new);
                }
            }
        }
        self.rebuild_playlist_index();
        for (old, new) in moved {
            if let Some(id) = self.path_index.remove(old)
                && let Some(track) = self.tracks.get_mut(&id)
            {
                self.identity_index.remove(track.identity());
                track.path.clone_from(new);
                track.host_path = None;
                self.path_index.insert(new.clone(), id);
                self.identity_index.insert(new.clone(), id);
            }
        }
        self.track_identity_revision = self.track_identity_revision.wrapping_add(1);
        self.track_stats_revision = self.track_stats_revision.wrapping_add(1);
    }

    /// Create a new empty playlist, returning its id, or `None` when the
    /// playlist id space is exhausted (no playlist is created).
    pub fn create_playlist(&mut self, name: String) -> Option<u64> {
        let id = self.playlist_ids.allocate()?;
        self.playlist_positions.insert(id, self.playlists.len());
        self.playlists.push(Playlist {
            id,
            name,
            track_paths: Vec::new(),
            track_ids: Vec::new(),
        });
        Some(id)
    }

    pub fn add_track_to_playlist(&mut self, playlist_id: u64, track_id: u64) {
        let track_path = match self.tracks.get(&track_id) {
            Some(t) => t.path.clone(),
            None => return,
        };
        if let Some(p) = self.playlists.iter_mut().find(|p| p.id == playlist_id)
            && !p.track_ids.contains(&track_id)
        {
            p.track_ids.push(track_id);
            p.track_paths.push(track_path.clone());
            let entry = self.playlist_index.entry(track_path).or_default();
            if !entry.contains(&playlist_id) {
                entry.push(playlist_id);
            }
        }
    }

    /// Create one named playlist from a fully parsed report and add every valid
    /// row, returning the new id and bounded counts.
    ///
    /// All admitted paths are kept in `track_paths`, so a path with no current
    /// library track resolves later through
    /// [`Self::resolve_playlist_membership`]. Returns `None` only when the
    /// playlist id space is exhausted.
    pub fn import_paths_as_playlist(
        &mut self,
        name: String,
        report: &crate::playlist_io::ParseReport,
    ) -> Option<(u64, ImportCounts)> {
        let id = self.create_playlist(name)?;
        let slot = self
            .playlist_slot(id)
            .expect("a just-created playlist has a position");
        let mut imported = 0usize;
        let mut missing = 0usize;
        // Tracks from a portal folder are listed in playlist files by their host path.
        let portal_paths: std::collections::HashMap<PathBuf, PathBuf> = self
            .tracks
            .values()
            .filter_map(|track| Some((track.host_path.clone()?, track.path.clone())))
            .collect();
        for path in &report.paths {
            let path = portal_paths.get(path).unwrap_or(path);
            // The parser already deduplicates paths; this keeps the index consistent.
            if self.playlists[slot].track_paths.contains(path) {
                continue;
            }
            self.playlists[slot].track_paths.push(path.clone());
            let entry = self.playlist_index.entry(path.clone()).or_default();
            if !entry.contains(&id) {
                entry.push(id);
            }
            if let Some(tid) = self.track_id_for_path(path) {
                if !self.playlists[slot].track_ids.contains(&tid) {
                    self.playlists[slot].track_ids.push(tid);
                }
                imported += 1;
            } else {
                missing += 1;
            }
        }
        Some((
            id,
            ImportCounts {
                imported,
                missing,
                duplicate: report.duplicate,
                refused: report.refused,
            },
        ))
    }

    /// The ordered durable track paths of a playlist, for export, or `None` for
    /// an unknown id. Tracks missing from the library still export, and tracks from
    /// a portal folder export their host path.
    #[must_use]
    pub fn playlist_export_paths(&self, playlist_id: u64) -> Option<Vec<PathBuf>> {
        let slot = self.playlist_slot(playlist_id)?;
        Some(
            self.playlists[slot]
                .track_paths
                .iter()
                .map(|path| {
                    self.track_id_for_path(path)
                        .and_then(|id| self.tracks.get(&id))
                        .map_or(path.as_path(), Track::identity)
                        .to_path_buf()
                })
                .collect(),
        )
    }

    /// Remove a track from a playlist, returning the saved paths that named it
    /// and where they were, for [`Self::restore_to_playlist`].
    pub fn remove_track_from_playlist(
        &mut self,
        playlist_id: u64,
        track_id: u64,
    ) -> Vec<(usize, PathBuf)> {
        let Some(track) = self.tracks.get(&track_id) else {
            return Vec::new();
        };
        let names_track = |path: &PathBuf| {
            *path == track.path
                || track.host_path.as_ref() == Some(path)
                || self.path_index.get(path) == Some(&track_id)
        };
        let Some(playlist) = self.playlists.iter_mut().find(|p| p.id == playlist_id) else {
            return Vec::new();
        };
        playlist.track_ids.retain(|&id| id != track_id);
        // The two lists differ in length while a saved path has no track, so the
        // path is matched by itself.
        let removed: Vec<(usize, PathBuf)> = playlist
            .track_paths
            .iter()
            .enumerate()
            .filter(|(_, path)| names_track(path))
            .map(|(at, path)| (at, path.clone()))
            .collect();
        for (at, _) in removed.iter().rev() {
            playlist.track_paths.remove(*at);
        }
        for (_, path) in &removed {
            if let Some(entry) = self.playlist_index.get_mut(path) {
                entry.retain(|&pid| pid != playlist_id);
                if entry.is_empty() {
                    self.playlist_index.remove(path);
                }
            }
        }
        removed
    }

    /// Put back what [`Self::remove_track_from_playlist`] took out.
    pub fn restore_to_playlist(&mut self, playlist_id: u64, removed: Vec<(usize, PathBuf)>) {
        let Some(slot) = self.playlist_slot(playlist_id) else {
            return;
        };
        for (at, path) in removed {
            let id = self.track_id_for_path(&path);
            let playlist = &mut self.playlists[slot];
            if playlist.track_paths.contains(&path) {
                continue;
            }
            let at = at.min(playlist.track_paths.len());
            playlist.track_paths.insert(at, path.clone());
            if let Some(id) = id
                && !playlist.track_ids.contains(&id)
            {
                playlist.track_ids.push(id);
            }
            let entry = self.playlist_index.entry(path).or_default();
            if !entry.contains(&playlist_id) {
                entry.push(playlist_id);
            }
        }
        self.order_playlist(slot);
    }

    /// Put a playlist's tracks in the order of its saved paths. A scan finds
    /// them in the order of the folders.
    fn order_playlist(&mut self, slot: usize) {
        let playlist = &mut self.playlists[slot];
        let position: HashMap<&std::path::Path, usize> = playlist
            .track_paths
            .iter()
            .enumerate()
            .map(|(at, path)| (path.as_path(), at))
            .collect();
        let tracks = &self.tracks;
        playlist.track_ids.sort_by_cached_key(|id| {
            tracks
                .get(id)
                .and_then(|track| {
                    position
                        .get(track.path.as_path())
                        .or_else(|| position.get(track.host_path.as_deref()?))
                })
                .copied()
                .unwrap_or(usize::MAX)
        });
    }

    pub(crate) fn order_playlists(&mut self) {
        for slot in 0..self.playlists.len() {
            self.order_playlist(slot);
        }
    }

    pub fn delete_playlist(&mut self, playlist_id: u64) {
        if let Some(p) = self.playlists.iter().find(|p| p.id == playlist_id) {
            for path in &p.track_paths {
                if let Some(entry) = self.playlist_index.get_mut(path) {
                    entry.retain(|&pid| pid != playlist_id);
                }
            }
            self.playlist_index.retain(|_, entry| !entry.is_empty());
        }
        self.playlists.retain(|p| p.id != playlist_id);
        self.rebuild_playlist_positions();
    }

    /// Rename a playlist, preserving its tracks; `false` when the id is unknown.
    ///
    /// Ids are never reused. The caller validates with
    /// [`Library::validate_playlist_name`].
    pub fn rename_playlist(&mut self, playlist_id: u64, new_name: String) -> bool {
        if let Some(p) = self.playlists.iter_mut().find(|p| p.id == playlist_id) {
            p.name = new_name;
            true
        } else {
            false
        }
    }

    /// Validate a proposed playlist name, returning the trimmed name to commit
    /// or the reason it is rejected.
    ///
    /// `target_id` is excluded from the duplicate check, so re-submitting a
    /// playlist's own current name is accepted. Length is counted in Unicode
    /// scalar values.
    pub fn validate_playlist_name(
        &self,
        target_id: u64,
        raw: &str,
    ) -> Result<String, PlaylistNameError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(PlaylistNameError::Empty);
        }
        if trimmed.chars().count() > MAX_PLAYLIST_NAME_LEN {
            return Err(PlaylistNameError::TooLong);
        }
        if self
            .playlists
            .iter()
            .any(|p| p.id != target_id && p.name == trimmed)
        {
            return Err(PlaylistNameError::Duplicate);
        }
        Ok(trimmed.to_string())
    }

    /// Create a playlist from an ordered list of track ids, returning its id,
    /// or `None` when the playlist id space is exhausted. Order is preserved;
    /// unknown and duplicate ids are dropped.
    pub fn save_queue_as_playlist(&mut self, name: String, queue: &[u64]) -> Option<u64> {
        let id = self.create_playlist(name)?;
        for &tid in queue {
            self.add_track_to_playlist(id, tid);
        }
        Some(id)
    }

    /// Resolve the tracks a [`PickerTarget`] contributes, in a stable order.
    ///
    /// - [`PickerTarget::Track`] → that one id (empty if unknown).
    /// - [`PickerTarget::Album`] → the album's tracks in album order.
    /// - [`PickerTarget::CurrentTrack`] → `current` if `Some` and known, else
    ///   empty; the library does not know what is playing.
    pub fn picker_track_ids(&self, target: PickerTarget, current: Option<u64>) -> Vec<u64> {
        match target {
            PickerTarget::Track(id) => {
                if self.tracks.contains_key(&id) {
                    vec![id]
                } else {
                    Vec::new()
                }
            }
            PickerTarget::Album(album_id) => self
                .albums
                .iter()
                .find(|a| a.id == album_id)
                .map(|a| a.track_ids.clone())
                .unwrap_or_default(),
            PickerTarget::CurrentTrack => match current {
                Some(id) if self.tracks.contains_key(&id) => vec![id],
                _ => Vec::new(),
            },
        }
    }

    /// Add every track a [`PickerTarget`] resolves to into an existing
    /// playlist, skipping duplicates and unknown ids.
    ///
    /// Returns the number of tracks the target resolved to, not the number
    /// newly added.
    pub fn add_target_to_playlist(
        &mut self,
        playlist_id: u64,
        target: PickerTarget,
        current: Option<u64>,
    ) -> usize {
        let ids = self.picker_track_ids(target, current);
        for &tid in &ids {
            self.add_track_to_playlist(playlist_id, tid);
        }
        ids.len()
    }

    /// Create a playlist named `name` and add a picker target's tracks to it.
    /// Returns the new playlist id, or `None` when the playlist id space is
    /// exhausted.
    pub fn create_playlist_with_target(
        &mut self,
        name: String,
        target: PickerTarget,
        current: Option<u64>,
    ) -> Option<u64> {
        let id = self.create_playlist(name)?;
        self.add_target_to_playlist(id, target, current);
        Some(id)
    }

    /// Match each query word against a track’s title, artist or album, ignoring case.
    ///
    /// Returns every match; display truncation happens only in
    /// [`track_list_visible`], which discloses the total.
    pub fn search(&self, query: &str) -> SearchResults {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return SearchResults::default();
        }
        let mut tracks: Vec<u64> = Vec::new();
        for &id in &self.track_order {
            let fallback;
            let keys = if let Some(keys) = self.sort_keys.get(&id) {
                keys
            } else if let Some(track) = self.tracks.get(&id) {
                fallback = library_a::TrackSortKeys::from_track(track);
                &fallback
            } else {
                continue;
            };
            if q.split_whitespace().all(|word| {
                keys.title.contains(word) || keys.artist.contains(word) || keys.album.contains(word)
            }) {
                tracks.push(id);
            }
        }
        let ascii_q = q.is_ascii();
        let q_bytes = q.as_bytes();
        let contains_folded = |haystack: &str| -> bool {
            if ascii_q && haystack.is_ascii() {
                contains_ascii_lowercase(haystack.as_bytes(), q_bytes)
            } else {
                haystack.to_lowercase().contains(&q)
            }
        };
        let albums: Vec<u64> = self
            .albums
            .iter()
            .filter(|a| contains_folded(&a.title) || contains_folded(&a.artist))
            .map(|a| a.id)
            .collect();
        let artists: Vec<u64> = self
            .artists
            .iter()
            .filter(|a| contains_folded(&a.name))
            .map(|a| a.id)
            .collect();
        SearchResults {
            tracks,
            albums,
            artists,
        }
    }
}

fn contains_ascii_lowercase(haystack: &[u8], needle_lower: &[u8]) -> bool {
    let Some((&first_lo, rest)) = needle_lower.split_first() else {
        return true;
    };
    if needle_lower.len() > haystack.len() {
        return false;
    }
    let first_hi = first_lo.to_ascii_uppercase();
    let last_start = haystack.len() - needle_lower.len();
    let mut i = 0;
    while i <= last_start {
        let b = haystack[i];
        if (b == first_lo || b == first_hi)
            && haystack[i + 1..i + needle_lower.len()].eq_ignore_ascii_case(rest)
        {
            return true;
        }
        i += 1;
    }
    false
}
