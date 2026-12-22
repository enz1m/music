//! Route controls for the bounded playlist parser through the real
//! [`crate::playlist_io`] `parse` entry point.

use std::path::{Path, PathBuf};

use crate::playlist_io::{PlaylistFormat, parse};

fn base() -> &'static Path {
    Path::new("/music/lists")
}

fn p(s: &str) -> PathBuf {
    PathBuf::from(s)
}

#[test]
fn m3u_relative_parent_duplicate_and_refusal() {
    let doc = b"#EXTM3U\n\
        #EXTINF:123,Some Song\n\
        song.mp3\n\
        ../other/two.mp3\n\
        song.mp3\n\
        /abs/three.mp3\n\
        http://stream.example/live\n";
    let report = parse(doc, PlaylistFormat::M3u8, base()).expect("valid M3U document");
    assert_eq!(
        report.paths,
        vec![
            p("/music/lists/song.mp3"),
            p("/music/other/two.mp3"),
            p("/abs/three.mp3"),
        ],
        "relative joins the parent, `..` resolves lexically, absolute stands"
    );
    assert_eq!(
        report.duplicate, 1,
        "the repeated song.mp3 is one duplicate"
    );
    assert_eq!(report.refused, 1, "the http URI is one refused row");
}

#[test]
fn path_refusal_policy() {
    let doc = "#EXTM3U\n\
        \u{0001}control.mp3\n\
        smb://server/share/x.mp3\n\
        file://user:pass@host/creds.mp3\n\
        file:///music/ok%20one.mp3\n"
        .to_string();
    let report = parse(doc.as_bytes(), PlaylistFormat::M3u8, base()).expect("document parses");
    assert_eq!(
        report.paths,
        vec![p("/music/ok one.mp3")],
        "only the valid file URI is admitted, percent-decoded"
    );
    assert_eq!(report.refused, 3, "control, non-file scheme, credentials");
}
