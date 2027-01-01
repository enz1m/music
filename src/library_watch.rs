//! Automatic library reconciliation: watch configured folders and route
//! filesystem changes through one bounded, generation-checked rescan path.
//!
//! Three collaborators, one owner:
//!
//! * a [`DirectoryWatchService`] over an injected backend — `inotify` on a
//!   normal Linux runtime, an in-memory backend in controls and unsupported
//!   builds;
//! * a [`RootScanProvider`] that performs one bounded recursive scan of a
//!   configured root and reports a typed [`ScanCompletion`];
//! * a [`BlockingTaskOwner`] the scan runs on, so a directory walk never
//!   occupies the UI executor.
//!
//! The watcher coalesces every delivery burst per configured root into one
//! debounce deadline and one pending rescan intent, keeps at most one scan per
//! root in flight, arms exactly one follow-up for changes seen during a scan,
//! and rejects stale or removed-root completions by monotonic generation.
//! Only a fully successful ([`ScanCompletion::Complete`]) scan is authoritative
//! for removals; a vanished, refused, or partial scan never interprets absence
//! as deletion.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use enzui_core::blocking_task::{BlockingTask, BlockingTaskOwner};
use enzui_core::file_tree_watch::{
    DirectoryChange, DirectoryWatchBackend, DirectoryWatchService, WatchDelivery, WatchId,
    WatchOutcome,
};
use iced::Subscription;

use crate::art::CoverCache;
use crate::domain::Track;
use crate::scan_index::{Cached, FileStamp, ScanIndex};
use crate::scanner;

/// Debounce window applied to a delivery burst before a rescan is dispatched.
pub const DEBOUNCE: Duration = Duration::from_millis(400);

/// Cadence of the coordinator's own wake while a debounce or retry is pending.
pub const TICK: Duration = Duration::from_millis(200);

/// Retry backoff after a scan submission is refused for a full worker queue.
pub const BUSY_RETRY: Duration = Duration::from_millis(300);

/// Total directory-watch cap this service declares across every configured
/// root. Periodic scans cover roots that cannot be watched in full.
pub const MAX_WATCHES: usize = 16_384;
pub const PERIODIC_RESCAN: Duration = Duration::from_secs(30);

/// Bounds one recursive scan of a configured root.
#[derive(Clone, Copy, Debug)]
pub struct ScanLimits {
    /// Maximum directories traversed.
    pub max_directories: usize,
    /// Maximum aggregate bytes of every visited path.
    pub max_path_bytes: usize,
    /// Maximum non-directory entries inspected.
    pub max_files_visited: usize,
    /// Maximum tracks admitted.
    pub max_tracks: usize,
    /// Maximum aggregate bytes of admitted track metadata strings.
    pub max_metadata_bytes: usize,
    /// Maximum traversal depth below the root.
    pub max_depth: usize,
    /// Wall-clock budget for the whole scan.
    pub max_duration: Duration,
}

impl ScanLimits {
    /// Bounds for a user-requested rescan, which has no wall-clock budget so a
    /// large library is indexed completely.
    #[must_use]
    pub fn manual() -> Self {
        Self {
            max_directories: 65_536,
            max_path_bytes: 64 << 20,
            max_files_visited: 1_000_000,
            max_tracks: 400_000,
            max_metadata_bytes: 256 << 20,
            max_depth: 32,
            max_duration: Duration::MAX,
        }
    }
}

impl Default for ScanLimits {
    fn default() -> Self {
        Self {
            max_directories: 16_384,
            max_path_bytes: 16 << 20,
            max_files_visited: 100_000,
            max_tracks: 50_000,
            max_metadata_bytes: 8 << 20,
            max_depth: 32,
            max_duration: Duration::from_secs(30),
        }
    }
}

/// Why a bounded scan stopped short of an authoritative traversal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefusalReason {
    /// The directory cap was reached.
    Directories,
    /// The aggregate path-byte cap was reached.
    PathBytes,
    /// The files-visited cap was reached.
    FilesVisited,
    /// The admitted-tracks cap was reached.
    Tracks,
    /// The metadata-byte cap was reached.
    MetadataBytes,
    /// The traversal-depth cap was reached.
    Depth,
    /// The wall-clock budget was exhausted.
    Duration,
    /// Cooperative cancellation was requested.
    Cancelled,
    /// A directory below the root could not be read.
    Unreadable,
}

/// Typed outcome of a bounded scan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScanCompletion {
    /// The whole tree was traversed. Authoritative for removals; an empty
    /// successful folder is distinct from every other arm here.
    Complete,
    /// The root itself is gone or is no longer a directory (deleted mount).
    Vanished,
    /// A bound stopped the traversal, or a subdirectory was unreadable. Never
    /// authoritative for removals.
    Refused(RefusalReason),
}

/// One bounded scan of a configured root.
#[derive(Clone, Debug)]
pub struct RootScan {
    /// The configured root this scan owns.
    pub root: PathBuf,
    /// Monotonic generation stamped at dispatch.
    pub generation: u64,
    /// Tracks admitted within the caps.
    pub tracks: Vec<Track>,
    pub moved: HashMap<PathBuf, PathBuf>,
    /// Admitted audio candidates whose metadata or decode probe failed.
    ///
    /// Each is classified [`crate::domain::TrackAvailability::Undecodable`]
    /// per file, so a Complete scan can still classify absent siblings as
    /// `Missing`.
    pub undecodable: Vec<PathBuf>,
    /// Every directory traversed, root first, needed for recursive watch
    /// coverage.
    pub directories: Vec<PathBuf>,
    /// The typed completion.
    pub completion: ScanCompletion,
    /// The subtrees traversed, or `None` for the whole root. A complete scan
    /// is authoritative for removals only inside them.
    pub scope: Option<Vec<PathBuf>>,
    /// Files whose tags were read in this scan rather than reused unchanged.
    pub probed: usize,
    pub poll_only: bool,
    /// An initial scan can carry its tracks already grouped. Only a still
    /// empty destination may adopt the worker's ids.
    pub prepared: Option<Box<crate::domain::Library>>,
}

