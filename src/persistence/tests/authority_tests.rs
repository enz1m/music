//! Authority and publication: rotation, substitution, races, retire,
//! and reacquisition.

use super::*;

// The nofollow bounded reader owns decoding; the retained `StateAuthority` owns publication.

fn doc_with_folder(folder: &str) -> PersistedState {
    PersistedState {
        version: FORMAT_VERSION,
        folders: vec![PathBuf::from(folder)],
        playlists: Vec::new(),
        subscriptions: Vec::new(),
        radio_favorites: Vec::new(),
        radio_favorites_uuids: Vec::new(),
        track_added_at: Vec::new(),
        episode_resume: Vec::new(),
        podcast_country: None,
        radio_custom_stations: Vec::new(),
        next_playlist_seq: 1,
        playback: PlaybackRec::default(),
        track_stats: Vec::new(),
    }
}

#[test]
fn the_authority_publishes_an_existing_file_and_rotates_across_repeated_saves() {
    let dir = TempDir::new("authority-existing");
    let path = dir.state_file();
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    seed_state(&path, serialized(&doc_with_folder("/seed")));

    let (doc, mut persist, origin) = open_at(&path);
    assert!(matches!(origin, Origin::Restored));
    assert!(
        persist.is_enabled() && doc.is_some(),
        "an owner-only existing file acquires an authority"
    );

    let queue = persistence::PersistenceQueue::default();
    for folder in ["/one", "/two"] {
        let pending = persist
            .prepare(doc_with_folder(folder), &queue)
            .expect("a differing document prepares a save");
        assert_eq!(
            pending.complete(&queue),
            persistence::PersistenceCompletion::Saved,
            "publication through the retained authority succeeds"
        );
        persist.acknowledge_saved(&pending);
    }
    assert_eq!(
        load_from(&path).expect("reload").folders,
        vec![PathBuf::from("/two")],
        "the latest publication is the durable one"
    );
}

#[test]
fn a_substituted_destination_refuses_publication_and_preserves_foreign_bytes() {
    let dir = TempDir::new("authority-substitution");
    let path = dir.state_file();
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    seed_state(&path, serialized(&doc_with_folder("/seed")));

    let (_doc, mut persist, _origin) = open_at(&path);
    let queue = persistence::PersistenceQueue::default();

    let foreign = path.with_file_name("foreign.json");
    seed_state(&foreign, serialized(&doc_with_folder("/foreign")));
    std::fs::rename(&foreign, &path).expect("substitute the destination inode");
    let foreign_bytes = std::fs::read(&path).expect("foreign bytes");

    let pending = persist
        .prepare(doc_with_folder("/mine"), &queue)
        .expect("a save prepares");
    assert!(
        matches!(
            pending.complete(&queue),
            persistence::PersistenceCompletion::Error(_)
        ),
        "a substituted destination refuses publication"
    );
    assert_eq!(
        std::fs::read(&path).expect("after"),
        foreign_bytes,
        "the foreign writer's bytes are left byte-identical"
    );
    assert!(
        !persist.authority_lost_custody(),
        "a substituted-destination refusal is a safe refusal, not lost custody"
    );

    // The authority never reopens over an inode it cannot prove.
    let again = persist
        .prepare(doc_with_folder("/mine-again"), &queue)
        .expect("a second save prepares");
    assert!(matches!(
        again.complete(&queue),
        persistence::PersistenceCompletion::Error(_)
    ));
    assert_eq!(
        std::fs::read(&path).expect("after second"),
        foreign_bytes,
        "the foreign bytes survive a repeated refused publication"
    );
}

#[test]
fn a_group_accessible_state_file_stays_read_only_with_no_authority() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new("authority-mode");
    let path = dir.state_file();
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    std::fs::write(&path, serialized(&doc_with_folder("/seed"))).expect("write");
    // Plain group-readable files are repaired to 0600; a setuid file is still refused.
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o4644)).expect("widen mode");
    assert_eq!(
        std::fs::metadata(&path).expect("stat").permissions().mode() & 0o7777,
        0o4644,
        "positive control: the fixture carries the special bit"
    );

    let (_doc, mut persist, origin) = open_at(&path);
    assert!(
        matches!(origin, Origin::RefusedReadOnly(_)),
        "a file the authority cannot retain refuses read-only"
    );
    assert!(
        !persist.is_enabled(),
        "a refused acquisition leaves the session read-only"
    );
    let queue = persistence::PersistenceQueue::default();
    assert!(
        persist.prepare(doc_with_folder("/x"), &queue).is_none(),
        "a read-only session prepares no write"
    );
}

#[test]
fn a_substitution_before_retire_is_refused_and_preserves_the_foreign_inode() {
    let dir = TempDir::new("retire-substitution");
    let path = dir.state_file();
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    seed_state(&path, serialized(&doc_with_folder("/read")));
    let expected = file_identity(&path);

    let foreign_bytes = serialized(&doc_with_folder("/foreign"));
    let foreign = path.with_file_name("foreign.json");
    seed_state(&foreign, &foreign_bytes);
    std::fs::rename(&foreign, &path).expect("substitute the destination inode");

    let outcome = persistence::retire_and_reacquire(&path, Some(expected));
    assert!(
        matches!(
            outcome,
            persistence::RetireOutcome::Refused(persistence::RetireRefusal::SourceMismatch)
        ),
        "a substituted inode is refused as a source mismatch"
    );
    assert_eq!(
        std::fs::read(&path).expect("after"),
        foreign_bytes,
        "the foreign inode is left byte-identical"
    );
}

#[test]
fn play_history_survives_an_empty_scan_and_returns_with_the_track() {
    let dir = TempDir::new("offline");
    let path = dir.state_file();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut doc = doc_with_folder("/music");
    doc.track_stats.push(TrackStatsRec {
        path: "/music/song.flac".into(),
        play_count: 7,
        last_played_unix: 81,
        rating: 4,
    });
    seed_state(&path, serialized(&doc));
    let mut app = app_at(&path);
    app.finalize_pending_track_stats();
    assert_eq!(*app.persisted_document().track_stats, doc.track_stats);
    let ids = app.absorb_scanned_tracks(vec![track("/music/song.flac", 0)]);
    let restored = &app.library.tracks[&ids[0]];
    assert_eq!((restored.play_count, restored.last_played_unix), (7, 81));
}
