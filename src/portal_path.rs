//! Host locations of document-portal paths.
//!
//! A folder chosen through the portal, or a file opened from Files, reaches
//! the sandbox as `/run/user/<uid>/doc/<id>/…` or `/run/flatpak/doc/<id>/…`.
//! Two grants of the same host file get different document ids, so the host
//! location is what identifies the file and what the user recognises.

use std::collections::HashMap;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, OnceLock};

const HOST_PATH_XATTR: &std::ffi::CStr = c"user.document-portal.host-path";

/// Whether `path` lies inside a document-portal mount.
pub(crate) fn is_document_path(path: &Path) -> bool {
    let mut parts = path.components().filter_map(|part| match part {
        Component::Normal(name) => Some(name.as_bytes()),
        _ => None,
    });
    if !path.is_absolute() || parts.next() != Some(b"run") {
        return false;
    }
    match parts.next() {
        Some(b"flatpak") => parts.next() == Some(b"doc") && parts.next().is_some(),
        Some(b"user") => {
            parts
                .next()
                .is_some_and(|uid| !uid.is_empty() && uid.iter().all(u8::is_ascii_digit))
                && parts.next() == Some(b"doc")
                && parts.next().is_some()
        }
        _ => false,
    }
}

/// The host path the document portal reports for `path`, or `None` for an
/// ordinary path or a portal that does not publish one.
pub(crate) fn host_path(path: &Path) -> Option<PathBuf> {
    if !is_document_path(path) {
        return None;
    }
    let mut buffer = [0u8; 4096];
    let read = rustix::fs::getxattr(path, HOST_PATH_XATTR, &mut buffer[..]).ok()?;
    let mut buffer = buffer[..read].to_vec();
    if buffer.last() == Some(&0) {
        buffer.pop();
    }
    let host = PathBuf::from(std::ffi::OsString::from_vec(buffer));
    host.is_absolute().then_some(host)
}

/// [`host_path`] memoised for folder roots, which views name on every frame.
pub(crate) fn cached_host_path(path: &Path) -> Option<PathBuf> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Option<PathBuf>>>> = OnceLock::new();
    if !is_document_path(path) {
        return None;
    }
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(known) = cache.lock().ok()?.get(path) {
        return known.clone();
    }
    let host = host_path(path);
    if let Ok(mut cache) = cache.lock()
        && cache.len() < 256
    {
        cache.insert(path.to_path_buf(), host.clone());
    }
    host
}

/// The host location of `path` beneath a scanned `root` whose host location is `root_host`.
pub(crate) fn host_below(root: &Path, root_host: Option<&Path>, path: &Path) -> Option<PathBuf> {
    let relative = path.strip_prefix(root).ok()?;
    Some(root_host?.join(relative))
}

/// A folder as the user knows it: its host location, with the home directory as `~`.
pub(crate) fn display_folder(path: &Path) -> String {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let shown = cached_host_path(path).unwrap_or_else(|| {
        if is_document_path(path) {
            path.file_name().map(PathBuf::from).unwrap_or_default()
        } else {
            path.to_path_buf()
        }
    });
    crate::library_root::display_folder_path_now(&shown, home.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn document_portal_paths_are_recognised_by_their_mount() {
        for path in [
            "/run/user/1000/doc/RNCjNFDzfDyzHBCLuYm4bA/qa",
            "/run/flatpak/doc/dQhizsa1L65onpGu_eYpZg/track.mp3",
        ] {
            assert!(is_document_path(Path::new(path)), "{path}");
        }
        for path in [
            "/run/user/1000/doc",
            "/run/user/me/doc/id/x",
            "/home/qa/Music/doc/id/x",
            "run/user/1000/doc/id/x",
        ] {
            assert!(!is_document_path(Path::new(path)), "{path}");
        }
        assert_eq!(host_path(Path::new("/home/qa/Music/a.mp3")), None);
    }

    #[test]
    fn files_below_a_portal_root_map_onto_its_host_folder() {
        let root = Path::new("/run/user/1000/doc/ID/qa");
        assert_eq!(
            host_below(
                root,
                Some(Path::new("/home/qa/qa")),
                &root.join("Album/01 QA Track 1.mp3")
            ),
            Some(PathBuf::from("/home/qa/qa/Album/01 QA Track 1.mp3"))
        );
        assert_eq!(host_below(root, None, &root.join("a.mp3")), None);
    }

    #[test]
    fn a_portal_without_host_path_metadata_uses_the_folder_name() {
        assert_eq!(
            display_folder(Path::new("/run/user/999992/doc/Fixture/Music")),
            "Music"
        );
    }
}