impl RootScan {
    pub fn prepare_initial(&mut self) {
        if !self.is_complete()
            || self.scope.is_some()
            || self.tracks.iter().any(|t| t.host_path.is_some())
        {
            return;
        }
        let mut library = crate::domain::Library::new();
        for track in self.tracks.drain(..) {
            library.add_track(track);
        }
        library.rebuild_groups();
        self.tracks = Vec::new();
        self.prepared = Some(Box::new(library));
    }

    pub fn unpack(&mut self) {
        if let Some(mut library) = self.prepared.take() {
            self.tracks = library
                .track_order
                .into_iter()
                .filter_map(|id| library.tracks.remove(&id))
                .collect();
        }
    }

    /// Whether this scan is authoritative for removals.
    #[must_use]
    pub fn is_complete(&self) -> bool {
        self.completion == ScanCompletion::Complete
    }

    /// Whether `path` lies inside the traversed subtrees.
    #[must_use]
    pub fn covers(&self, path: &Path) -> bool {
        self.scope
            .as_ref()
            .is_none_or(|dirs| dirs.iter().any(|dir| path.starts_with(dir)))
    }
}

/// One scan the coordinator asks a provider to run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScanRequest {
    /// The configured root.
    pub root: PathBuf,
    /// The generation to stamp.
    pub generation: u64,
    /// Changed subtrees to rescan, or `None` for the whole root.
    pub scope: Option<Vec<PathBuf>>,
    /// A user-requested rescan, bounded by [`ScanLimits::manual`].
    pub manual: bool,
    /// Full-root fallback when native watch coverage is incomplete.
    pub periodic: bool,
}

fn metadata_bytes(track: &Track) -> usize {
    track.title.len()
        + track.artist.len()
        + track.album.len()
        + track.album_artist.len()
        + track.genre.len()
        + track.format.len()
        + track.path.as_os_str().len()
}

/// Perform one bounded recursive scan of `root`.
///
/// Traversal is iterative and does not follow directory symlinks (which could
/// escape the root or loop indefinitely); a file symlink is admitted only when
/// its canonical target stays under the canonical root. A completely
/// successful traversal returns [`ScanCompletion::Complete`] even when it found
/// no audio; a missing root returns [`ScanCompletion::Vanished`]; any bound or
/// an unreadable subdirectory returns [`ScanCompletion::Refused`].
pub fn scan_root_bounded(
    root: &Path,
    generation: u64,
    limits: &ScanLimits,
    is_cancelled: &dyn Fn() -> bool,
) -> RootScan {
    scan_root_indexed(
        root,
        generation,
        None,
        limits,
        &mut ScanIndex::ephemeral(),
        is_cancelled,
        &|_| {},
    )
}

// Keep siblings on one decoder to reuse embedded art and directory listings.
// Only the coordinator admits results, in walk order, under the scan limits.
type ProbeJob = (PathBuf, mpsc::Sender<Option<Track>>);
struct ProbePool {
    senders: Vec<mpsc::Sender<ProbeJob>>,
    workers: Vec<std::thread::JoinHandle<()>>,
    fallback: CoverCache,
}

impl ProbePool {
    fn new() -> Self {
        let mut pool = Self {
            senders: Vec::new(),
            workers: Vec::new(),
            fallback: CoverCache::new(),
        };
        for _ in 0..3 {
            let (tx, rx) = mpsc::channel::<ProbeJob>();
            let Ok(worker) = std::thread::Builder::new()
                .name("music-probe".into())
                .spawn(move || {
                    let mut covers = CoverCache::new();
                    for (path, reply) in rx {
                        let result = scanner::scan_track_with_covers(&path, None, &mut covers).ok();
                        if reply.send(result).is_err() {
                            break;
                        }
                    }
                })
            else {
                break;
            };
            pool.workers.push(worker);
            pool.senders.push(tx);
        }
        pool
    }

    fn submit(&mut self, directory: usize, path: &Path) -> mpsc::Receiver<Option<Track>> {
        let (tx, rx) = mpsc::channel();
        if self.senders.is_empty()
            || self.senders[directory % self.senders.len()]
                .send((path.to_owned(), tx.clone()))
                .is_err()
        {
            let _ = tx.send(scanner::scan_track_with_covers(path, None, &mut self.fallback).ok());
        }
        rx
    }
}

