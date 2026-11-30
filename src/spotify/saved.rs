//! Which credentials Music has put in the desktop keyring.
//!
//! Reading the keyring while it is locked makes the desktop ask for its
//! password, so Music asks it only for something it saved there. A marker
//! file, holding no secret, records each saved credential. A profile from
//! before the markers is asked once per credential, and the answer is
//! recorded.

use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    SpotifyLogin,
    SoloistKey,
}

impl Slot {
    fn name(self) -> &'static str {
        match self {
            Self::SpotifyLogin => "spotify-login",
            Self::SoloistKey => "soloist-key",
        }
    }
}

// `<data-home>/music-app`, where Music keeps its state.
fn app_dir() -> Option<PathBuf> {
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .map(|home| home.join(".local/share"))
        })?;
    Some(data.join("music-app"))
}

fn marker(app: &Path, slot: Slot) -> PathBuf {
    app.join("keyring").join(slot.name())
}

fn checked(app: &Path, slot: Slot) -> PathBuf {
    app.join("keyring").join(format!("{}.checked", slot.name()))
}

fn touch(path: &Path) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(path, b"");
}

// Whether the keyring may hold `slot` and should be asked for it.
fn worth_asking_in(app: &Path, slot: Slot) -> bool {
    if marker(app, slot).exists() {
        return true;
    }
    if checked(app, slot).exists() {
        return false;
    }
    // A profile that predates the markers may hold a saved credential.
    if app.join("state.json").exists() {
        return true;
    }
    touch(&checked(app, slot));
    false
}

fn record_in(app: &Path, slot: Slot, saved: bool) {
    if saved {
        touch(&marker(app, slot));
    } else {
        let _ = std::fs::remove_file(marker(app, slot));
    }
    touch(&checked(app, slot));
}

/// Initialize both slots before Music writes the first state file.
pub fn note_new_profile(state: &Path) {
    if !state.exists() && let Some(app) = state.parent() {
        for slot in [Slot::SpotifyLogin, Slot::SoloistKey] {
            let _ = worth_asking_in(app, slot);
        }
    }
}

/// Whether to read `slot` from the keyring.
pub fn worth_asking(slot: Slot) -> bool {
    app_dir().is_some_and(|app| worth_asking_in(&app, slot))
}

/// Records whether the keyring holds `slot` now.
pub fn record(slot: Slot, saved: bool) {
    if let Some(app) = app_dir() {
        record_in(&app, slot, saved);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_profile_never_asks_the_keyring() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("music-app");
        note_new_profile(&app.join("state.json"));
        std::fs::write(app.join("state.json"), b"{}").unwrap();
        assert!(!worth_asking_in(&app, Slot::SpotifyLogin));
        record_in(&app, Slot::SpotifyLogin, true);
        assert!(worth_asking_in(&app, Slot::SpotifyLogin));
        assert!(!worth_asking_in(&app, Slot::SoloistKey));
        record_in(&app, Slot::SpotifyLogin, false);
        assert!(!worth_asking_in(&app, Slot::SpotifyLogin));
    }

    #[test]
    fn an_older_profile_is_asked_once() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("music-app");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(app.join("state.json"), b"{}").unwrap();
        assert!(worth_asking_in(&app, Slot::SoloistKey));
        record_in(&app, Slot::SoloistKey, false);
        assert!(!worth_asking_in(&app, Slot::SoloistKey));
    }
}
