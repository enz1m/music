//! Reducer controls for playlist import staleness and export custody, driven
//! through `MusicApp::update`.

use super::*;
use crate::playlist_io::{ParseReport, PlaylistFormat};
use crate::playlist_transfer::{ExportPublishError, ExportSettlement, ImportSettlement};

fn report(path: &str) -> ParseReport {
    ParseReport {
        format: PlaylistFormat::M3u8,
        paths: vec![std::path::PathBuf::from(path)],
        refused: 0,
        duplicate: 0,
    }
}

#[test]
fn stale_import_generation_creates_no_playlist() {
    let mut a = MusicApp::boot_with_demo().0;
    let playlists_before = a.library.playlists.len();

    a.import_job = Some(ImportJob {
        generation: 7,
        path: std::path::PathBuf::from("/music/new.m3u8"),
        state: JobState::InFlight,
    });

    let _ = a.update(Message::PlaylistImportSettled {
        generation: 6,
        settlement: ImportSettlement::Parsed(report("/music/a.mp3")),
    });

    assert_eq!(
        a.library.playlists.len(),
        playlists_before,
        "a stale import generation must create no playlist"
    );
    assert!(
        matches!(a.import_job.as_ref().map(|j| j.generation), Some(7)),
        "the current in-flight import must be left untouched by a stale settlement"
    );
}

fn export_job(name: &str) -> ExportJob {
    ExportJob {
        playlist_id: 0,
        display_name: name.to_string(),
        paths: vec![std::path::PathBuf::from("/music/a.mp3")],
        grant: None,
        state: JobState::InFlight,
    }
}
