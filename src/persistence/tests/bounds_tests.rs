//! Bounds: cardinality, retention, ceilings, and refusal symmetry.

use super::*;

#[test]
fn an_oversize_state_file_is_refused_before_allocation_and_the_boundary_is_exact() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new("oversize");
    let path = dir.state_file();
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");

    // Owner-only mode isolates the size gate from the permission gate.
    let f = std::fs::File::create(&path).expect("create");
    f.set_len(MAX_STATE_FILE_BYTES + 1).expect("grow sparse");
    drop(f);
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).expect("chmod 0600");
    assert!(
        matches!(load_from(&path), Err(LoadError::TooLarge(_))),
        "one byte over the ceiling is refused before allocation"
    );
    let (_loaded, persist, origin) = open_at(&path);
    assert!(!persist.is_enabled(), "an oversize file disables saving");
    assert!(matches!(
        origin,
        Origin::RefusedReadOnly(RefusalKind::TooLarge)
    ));

    // Exactly at the ceiling reaches the reader and fails as JSON, so the boundary
    // is not off by one.
    let f = std::fs::File::create(&path).expect("recreate");
    f.set_len(MAX_STATE_FILE_BYTES)
        .expect("size to the ceiling");
    drop(f);
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).expect("chmod 0600");
    assert!(
        matches!(load_from(&path), Err(LoadError::Corrupt(_))),
        "exactly the ceiling is read, then refused as non-JSON, not as TooLarge"
    );
}

#[test]
fn a_replaced_or_vanished_state_path_is_refused_after_the_read() {
    let dir = TempDir::new("reverify");
    let path = dir.state_file();
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    std::fs::write(&path, b"{\"version\":1}").expect("seed");
    let admitted = std::fs::symlink_metadata(&path).expect("stat admitted");

    reverify_pathname(&path, &admitted).expect("an unchanged path re-verifies");

    // Created while the original exists, so the replacement has a distinct inode.
    let replacement = path.with_file_name("replacement.json");
    std::fs::write(&replacement, b"{\"version\":1}").expect("replacement file");
    std::fs::rename(&replacement, &path).expect("swap in replacement");
    assert!(
        matches!(
            reverify_pathname(&path, &admitted),
            Err(LoadError::Unreadable(_))
        ),
        "a replacement inode at the path is refused read-only"
    );

    std::fs::remove_file(&path).expect("unlink");
    assert!(
        matches!(
            reverify_pathname(&path, &admitted),
            Err(LoadError::Unreadable(_))
        ),
        "a disappeared path is refused read-only"
    );
}

#[test]
fn the_save_side_refuses_exactly_what_the_loader_refuses() {
    use crate::domain::MAX_PERSISTED_PATH_BYTES;
    let dir = TempDir::new("save-agreement");
    let path = dir.state_file();
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");

    let doc = |folder_len: usize| PersistedState {
        version: 1,
        folders: vec![PathBuf::from(format!("/{}", "a".repeat(folder_len - 1)))],
        playlists: Vec::new(),
        subscriptions: Vec::new(),
        radio_favorites: Vec::new(),
        radio_favorites_uuids: Vec::new(),
        track_added_at: Vec::new(),
        episode_resume: Vec::new(),
        podcast_country: None,
        radio_custom_stations: Vec::new(),
        next_playlist_seq: 1,
        track_stats: Vec::new(),
        playback: PlaybackRec::default(),
    };

    let at_cap = doc(MAX_PERSISTED_PATH_BYTES);
    save_to(&path, &at_cap).expect("a path at the authority publishes");
    assert_eq!(
        load_from(&path).expect("and reloads").folders[0]
            .as_os_str()
            .len(),
        MAX_PERSISTED_PATH_BYTES
    );

    let before = file_snapshot(&path);
    let over = doc(MAX_PERSISTED_PATH_BYTES + 1);
    assert!(
        serialize_pretty(&over).is_err(),
        "an over-length path is refused by the serialiser"
    );
    assert!(
        save_to(&path, &over).is_err(),
        "and the save refuses it rather than writing an unreloadable file"
    );
    assert_eq!(
        file_snapshot(&path),
        before,
        "the last-good bytes are preserved on a refused save"
    );
}