impl Drop for ProbePool {
    fn drop(&mut self) {
        self.senders.clear();
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

enum PendingProbe {
    Cached(Cached),
    Reading(mpsc::Receiver<Option<Track>>),
}

struct Candidate {
    path: PathBuf,
    stamp: Option<FileStamp>,
    folder: Rc<crate::scan_index::FolderSnapshot>,
    probe: PendingProbe,
}

/// [`scan_root_bounded`] over the subtrees in `scope`, reusing the tags of
/// files whose modification time and size match `index`.
pub fn scan_root_indexed(
    root: &Path,
    generation: u64,
    scope: Option<&[PathBuf]>,
    limits: &ScanLimits,
    index: &mut ScanIndex,
    is_cancelled: &dyn Fn() -> bool,
    progress: &dyn Fn(&[Track]),
) -> RootScan {
    let before = index.unique_tracks(root);
    let mut filesystems = crate::scan_index::ScanFilesystems::default();
    let start = Instant::now();
    let mut tracks: Vec<Track> = Vec::new();
    let mut undecodable: Vec<PathBuf> = Vec::new();
    let mut directories: Vec<PathBuf> = Vec::new();
    let mut pool = None;
    let mut pending = VecDeque::<Candidate>::new();
    let mut path_bytes = 0usize;
    let mut meta_bytes = 0usize;
    let mut files_visited = 0usize;
    let mut probed = 0usize;
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let scope = scope.and_then(|dirs| effective_scope(root, dirs));

    let done = |root: &Path, tracks, undecodable, directories, completion, probed| RootScan {
        root: root.to_path_buf(),
        generation,
        tracks,
        moved: HashMap::new(),
        undecodable,
        directories,
        completion,
        scope: scope.clone(),
        probed,
        prepared: None,
        poll_only: false,
    };

    let root_meta = match std::fs::symlink_metadata(root) {
        Ok(m) => m,
        Err(_) => {
            return done(
                root,
                tracks,
                undecodable,
                directories,
                ScanCompletion::Vanished,
                probed,
            );
        }
    };
    if !root_meta.is_dir() {
        return done(
            root,
            tracks,
            undecodable,
            directories,
            ScanCompletion::Vanished,
            probed,
        );
    }
    let canon_root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let root_host = crate::portal_path::host_path(root);

    let mut stack: Vec<(PathBuf, usize)> = match &scope {
        None => vec![(root.to_path_buf(), 0)],
        Some(dirs) => dirs
            .iter()
            .map(|dir| {
                let depth = dir
                    .strip_prefix(root)
                    .map_or(0, |rel| rel.components().count());
                (dir.clone(), depth)
            })
            .collect(),
    };
    let mut completion = ScanCompletion::Complete;

    let mut admit = |candidate: Candidate, index: &mut ScanIndex| -> Result<(), RefusalReason> {
        let Candidate {
            path,
            stamp,
            folder,
            probe,
        } = candidate;
        let result = match probe {
            PendingProbe::Cached(Cached::Track(track)) => Some(*track),
            PendingProbe::Cached(Cached::Undecodable) => None,
            PendingProbe::Reading(rx) => {
                let result = rx.recv().map_err(|_| RefusalReason::Unreadable)?;
                if let Some(stamp) = stamp {
                    match &result {
                        Some(track) => index.record_track(track, stamp, &folder),
                        None => index.record_undecodable(&path, stamp),
                    }
                }
                result
            }
        };
        let Some(mut track) = result else {
            undecodable.push(path);
            return Ok(());
        };
        if tracks.len() >= limits.max_tracks {
            return Err(RefusalReason::Tracks);
        }
        track.host_path = crate::portal_path::host_below(root, root_host.as_deref(), &path);
        meta_bytes = meta_bytes.saturating_add(metadata_bytes(&track));
        if meta_bytes > limits.max_metadata_bytes {
            return Err(RefusalReason::MetadataBytes);
        }
        tracks.push(track);
        if tracks.len() == 8 || tracks.len().is_multiple_of(100) {
            progress(&tracks);
        }
        Ok(())
    };

    'outer: while let Some((dir, depth)) = stack.pop() {
        if is_cancelled() {
            completion = ScanCompletion::Refused(RefusalReason::Cancelled);
            break;
        }
        if start.elapsed() > limits.max_duration {
            completion = ScanCompletion::Refused(RefusalReason::Duration);
            break;
        }
        if directories.len() >= limits.max_directories {
            completion = ScanCompletion::Refused(RefusalReason::Directories);
            break;
        }
        let dir_bytes = dir.as_os_str().len();
        if path_bytes.saturating_add(dir_bytes) > limits.max_path_bytes {
            completion = ScanCompletion::Refused(RefusalReason::PathBytes);
            break;
        }
        path_bytes += dir_bytes;
        directories.push(dir.clone());

        let read = match std::fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(_) => {
                if dir == root {
                    completion = ScanCompletion::Vanished;
                    break;
                }
                // An unreadable subdirectory makes membership unknowable, so
                // the scan is no longer authoritative for removals.
                completion = ScanCompletion::Refused(RefusalReason::Unreadable);
                continue;
            }
        };

        let folder = Rc::new(crate::scan_index::FolderSnapshot::default());
        for entry in read {
            if is_cancelled() {
                completion = ScanCompletion::Refused(RefusalReason::Cancelled);
                break 'outer;
            }
            let entry = match entry {
                Ok(e) => e,
                Err(_) => {
                    completion = ScanCompletion::Refused(RefusalReason::Unreadable);
                    continue;
                }
            };
            let path = entry.path();
            // Charge every visited entry path, directory or file, before any
            // metadata or tag work, so the byte cap bounds the whole traversal
            // rather than only admitted tracks.
            let entry_bytes = path.as_os_str().len();
            if path_bytes.saturating_add(entry_bytes) > limits.max_path_bytes {
                completion = ScanCompletion::Refused(RefusalReason::PathBytes);
                break 'outer;
            }
            path_bytes = path_bytes.saturating_add(entry_bytes);
            // Apps keep unfinished files under hidden names.
            if entry.file_name().as_encoded_bytes().starts_with(b".") {
                continue;
            }

            let file_type = match entry.file_type() {
                Ok(t) => t,
                Err(_) => {
                    completion = ScanCompletion::Refused(RefusalReason::Unreadable);
                    continue;
                }
            };

            let (is_dir, is_file) = if file_type.is_symlink() {
                match std::fs::canonicalize(&path) {
                    Ok(target) if target.starts_with(&canon_root) => {
                        match std::fs::metadata(&path) {
                            Ok(m) => (m.is_dir(), m.is_file()),
                            Err(_) => (false, false),
                        }
                    }
                    // A symlink resolving outside the root, or one that cannot
                    // be resolved, is not followed.
                    _ => (false, false),
                }
            } else {
                (file_type.is_dir(), file_type.is_file())
            };

            if is_dir && !file_type.is_symlink() {
                if depth + 1 > limits.max_depth {
                    completion = ScanCompletion::Refused(RefusalReason::Depth);
                    continue;
                }
                stack.push((path, depth + 1));
            } else if is_file {
                files_visited += 1;
                if files_visited > limits.max_files_visited {
                    completion = ScanCompletion::Refused(RefusalReason::FilesVisited);
                    break 'outer;
                }
                if !scanner::is_audio_file(&path) {
                    continue;
                }
                seen.insert(path.clone());
                let stamp = std::fs::metadata(&path)
                    .ok()
                    .map(|meta| filesystems.song(&path, &meta));
                let probe = match stamp.and_then(|stamp| index.lookup(&path, stamp, &folder)) {
                    Some(hit) => PendingProbe::Cached(hit),
                    None => {
                        probed += 1;
                        PendingProbe::Reading(
                            pool.get_or_insert_with(ProbePool::new)
                                .submit(directories.len(), &path),
                        )
                    }
                };
                pending.push_back(Candidate {
                    path,
                    stamp,
                    folder: folder.clone(),
                    probe,
                });
                if pending.len() >= 64
                    && let Err(reason) = admit(pending.pop_front().unwrap(), index)
                {
                    completion = ScanCompletion::Refused(reason);
                    break 'outer;
                }
            }
        }
    }
    if !matches!(
        completion,
        ScanCompletion::Refused(
            RefusalReason::Cancelled | RefusalReason::Tracks | RefusalReason::MetadataBytes
        )
    ) {
        for candidate in pending {
            if is_cancelled() {
                completion = ScanCompletion::Refused(RefusalReason::Cancelled);
                break;
            }
            if let Err(reason) = admit(candidate, index) {
                completion = ScanCompletion::Refused(reason);
                break;
            }
        }
    }

