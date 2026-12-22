//! Model-level controls for importing a settled parser report through
//! [`crate::domain::Library::import_paths_as_playlist`], without a portal or worker.

use std::path::PathBuf;

use crate::domain::{Library, ReplayGain, Track};
use crate::playlist_io::{ParseReport, PlaylistFormat};

fn track(path: &str) -> Track {
    Track {
        id: 0,
        path: PathBuf::from(path),
        title: "T".into(),
        artist: "A".into(),
        album: "AL".into(),
        album_artist: "A".into(),
        track_no: 1,
        disc_no: 1,
        year: 2024,
        genre: "Pop".into(),
        format: "MP3".into(),
        duration_secs: 100.0,
        bitrate_kbps: 320,
        sample_rate: 44_100,
        channels: 2,
        bit_depth: 16,
        cover_path: None,
        cover: None,
        added_at: 1,
        play_count: 0,
        last_played_seq: 0,
        last_played_unix: 0,
        host_path: None,
        replay_gain: ReplayGain::default(),
    }
}

fn report(paths: &[&str], duplicate: usize, refused: usize) -> ParseReport {
    ParseReport {
        format: PlaylistFormat::M3u8,
        paths: paths.iter().map(PathBuf::from).collect(),
        refused,
        duplicate,
    }
}

#[test]
fn import_retains_missing_for_later_reconciliation() {
    let mut lib = Library::new();
    let (id, counts) = lib
        .import_paths_as_playlist("Later".into(), &report(&["/music/later.mp3"], 0, 0))
        .expect("id space is not exhausted");
    assert_eq!(counts.missing, 1);
    assert_eq!(counts.imported, 0);

    let new_id = lib.add_track(track("/music/later.mp3"));

    let ids: Vec<u64> = lib
        .playlists
        .iter()
        .find(|p| p.id == id)
        .map(|p| p.track_ids.clone())
        .unwrap_or_default();
    assert_eq!(
        ids,
        vec![new_id],
        "the retained path reconciles into the playlist on the later add"
    );
}

#[test]
fn tracks_from_a_portal_folder_import_and_export_by_host_path() {
    let mut lib = Library::new();
    let track = Track {
        host_path: Some("/home/me/Songs/a.mp3".into()),
        ..track("/run/flatpak/doc/1a2b/Songs/a.mp3")
    };
    lib.add_track(track);

    let (id, counts) = lib
        .import_paths_as_playlist("Mix".into(), &report(&["/home/me/Songs/a.mp3"], 0, 0))
        .expect("id space is not exhausted");

    assert_eq!((counts.imported, counts.missing), (1, 0));
    assert_eq!(
        lib.playlist_export_paths(id),
        Some(vec![PathBuf::from("/home/me/Songs/a.mp3")])
    );
}

#[test]
fn a_removed_track_comes_back_in_its_place() {
    let mut lib = Library::new();
    let paths = [
        "/music/c.mp3",
        "/music/gone.mp3",
        "/music/b.mp3",
        "/music/a.mp3",
    ];
    let (id, _) = lib
        .import_paths_as_playlist("Mix".into(), &report(&paths, 0, 0))
        .expect("id space is not exhausted");
    let [a, b, c] = ["a", "b", "c"].map(|n| lib.add_track(track(&format!("/music/{n}.mp3"))));
    lib.reindex();
    assert_eq!(
        lib.playlists[0].track_ids,
        [c, b, a],
        "the playlist's order"
    );

    let removed = lib.remove_track_from_playlist(id, b);
    assert_eq!(lib.playlists[0].track_ids, [c, a]);
    assert_eq!(
        lib.playlist_export_paths(id).expect("playlist"),
        ["/music/c.mp3", "/music/gone.mp3", "/music/a.mp3"].map(PathBuf::from)
    );

    lib.restore_to_playlist(id, removed);
    assert_eq!(lib.playlists[0].track_ids, [c, b, a]);
    assert_eq!(
        lib.playlist_export_paths(id).expect("playlist"),
        paths.map(PathBuf::from)
    );
}
