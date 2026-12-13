//! Automatic library watching and reconciliation over a real watch service with an
//! in-memory backend, a real scan owner, and the real reducer. Deadlines are explicit
//! `Instant`s, so debounce assertions do not sleep.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use enzui_core::blocking_task::BlockingTaskOwner;
use enzui_core::file_tree_watch::{
    DirectoryChange, InMemoryDirectoryBackend, RawEventKind, WatchOutcome, WatchRefusal,
};

use crate::domain::Track;
use crate::library_watch::{
    DEBOUNCE, LibraryWatcher, RefusalReason, RootScan, RootScanProvider, ScanCompletion,
    ScanLimits, ScanRequest, scan_root_bounded,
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

fn owner() -> BlockingTaskOwner {
    BlockingTaskOwner::new(
        "test-scan",
        std::num::NonZeroUsize::new(1).unwrap(),
        std::num::NonZeroUsize::new(1).unwrap(),
    )
    .expect("spawn scan owner")
}

type StagedScan = (Vec<Track>, Vec<PathBuf>, ScanCompletion);

#[derive(Default)]
struct StagedScanProvider {
    staged: Mutex<VecDeque<StagedScan>>,
    calls: Mutex<Vec<(PathBuf, u64)>>,
}

impl StagedScanProvider {}

impl RootScanProvider for StagedScanProvider {
    fn scan(&self, request: &ScanRequest, _cancelled: &dyn Fn() -> bool) -> RootScan {
        let (root, generation) = (request.root.as_path(), request.generation);
        self.calls
            .lock()
            .unwrap()
            .push((root.to_path_buf(), generation));
        let (tracks, directories, completion) =
            self.staged.lock().unwrap().pop_front().unwrap_or_else(|| {
                (
                    Vec::new(),
                    vec![root.to_path_buf()],
                    ScanCompletion::Complete,
                )
            });
        RootScan {
            root: root.to_path_buf(),
            generation,
            tracks,
            undecodable: Vec::new(),
            directories,
            completion,
            scope: request.scope.clone(),
            probed: 0,
            prepared: None,
            poll_only: false,
        }
    }
}

// Leaves a live sink for the backend to emit against.
fn install_root_watch(watcher: &mut LibraryWatcher, root: &Path, now: Instant) {
    watcher.register_root(root.to_path_buf(), now);
    let dispatch = watcher.dispatch_due(now);
    assert_eq!(
        dispatch.len(),
        1,
        "the registered root arms one initial scan"
    );
    let generation = dispatch[0].generation;
    let complete = RootScan {
        root: root.to_path_buf(),
        generation,
        tracks: Vec::new(),
        undecodable: Vec::new(),
        directories: vec![root.to_path_buf()],
        completion: ScanCompletion::Complete,
        scope: None,
        probed: 0,
        prepared: None,
        poll_only: false,
    };
    assert!(watcher.accept_completion(&complete, now));
    watcher.reconcile_watches(root, &complete.directories);
    assert!(
        watcher.watch_count(root) >= 1,
        "the root directory is watched"
    );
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
fn a_refused_scan_merges_discoveries_but_never_removes() {
    let root = PathBuf::from("/music/partial");
    let (mut app, generation) = app_with_root(&root);
    let id_a = app.library.add_track(track("/music/partial/a.mp3", "A", 1));
    app.library.add_track(track("/music/partial/b.mp3", "B", 1));
    app.library.reindex();

    let scan = RootScan {
        root: root.clone(),
        generation,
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
fn bounded_scan_charges_path_bytes_for_nonaudio_entries() {
    let base = std::env::temp_dir().join(format!("music-watch-bytes-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    std::fs::write(base.join("a-long-readme-name.txt"), b"x").unwrap();
    // The budget fits the root directory path exactly, so only a charged
    // non-audio entry can push it over — a scan that charged only admitted
    // tracks would report Complete here.
    let limits = ScanLimits {
        max_path_bytes: base.as_os_str().len(),
        ..ScanLimits::default()
    };
    let scan = scan_root_bounded(&base, 1, &limits, &|| false);
    assert_eq!(
        scan.completion,
        ScanCompletion::Refused(RefusalReason::PathBytes),
        "a non-audio entry must be charged against the path-byte cap"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn a_failed_watch_install_retains_the_exact_prior_safe_set() {
    let root = PathBuf::from("/music/rollback");
    let backend = Arc::new(InMemoryDirectoryBackend::new());
    let mut watcher = LibraryWatcher::with_parts(
        backend.clone(),
        Arc::new(StagedScanProvider::default()),
        owner(),
    );
    let now = Instant::now();
    install_root_watch(&mut watcher, &root, now);
    let safe = watcher.watch_count(&root);
    assert_eq!(safe, 1, "the root is the prior safe set");

    backend.force_next_refusal(WatchRefusal::BackendError("boom".into()));
    watcher.reconcile_watches(&root, &[root.clone(), root.join("child")]);

    assert_eq!(
        watcher.watch_count(&root),
        safe,
        "a failed install rolls back and leaves the exact prior safe set"
    );
    assert!(
        matches!(
            watcher.availability(&root),
            Some(crate::library_watch::RootAvailability::Partial(_))
        ),
        "a failed install degrades visibly to Partial"
    );
    let deadline = watcher.periodic_deadline().unwrap();
    assert!(watcher.dispatch_due(now).is_empty());
    let retry = watcher.dispatch_due(deadline);
    assert!(retry[0].scope.is_none());
    assert!(retry[0].periodic);
}

fn write_wav(path: &Path, samples: u32) {
    let data_len = samples * 2;
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&8_000u32.to_le_bytes());
    bytes.extend_from_slice(&16_000u32.to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    bytes.resize(bytes.len() + data_len as usize, 0);
    std::fs::write(path, bytes).unwrap();
}

#[test]
fn corrupt_candidates_do_not_consume_the_track_budget() {
    let dir = tempfile::tempdir().unwrap();
    let limits = ScanLimits {
        max_tracks: 1,
        ..ScanLimits::default()
    };
    write_wav(&dir.path().join("song.wav"), 800);
    std::fs::write(dir.path().join("broken.mp3"), b"bad").unwrap();
    let scan = scan_root_bounded(dir.path(), 1, &limits, &|| false);
    assert_eq!(scan.completion, ScanCompletion::Complete);
    assert_eq!((scan.tracks.len(), scan.undecodable.len()), (1, 1));
    write_wav(&dir.path().join("next.wav"), 800);
    let scan = scan_root_bounded(dir.path(), 2, &limits, &|| false);
    assert_eq!(
        scan.completion,
        ScanCompletion::Refused(RefusalReason::Tracks)
    );
    assert_eq!(scan.tracks.len(), 1);
}