    let mut result = done(root, tracks, undecodable, directories, completion, probed);
    if result.is_complete() {
        let pruned = scope.clone().unwrap_or_else(|| vec![root.to_path_buf()]);
        index.retain_seen(&pruned, &seen);
        let after = index.unique_tracks(root);
        for (stamp, old) in before {
            if let Some(old) = old
                && let Some(Some(new)) = after.get(&stamp)
                && seen.contains(new)
                && &old != new
            {
                result.moved.insert(old, new.clone());
            }
        }
    }
    result
}

// The outermost existing directories covering `dirs` below `root`, or `None`
// when the whole root must be walked.
fn effective_scope(root: &Path, dirs: &[PathBuf]) -> Option<Vec<PathBuf>> {
    let mut resolved: BTreeSet<PathBuf> = BTreeSet::new();
    for dir in dirs {
        let mut candidate = dir.as_path();
        loop {
            if !candidate.starts_with(root) || candidate == root {
                return None;
            }
            let is_dir = std::fs::symlink_metadata(candidate).is_ok_and(|meta| meta.is_dir());
            if is_dir {
                break;
            }
            candidate = candidate.parent()?;
        }
        resolved.insert(candidate.to_path_buf());
    }
    let mut outermost: Vec<PathBuf> = Vec::new();
    for dir in resolved {
        if !outermost.iter().any(|kept| dir.starts_with(kept)) {
            outermost.push(dir);
        }
    }
    (!outermost.is_empty()).then_some(outermost)
}

/// A read-only sample. Only the completed scan can change availability or
/// resolve saved queue entries.
#[derive(Clone, Default)]
pub struct ScanProgress {
    generation: u64,
    pub count: usize,
    pub sample: Arc<[Track]>,
}

/// Performs bounded root scans.
pub trait RootScanProvider: Send + Sync + 'static {
    fn progress(&self) -> Option<ScanProgress> {
        None
    }

    /// Run `request`, stamping the result with its generation.
    fn scan(&self, request: &ScanRequest, is_cancelled: &dyn Fn() -> bool) -> RootScan;
}

/// Production provider: a real bounded filesystem walk over a scan index.
#[derive(Default)]
pub struct FilesystemScanProvider {
    limits: ScanLimits,
    index_file: Option<PathBuf>,
    // Loaded on the first scan so startup never reads it on the UI thread.
    index: Mutex<Option<ScanIndex>>,
    progress: Mutex<ScanProgress>,
}

impl FilesystemScanProvider {
    /// A provider whose index persists in `index_file`.
    #[must_use]
    pub fn persistent(index_file: PathBuf) -> Self {
        Self {
            index_file: Some(index_file),
            ..Self::default()
        }
    }
}

impl RootScanProvider for FilesystemScanProvider {
    fn progress(&self) -> Option<ScanProgress> {
        self.progress
            .try_lock()
            .ok()
            .map(|progress| progress.clone())
    }

