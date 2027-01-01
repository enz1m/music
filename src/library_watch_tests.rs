//! Automatic library watching and reconciliation over a real watch service with an
//! in-memory backend, a real scan owner, and the real reducer. Deadlines are explicit
//! `Instant`s, so debounce assertions do not sleep.

use std::path::{Path, PathBuf};

use crate::domain::Track;
use crate::library_watch::{
    RefusalReason, RootScan, ScanCompletion, ScanLimits, scan_root_bounded,
};
use crate::{Message, MusicApp};

pub(crate) fn track(path: &str, title: &str, play_count: u32) -> Track {
    Track {
        id: 0,
        path: PathBuf::from(path),
        title: title.to_string(),
        artist: "Artist".into(),
        album: "Album".into(),
        album_artist: "Artist".into(),
        track_no: 1,
        disc_no: 1,
        year: 2024,
        genre: "Rock".into(),
        format: "MP3".into(),
        duration_secs: 180.0,
        bitrate_kbps: 320,
        sample_rate: 44_100,
        channels: 2,
        bit_depth: 16,
        cover_path: None,
        cover: None,
        added_at: 1_700_000_000,
        play_count,
        last_played_seq: 0,
        last_played_unix: 0,
        host_path: None,
        replay_gain: crate::domain::ReplayGain::default(),
    }
}

#[test]
fn bounded_scan_reports_vanished_missing_complete_empty_and_depth_refusal() {
    let base = std::env::temp_dir().join(format!("music-watch-scan-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);

    let missing = base.join("does-not-exist");
    let vanished = scan_root_bounded(&missing, 1, &ScanLimits::default(), &|| false);
    assert_eq!(
        vanished.completion,
        ScanCompletion::Vanished,
        "a missing root is Vanished, not an empty Complete"
    );

    let empty = base.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    let ok = scan_root_bounded(&empty, 2, &ScanLimits::default(), &|| false);
    assert_eq!(
        ok.completion,
        ScanCompletion::Complete,
        "an empty readable folder is a successful Complete"
    );
    assert!(ok.tracks.is_empty(), "an empty folder admits no tracks");
    assert_eq!(ok.directories, vec![empty.clone()], "the root is traversed");

    let deep = base.join("deep");
    std::fs::create_dir_all(deep.join("a").join("b").join("c")).unwrap();
    let limits = ScanLimits {
        max_depth: 1,
        ..ScanLimits::default()
    };
    let refused = scan_root_bounded(&deep, 3, &limits, &|| false);
    assert_eq!(
        refused.completion,
        ScanCompletion::Refused(RefusalReason::Depth),
        "traversal beyond the depth cap is Refused, not Complete"
    );

    let _ = std::fs::remove_dir_all(&base);
}

fn app_with_root(root: &Path) -> (MusicApp, u64) {
    let (app, _task) = MusicApp::boot_with(false, false, vec![root.to_path_buf()]);
    // Boot already has the root in flight; a second scan would never be accepted.
    let generation = app
        .library_watch
        .in_flight_generation(root)
        .expect("boot dispatches the configured root's initial scan");
    (app, generation)
}

#[test]
fn hidden_files_and_folders_are_not_scanned() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join(".unfinished")).unwrap();
    std::fs::write(root.path().join(".unfinished/audio.wav"), "x").unwrap();
    std::fs::write(root.path().join(".audio.wav"), "x").unwrap();
    let scan = scan_root_bounded(root.path(), 1, &ScanLimits::default(), &|| false);
    assert_eq!(scan.completion, ScanCompletion::Complete);
    assert_eq!(scan.directories, [root.path()]);
    assert!(scan.tracks.is_empty() && scan.undecodable.is_empty());
}

#[test]
fn a_refused_scan_merges_discoveries_but_never_removes() {
    let root = PathBuf::from("/music/partial");
    let (mut app, generation) = app_with_root(&root);
    let id_a = app.library.add_track(track("/music/partial/a.mp3", "A", 1));
    app.library.add_track(track("/music/partial/b.mp3", "B", 1));
    app.library.reindex();

    let scan = RootScan {
        root: root.clone(),
        generation,
        moved: Default::default(),
        tracks: vec![track("/music/partial/c.mp3", "C", 0)],
        undecodable: Vec::new(),
        directories: vec![root.clone()],
        completion: ScanCompletion::Refused(RefusalReason::Directories),
        scope: None,
        probed: 0,
        prepared: None,
        poll_only: false,
    };
    let _ = app.update(Message::RootScanComplete(Box::new(scan)));

    assert!(
        app.library.tracks.contains_key(&id_a),
        "a refused/partial scan does not delete an absent-from-partial path"
    );
    assert!(
        app.library.tracks.values().any(|t| t.title == "C"),
        "a refused scan still merges the files it did admit"
    );
    assert!(
        matches!(
            app.library_watch.availability(&root),
            Some(crate::library_watch::RootAvailability::Partial(_))
        ),
        "a refused root is marked partial"
    );
}

