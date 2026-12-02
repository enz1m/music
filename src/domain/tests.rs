use super::*;

fn t(path: &str, title: &str, artist: &str, album: &str, added: u64) -> Track {
    Track {
        id: 0,
        path: PathBuf::from(path),
        title: title.into(),
        artist: artist.into(),
        album: album.into(),
        album_artist: artist.into(),
        track_no: 1,
        disc_no: 1,
        year: 2024,
        genre: "Pop".into(),
        format: "MP3".into(),
        duration_secs: 200.0,
        bitrate_kbps: 320,
        sample_rate: 44100,
        channels: 2,
        bit_depth: 16,
        cover_path: None,
        cover: None,
        added_at: added,
        play_count: 0,
        last_played_seq: 0,
        last_played_unix: 0,
        host_path: None,
        replay_gain: ReplayGain::default(),
    }
}

include!("playback_queue_tests.rs");

#[test]
fn one_host_file_reached_through_two_portal_grants_is_one_row() {
    let opened_path = "/run/user/1000/doc/AAAA/01 QA Track 1.mp3";
    let folder = PathBuf::from("/run/user/1000/doc/BBBB/qa");
    let scanned_path = "/run/user/1000/doc/BBBB/qa/01 QA Track 1.mp3";
    let host = PathBuf::from("/home/qa/qa/01 QA Track 1.mp3");
    let portal = |path: &str| Track {
        host_path: Some(host.clone()),
        ..t(path, "QA Track 1", "QA", "QA", 1)
    };

    let mut opened_first = Library::new();
    let opened = opened_first.merge_scanned_track(portal(opened_path));
    opened_first.tracks.get_mut(&opened).unwrap().play_count = 2;
    opened_first.add_folder(folder.clone());
    let scanned = opened_first.merge_scanned_track(portal(scanned_path));
    opened_first.reindex();
    assert_eq!(scanned, opened);
    assert_eq!(opened_first.tracks.len(), 1);
    assert_eq!(
        opened_first.tracks[&opened].path,
        PathBuf::from(scanned_path)
    );
    assert_eq!(opened_first.tracks[&opened].play_count, 2);
    assert_eq!(
        opened_first.track_id_for_path(std::path::Path::new(scanned_path)),
        Some(opened)
    );
    assert_eq!(
        opened_first.track_id_for_path(std::path::Path::new(opened_path)),
        None
    );

    let mut scanned_first = Library::new();
    scanned_first.add_folder(folder);
    let scanned = scanned_first.merge_scanned_track(portal(scanned_path));
    scanned_first.reindex();
    let opened = scanned_first.merge_scanned_track(portal(opened_path));
    assert_eq!(opened, scanned);
    assert_eq!(scanned_first.tracks.len(), 1);
    assert_eq!(
        scanned_first.tracks[&scanned].path,
        PathBuf::from(scanned_path)
    );

    let mut plain = Library::new();
    let direct = plain.merge_scanned_track(t("/home/qa/qa/01 QA Track 1.mp3", "A", "B", "C", 1));
    assert_eq!(plain.merge_scanned_track(portal(opened_path)), direct);
    assert_eq!(plain.tracks.len(), 1);
}

#[test]
fn partial_most_played_selection_matches_sorted_filter_order() {
    let mut library = Library::new();
    for (i, title) in ["a", "A", "A", "Z", "é", "É", "É", "z"]
        .into_iter()
        .enumerate()
    {
        let path = format!("/music/{}.wav", 7 - i);
        let mut track = t(&path, title, "Artist", "Album", i as u64);
        track.play_count = (i % 3 != 0) as u32;
        library.add_track(track);
        if i % 2 == 0 {
            library.set_rating(path.into(), 5);
        }
    }
    library.reindex();
    for filter in [
        LibraryFilter::None,
        LibraryFilter::Rated,
        LibraryFilter::Album(library.albums[0].id),
    ] {
        for limit in 0..=library.track_count() + 1 {
            let expected: Vec<_> = library
                .ordered_tracks(SortMode::MostPlayed, filter)
                .into_iter()
                .filter(|id| library.tracks[id].play_count > 0)
                .take(limit)
                .collect();
            assert_eq!(
                library.most_played_ids(filter, limit),
                expected,
                "{filter:?}, {limit}"
            );
        }
    }
}