    fn scan(&self, request: &ScanRequest, is_cancelled: &dyn Fn() -> bool) -> RootScan {
        // Remote changes may never produce inotify events. Avoid a blocking
        // watch installation per directory on these mounts.
        let poll_only = !crate::portal_path::is_document_path(&request.root)
            && rustix::fs::statfs(&request.root).is_ok_and(|fs| {
                let kind = fs.f_type as u32;
                kind == libc::FUSE_SUPER_MAGIC as u32
                    || kind == libc::NFS_SUPER_MAGIC as u32
                    || matches!(kind, 0xff534d42 | 0xfe534d42) // CIFS and SMB2
            });
        let mut limits = if request.manual {
            ScanLimits::manual()
        } else if request.periodic {
            ScanLimits {
                max_duration: self.limits.max_duration,
                ..ScanLimits::manual()
            }
        } else {
            self.limits
        };
        if poll_only && !request.manual {
            limits.max_duration = Duration::from_secs(300);
        }
        let mut guard = self
            .index
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *self
            .progress
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = ScanProgress {
            generation: request.generation,
            ..Default::default()
        };
        let index = guard.get_or_insert_with(|| match &self.index_file {
            Some(file) => ScanIndex::load(file.clone()),
            None => ScanIndex::ephemeral(),
        });
        let mut scan = scan_root_indexed(
            &request.root,
            request.generation,
            request.scope.as_deref(),
            &limits,
            index,
            is_cancelled,
            &|tracks| {
                let mut progress = self
                    .progress
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                progress.count = tracks.len();
                if progress.sample.is_empty() {
                    progress.sample = Arc::from(&tracks[..8]);
                }
            },
        );
        scan.poll_only = poll_only;
        index.save_if_dirty();
        if scan.completion == ScanCompletion::Complete && self.index_file.is_some() {
            crate::art::prune_cover_store(index.cover_keys());
        }
        scan
    }
}

/// Whether automatic updates are trustworthy for a configured root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RootAvailability {
    /// Every directory in the last complete scan is watched.
    Live,
    /// Watches are incomplete (cap exceeded or an install failed); the last
    /// safe watch set is retained and a manual rescan is the honest recovery.
    Partial(String),
    /// The root vanished or became unreadable; its last known tracks are kept.
    Unavailable(String),
    /// The backend reported a non-fatal probe error; the watch stays live.
    ProbeFailed(String),
}

/// One dispatch the coordinator asks its owner to run.
pub type ScanDispatch = ScanRequest;

// What the next scan of a root must cover.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum Pending {
    #[default]
    Nothing,
    Dirs(BTreeSet<PathBuf>),
    Root,
}

impl Pending {
    fn merge(&mut self, other: Pending) {
        *self = match (std::mem::take(self), other) {
            (Pending::Root, _) | (_, Pending::Root) => Pending::Root,
            (Pending::Dirs(mut dirs), Pending::Dirs(more)) => {
                dirs.extend(more);
                Pending::Dirs(dirs)
            }
            (Pending::Nothing, other) | (other, Pending::Nothing) => other,
        };
    }

    fn of_scope(scope: Option<&[PathBuf]>) -> Self {
        match scope {
            None => Pending::Root,
            Some(dirs) => Pending::Dirs(dirs.iter().cloned().collect()),
        }
    }
}

struct RootState {
    in_flight: Option<u64>,
    in_flight_scope: Option<Vec<PathBuf>>,
    pending: Pending,
    follow_up: bool,
    due_at: Option<Instant>,
    periodic_due: Option<Instant>,
    watches: Vec<(WatchId, PathBuf)>,
    last_safe_dirs: Vec<PathBuf>,
    availability: RootAvailability,
    /// A manual Rescan is awaiting a terminal, so the next fully-settled scan
    /// posts one completion status. Coalesced across in-flight follow-ups.
    manual: bool,
}

impl RootState {
    fn new() -> Self {
        Self {
            in_flight: None,
            in_flight_scope: None,
            pending: Pending::Root,
            follow_up: false,
            due_at: None,
            periodic_due: None,
            watches: Vec::new(),
            last_safe_dirs: Vec::new(),
            availability: RootAvailability::Live,
            manual: false,
        }
    }

    fn use_periodic_scans(&mut self) {
        self.availability = RootAvailability::Partial("Folder watch coverage is limited.".into());
        self.periodic_due
            .get_or_insert_with(|| Instant::now() + PERIODIC_RESCAN);
    }
}

/// Owns the directory-watch service, the scan owner, and per-root scheduling.
pub struct LibraryWatcher {
    service: DirectoryWatchService,
    provider: Arc<dyn RootScanProvider>,
    owner: BlockingTaskOwner,
    roots: HashMap<PathBuf, RootState>,
    next_generation: u64,
}

impl std::fmt::Debug for LibraryWatcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LibraryWatcher")
            .field("roots", &self.roots.len())
            .field("active_watches", &self.service.active_watches())
            .field("next_generation", &self.next_generation)
            .finish_non_exhaustive()
    }
}

impl LibraryWatcher {
    /// Build a watcher over an explicit backend, provider, and worker owner.
    #[must_use]
    pub fn with_parts(
        backend: Arc<dyn DirectoryWatchBackend>,
        provider: Arc<dyn RootScanProvider>,
        owner: BlockingTaskOwner,
    ) -> Self {
        let service = DirectoryWatchService::with_config(
            backend,
            MAX_WATCHES,
            enzui_core::file_tree_watch::DEFAULT_MAX_PENDING_PER_WATCH,
            enzui_core::file_tree_watch::DEFAULT_MAX_PATH_BYTES,
        );
        Self {
            service,
            provider,
            owner,
            roots: HashMap::new(),
            next_generation: 1,
        }
    }