#[test]
fn a_renamed_album_keeps_playlist_and_queue_paths() {
    let dir = tempfile::tempdir().expect("library");
    let root = dir.path();
    let old = root.join("old/song.mp3");
    let new = root.join("new/song.mp3");
    std::fs::create_dir(root.join("old")).expect("album");
    std::fs::copy("tests/fixtures/covered/01 - alpha.mp3", &old).expect("song");
    let cache = root.join("index");
    let scan = || {
        let mut index = crate::scan_index::ScanIndex::load(cache.clone());
        let result = crate::library_watch::scan_root_indexed(
            root,
            1,
            None,
            &ScanLimits::default(),
            &mut index,
            &|| false,
            &|_| {},
        );
        index.save_if_dirty();
        result
    };
    let (mut app, _) = app_with_root(root);
    app.reconcile_root_scan(scan());
    let mut legacy: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&cache).expect("index")).expect("json");
    legacy["entries"][0]["stamp"]
        .as_object_mut()
        .expect("stamp")
        .remove("filesystem_identity");
    std::fs::write(&cache, legacy.to_string()).expect("released index");
    assert_eq!(scan().probed, 0);
    let id = app.library.track_id_for_path(&old).expect("indexed song");
    let list = app
        .library
        .create_playlist("List".into())
        .expect("playlist");
    app.library.add_track_to_playlist(list, id);
    app.pending_playback_session = Some(crate::persistence::PlaybackRec {
        queue_paths: vec![old.clone(), old.clone()],
        current_track_path: Some(old),
        ..Default::default()
    });
    std::fs::rename(root.join("old"), root.join("new")).expect("rename");
    std::fs::create_dir(root.join("old")).expect("reused album");
    std::fs::copy(&new, root.join("old/song.mp3")).expect("replacement");
    app.reconcile_root_scan(scan());
    assert_eq!(app.library.track_id_for_path(&new), Some(id));
    assert_eq!(
        app.library.playlist_export_paths(list),
        Some(vec![new.clone()])
    );
    assert_eq!(
        app.pending_playback_session.expect("session").queue_paths,
        [new.clone(), new]
    );
}

#[test]
fn failed_tracks_advance_once_without_wrapping_or_skipping_on_seek_errors() {
    use enzui_services::media::{MediaError, MediaErrorKind};
    let (mut app, _) = app_with_root(Path::new("/music"));
    let ids = ["one", "two", "three"].map(|name| {
        let song = track(&format!("/music/{name}.mp3"), name, 0);
        app.library.decide_availability(
            song.path.clone(),
            crate::domain::TrackAvailability::Present,
            1,
        );
        app.library.add_track(song)
    });
    app.playback.seed_queue_at(&ids, ids[1], &app.library);
    app.playback.repeat = crate::domain::RepeatMode::All;
    let mut error = MediaError {
        kind: MediaErrorKind::SeekFailed,
        message: String::new(),
    };
    for id in &ids[1..] {
        let generation = app.playback.completion_generation;
        app.pending_source_open = Some(crate::PendingSourceOpen {
            autoplay: true,
            media_generation: generation,
            track_id: *id,
            path: app.library.tracks[id].path.clone(),
            admission_generation: 1,
            confirmed: true,
        });
        error.kind = MediaErrorKind::SeekFailed;
        assert!(!app.skip_failed_track(generation, &error));
        error.kind = MediaErrorKind::Backend;
        error.message = "the audio pipeline refused the rate change".into();
        assert!(!app.skip_failed_track(generation, &error));
        error.message.clear();
        assert!(app.skip_failed_track(generation, &error));
        assert!(!app.skip_failed_track(generation, &error));
        assert_eq!(app.playback.current_track_id, Some(ids[2]));
    }
    assert!(!app.playback.playing);
}
