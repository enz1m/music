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