    /// Build the shipping watcher: an `inotify` backend on Linux (falling back
    /// to the no-op backend when the FD cannot be created), a bounded
    /// filesystem scan provider, and a one-worker scan owner.
    #[must_use]
    pub fn shipping() -> Self {
        let backend = default_backend();
        let owner = scan_owner();
        let provider = match cache_dir() {
            Some(dir) => {
                crate::art::configure_cover_store(dir.join("covers"));
                FilesystemScanProvider::persistent(dir.join("library-index.json"))
            }
            None => FilesystemScanProvider::default(),
        };
        Self::with_parts(backend, Arc::new(provider), owner)
    }

    /// The event-driven directory-change subscription.
    pub fn subscription(&self) -> Subscription<Vec<WatchDelivery>> {
        self.service.subscription()
    }

    pub fn progress(&self) -> Option<ScanProgress> {
        let progress = self.provider.progress()?;
        self.roots
            .values()
            .any(|root| root.in_flight == Some(progress.generation))
            .then_some(progress)
    }

    /// Whether the coordinator has debounce or retry work pending, so its wake
    /// tick should be armed this frame.
    #[must_use]
    pub fn wants_tick(&self) -> bool {
        self.roots
            .values()
            .any(|r| r.due_at.is_some() || r.in_flight.is_some())
    }

    pub fn periodic_deadline(&self) -> Option<Instant> {
        self.roots
            .values()
            .filter(|root| root.in_flight.is_none())
            .filter_map(|root| root.periodic_due)
            .min()
    }

    /// One bounded, persistent status line while any root is not fully live,
    /// or `None` when every configured root is live.
    #[must_use]
    pub fn status_notice(&self) -> Option<String> {
        let mut partial = 0usize;
        let mut unavailable = 0usize;
        for state in self.roots.values() {
            match state.availability {
                RootAvailability::Live => {}
                RootAvailability::Partial(_) => partial += 1,
                RootAvailability::Unavailable(_) => unavailable += 1,
                RootAvailability::ProbeFailed(_) => partial += 1,
            }
        }
        if partial == 0 && unavailable == 0 {
            return None;
        }
        if unavailable == 0
            && self.roots.values().all(|root| {
                matches!(root.availability, RootAvailability::Live) || root.periodic_due.is_some()
            })
        {
            return Some("Music checks folders it cannot watch every 30 seconds.".into());
        }
        Some(
            "Automatic library updates are unavailable or partial. \
             Use Rescan Library to refresh."
                .to_string(),
        )
    }

    /// Register a configured root and arm an immediate authoritative scan.
    ///
    /// The root's own directory watch is installed only after that first
    /// complete scan reconciles the watch set, so a freshly added folder is
    /// scanned before it is watched. When a scan is already in flight for the
    /// root, one follow-up is armed instead of restarting it.
    pub fn register_root(&mut self, root: PathBuf, now: Instant) {
        let state = self.roots.entry(root).or_insert_with(RootState::new);
        state.pending = Pending::Root;
        if state.in_flight.is_some() {
            state.follow_up = true;
        } else {
            state.due_at = Some(now);
        }
    }

    /// Arm an immediate authoritative rescan of a configured root, as the
    /// manual `Rescan Library` does.
    ///
    /// Shares the watcher's generation and reconciliation path, and flags the
    /// root so its next settled scan posts one terminal status.
    pub fn request_rescan(&mut self, root: PathBuf, now: Instant) {
        self.register_root(root.clone(), now);
        if let Some(state) = self.roots.get_mut(&root) {
            state.manual = true;
        }
    }

    /// Whether a manual Rescan of `root` has fully settled (no scan in flight
    /// and no further deadline armed), consuming the flag so its terminal
    /// status is posted exactly once. Automatic scans never set it.
    pub fn take_manual_if_settled(&mut self, root: &Path) -> bool {
        let Some(state) = self.roots.get_mut(root) else {
            return false;
        };
        if state.manual && state.in_flight.is_none() && state.due_at.is_none() {
            state.manual = false;
            true
        } else {
            false
        }
    }

    /// Forget a root and unwatch every directory it owned.
    pub fn remove_root(&mut self, root: &Path) {
        if let Some(state) = self.roots.remove(root) {
            for (id, _) in state.watches {
                self.service.unwatch(id);
            }
        }
    }

    /// Coalesce a delivery burst into per-root debounce deadlines and typed
    /// policy for overflow, vanished, and probe-failed outcomes.
    pub fn on_deliveries(&mut self, deliveries: &[WatchDelivery], now: Instant) {
        for delivery in deliveries {
            let Some(root) = self.owning_root(&delivery.path) else {
                continue;
            };
            match &delivery.outcome {
                WatchOutcome::Changes(changes) => {
                    let significant = changes.iter().any(is_significant_change);
                    if significant {
                        let dirs = BTreeSet::from([delivery.path.clone()]);
                        self.arm_rescan(&root, Pending::Dirs(dirs), now);
                    }
                }
                WatchOutcome::Overflow => {
                    self.arm_rescan(&root, Pending::Root, now);
                }
                WatchOutcome::Vanished => {
                    if let Some(state) = self.roots.get_mut(&root) {
                        state.availability = RootAvailability::Unavailable(
                            "A watched folder is no longer available.".to_string(),
                        );
                    }
                }
                WatchOutcome::ProbeFailed(msg) => {
                    if let Some(state) = self.roots.get_mut(&root) {
                        state.availability = RootAvailability::ProbeFailed(msg.clone());
                    }
                }
            }
        }
    }

    fn arm_rescan(&mut self, root: &Path, scope: Pending, now: Instant) {
        let Some(state) = self.roots.get_mut(root) else {
            return;
        };
        state.pending.merge(scope);
        if state.in_flight.is_some() {
            // One follow-up is armed for the whole in-flight window.
            state.follow_up = true;
        } else {
            // Trailing debounce: the deadline moves out with each burst.
            state.due_at = Some(now + DEBOUNCE);
        }
    }

    /// Return the roots whose debounce or retry deadline has elapsed, marking
    /// each one in flight under a fresh generation. A root already in flight is
    /// never dispatched again here.
    pub fn dispatch_due(&mut self, now: Instant) -> Vec<ScanDispatch> {
        let mut out = Vec::new();
        for (root, state) in &mut self.roots {
            if state.in_flight.is_some() {
                continue;
            }
            let periodic = state.periodic_due.is_some_and(|due| due <= now);
            if periodic {
                state.pending = Pending::Root;
                state.periodic_due = Some(now + PERIODIC_RESCAN);
            } else if state.due_at.is_none_or(|due| due > now) {
                continue;
            }
            state.due_at = None;
            let generation = self.next_generation;
            self.next_generation = self.next_generation.wrapping_add(1);
            state.in_flight = Some(generation);
            let scope = match std::mem::take(&mut state.pending) {
                Pending::Dirs(dirs) => Some(dirs.into_iter().collect::<Vec<_>>()),
                Pending::Nothing | Pending::Root => None,
            };
            state.in_flight_scope.clone_from(&scope);
            out.push(ScanDispatch {
                root: root.clone(),
                generation,
                scope,
                manual: state.manual,
                periodic: periodic
                    || (state.periodic_due.is_some() && state.in_flight_scope.is_none()),
            });
        }
        out
    }

    /// Submit one scan to the bounded owner. The returned future settles once;
    /// dropping it cancels the generation but the running walk keeps its slot.
    pub fn submit_scan(&self, request: ScanRequest, initial: bool) -> BlockingTask<RootScan> {
        let provider = Arc::clone(&self.provider);
        self.owner.submit(request.generation, move |ctx| {
            let mut scan = provider.scan(&request, &|| ctx.is_cancelled());
            if initial && scan.tracks.len() >= 1024 && !ctx.is_cancelled() {
                scan.prepare_initial();
            }
            scan
        })
    }

    /// Whether `scan` is the live in-flight generation for its root.
    ///
    /// A completion for a removed root, or for a generation that has been
    /// superseded, is inert. On acceptance the in-flight marker is cleared and,
    /// when a change was seen mid-scan, one follow-up deadline is armed.
    pub fn accept_completion(&mut self, scan: &RootScan, now: Instant) -> bool {
        let Some(state) = self.roots.get_mut(&scan.root) else {
            return false;
        };
        if state.in_flight != Some(scan.generation) {
            return false;
        }
        state.in_flight = None;
        state.in_flight_scope = None;
        // A scan cut by its time budget resumes; files it read are reused unchanged.
        if scan.completion == ScanCompletion::Refused(RefusalReason::Duration) && scan.probed > 0 {
            state
                .pending
                .merge(Pending::of_scope(scan.scope.as_deref()));
            state.follow_up = true;
        }
        if state.follow_up {
            state.follow_up = false;
            state.due_at = Some(now);
        }
        true
    }

    /// Retain intent after a refused (busy/cancelled/shutdown) submission and
    /// schedule a bounded retry rather than spinning.
    pub fn on_scan_refused(&mut self, root: &Path, generation: u64, now: Instant) {
        if let Some(state) = self.roots.get_mut(root)
            && state.in_flight == Some(generation)
        {
            state.in_flight = None;
            let scope = state.in_flight_scope.take();
            state.pending.merge(Pending::of_scope(scope.as_deref()));
            state.due_at = Some(now + BUSY_RETRY);
        }
    }

    /// Reconcile the exact directory watch set for `root` to the traversed
    /// directories of a complete scan.
    ///
    /// New watches install before any stale watch is removed, and the exact
    /// prior safe set survives every failure: if temporary service capacity
    /// cannot hold the old and new sets at once, or an install fails, every
    /// newly installed id is rolled back, the prior set is left intact, and the
    /// root falls back to periodic scans. Only when all additions succeed are
    /// stale watches removed and the exact desired set installed.
    pub fn reconcile_watches(&mut self, root: &Path, directories: &[PathBuf]) {
        if !self.roots.contains_key(root) {
            return;
        }
        let mut desired: Vec<PathBuf> = Vec::new();
        let mut seen: HashSet<&Path> = HashSet::new();
        for dir in directories {
            if seen.insert(dir.as_path()) {
                desired.push(dir.clone());
            }
        }
        let desired_set: HashSet<&Path> = desired.iter().map(PathBuf::as_path).collect();

        let current: Vec<(WatchId, PathBuf)> = self
            .roots
            .get(root)
            .map(|s| s.watches.clone())
            .unwrap_or_default();
        let current_set: HashSet<&Path> = current.iter().map(|(_, p)| p.as_path()).collect();

        let additions: Vec<PathBuf> = desired
            .iter()
            .filter(|d| !current_set.contains(d.as_path()))
            .cloned()
            .collect();
        let stale: Vec<WatchId> = current
            .iter()
            .filter(|(_, p)| !desired_set.contains(p.as_path()))
            .map(|(id, _)| *id)
            .collect();

        let others: usize = self
            .roots
            .iter()
            .filter(|(other, _)| other.as_path() != root)
            .map(|(_, s)| s.watches.len())
            .sum();
        // Install-before-remove needs room for the old and new sets together.
        let peak = others + current.len() + additions.len();
        if peak > self.service.max_watches() {
            if let Some(state) = self.roots.get_mut(root) {
                state.use_periodic_scans();
            }
            return;
        }

        let mut installed: Vec<(WatchId, PathBuf)> = Vec::with_capacity(additions.len());
        for dir in &additions {
            match self.service.watch(dir.clone()) {
                Ok(id) => installed.push((id, dir.clone())),
                Err(_) => {
                    for (id, _) in installed {
                        self.service.unwatch(id);
                    }
                    if let Some(state) = self.roots.get_mut(root) {
                        state.use_periodic_scans();
                    }
                    return;
                }
            }
        }

        for id in stale {
            self.service.unwatch(id);
        }
        let mut next: Vec<(WatchId, PathBuf)> = current
            .into_iter()
            .filter(|(_, p)| desired_set.contains(p.as_path()))
            .collect();
        next.extend(installed);
        if let Some(state) = self.roots.get_mut(root) {
            state.watches = next;
            state.periodic_due = None;
            state.last_safe_dirs = desired;
            state.availability = RootAvailability::Live;
        }
    }

    /// Reconcile watches after a complete scan, keeping the watched directories
    /// outside a scoped scan's subtrees.
    pub fn reconcile_scan_watches(
        &mut self,
        root: &Path,
        scope: Option<&[PathBuf]>,
        directories: &[PathBuf],
        poll_only: bool,
    ) {
        if poll_only {
            if let Some(state) = self.roots.get_mut(root) {
                for (id, _) in state.watches.drain(..) {
                    self.service.unwatch(id);
                }
                state.last_safe_dirs.clear();
                state.use_periodic_scans();
                state.periodic_due = Some(Instant::now() + Duration::from_secs(300));
            }
            return;
        }
        let Some(scope) = scope else {
            self.reconcile_watches(root, directories);
            return;
        };
        let Some(state) = self.roots.get(root) else {
            return;
        };
        if state.periodic_due.is_some() {
            return;
        }
        let mut desired: Vec<PathBuf> = state
            .last_safe_dirs
            .iter()
            .filter(|dir| !scope.iter().any(|scoped| dir.starts_with(scoped)))
            .cloned()
            .collect();
        desired.extend(directories.iter().cloned());
        self.reconcile_watches(root, &desired);
    }

    /// Mark a root unavailable without purging its known tracks.
    pub fn mark_unavailable(&mut self, root: &Path, reason: impl Into<String>) {
        if let Some(state) = self.roots.get_mut(root) {
            state.availability = RootAvailability::Unavailable(reason.into());
        }
    }

    /// Mark a root partial (refused/limit-hit scan) without purging tracks.
    pub fn mark_partial(&mut self, root: &Path, reason: impl Into<String>) {
        if let Some(state) = self.roots.get_mut(root) {
            state.availability = RootAvailability::Partial(reason.into());
        }
    }

    fn owning_root(&self, path: &Path) -> Option<PathBuf> {
        // A watched directory belongs to the deepest configured root that is
        // its ancestor.
        self.roots
            .keys()
            .filter(|root| path.starts_with(root))
            .max_by_key(|root| root.as_os_str().len())
            .cloned()
    }

    #[cfg(test)]
    pub(crate) fn in_flight_generation(&self, root: &Path) -> Option<u64> {
        self.roots.get(root).and_then(|s| s.in_flight)
    }
}

fn is_significant_change(change: &DirectoryChange) -> bool {
    // `DirectoryChange` has no file-type bit and a dotted name may be a music
    // directory, so creation and deletion are always significant.
    let touches_audio = |p: &Path| -> bool {
        scanner::is_audio_file(p)
            || p.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| crate::art::cover_sidecar_tier(name).is_some())
    };
    match change {
        DirectoryChange::Created(_) | DirectoryChange::Deleted(_) => true,
        DirectoryChange::Modified(p) => touches_audio(p),
        DirectoryChange::Renamed { from, to } => touches_audio(from) || touches_audio(to),
    }
}

/// Build the default directory-watch backend for this build.
///
/// A normal Linux runtime gets an `inotify` backend; a failure to create the
/// FD, and every non-Linux or test build, gets a backend that refuses to watch
/// so the app keeps its explicit manual-refresh path rather than claiming a
/// live library it cannot deliver.
#[must_use]
pub fn default_backend() -> Arc<dyn DirectoryWatchBackend> {
    #[cfg(all(target_os = "linux", not(test)))]
    {
        match enzui_core::file_tree_watch::linux::LinuxInotifyBackend::new() {
            Ok(backend) => Arc::new(backend),
            Err(_) => Arc::new(enzui_core::file_tree_watch::NoopBackend),
        }
    }
    #[cfg(not(all(target_os = "linux", not(test))))]
    {
        Arc::new(enzui_core::file_tree_watch::NoopBackend)
    }
}

fn cache_dir() -> Option<PathBuf> {
    let cache_home = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))?;
    Some(cache_home.join("enzim-music"))
}

/// Build the bounded owner the scan walk runs on, degrading to an unavailable
/// owner (every submission settles as shut down) if the thread cannot spawn.
#[must_use]
pub fn scan_owner() -> BlockingTaskOwner {
    let workers = NonZeroUsize::new(1).expect("nonzero worker count");
    let queue = NonZeroUsize::new(4).expect("nonzero queue capacity");
    BlockingTaskOwner::new("music-library-scan", workers, queue)
        .unwrap_or_else(|_| BlockingTaskOwner::unavailable(queue))
}

#[cfg(test)]
impl LibraryWatcher {
    #[must_use]
    pub fn availability(&self, root: &Path) -> Option<&RootAvailability> {
        self.roots.get(root).map(|r| &r.availability)
    }
}
