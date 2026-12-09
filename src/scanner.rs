//! Library scanner — recursive folder scan with tag extraction.
//!
//! The direct folder-walk primitive; production traversal is
//! [`crate::library_watch::scan_root_bounded`].

mod adts;

use std::path::{Path, PathBuf};

use crate::art::CoverCache;
use crate::domain::Track;

/// Events streamed from the scanner background thread.
#[derive(Debug)]
/// Never constructed: scans return a whole `Vec<Track>`. This is the
/// streaming protocol a progressive walk would publish.
#[allow(dead_code)]
pub enum ScanEvent {
    Started(PathBuf),
    Track(Box<Track>),
    Finished { root: PathBuf, count: usize },
    Failed { root: PathBuf, reason: String },
}

/// Supported audio file extensions.
const AUDIO_EXTENSIONS: &[&str] = &[
    "mp3", "flac", "m4a", "ogg", "opus", "wav", "aac", "wma", "oga",
];

pub(crate) fn is_audio_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| AUDIO_EXTENSIONS.contains(&e.to_lowercase().as_str()))
        .unwrap_or(false)
}

/// Scan one file's tags and cover art, reusing a caller-owned [`CoverCache`].
pub fn scan_track_with_covers(
    path: &Path,
    cache: Option<&Path>,
    covers: &mut CoverCache,
) -> Result<Track, String> {
    use lofty::config::ParseOptions;
    use lofty::file::AudioFile;
    use lofty::prelude::*;
    use lofty::probe::Probe;

    let probe = Probe::open(path)
        .map_err(|e| format!("probe: {e}"))?
        .guess_file_type()
        .map_err(|e| format!("guess: {e}"))?;
    let (format, duration_secs, bitrate_kbps, sample_rate, channels, bit_depth, tag) =
        if probe.file_type() == Some(lofty::file::FileType::Aac) {
            // Lofty's ADTS property reader searches inside frame payloads for sync words.
            let props = adts::read(path).map_err(|e| format!("read ADTS: {e}"))?;
            let tagged = probe.options(ParseOptions::new().read_properties(false)).read().ok();
            let tag = tagged
                .as_ref()
                .and_then(|file| file.primary_tag().or_else(|| file.first_tag()))
                .cloned();
            ("Aac".into(), props.duration_secs, props.bitrate_kbps, props.sample_rate,
                props.channels, 0, tag)
        } else {
            let tagged = probe.read().map_err(|e| format!("read: {e}"))?;
            let props = tagged.properties();
            (
                format!("{:?}", tagged.file_type()),
                props.duration().as_secs_f64(),
                props.overall_bitrate().unwrap_or(0),
                props.sample_rate().unwrap_or(0),
                props.channels().unwrap_or(0),
                props.bit_depth().unwrap_or(0),
                tagged.primary_tag().or_else(|| tagged.first_tag()).cloned(),
            )
        };

    let (title, artist, album, album_artist, track_no, year, disc_no, genre) =
        if let Some(ref tag) = tag {
            (
                tag.title().unwrap_or_default().to_string(),
                tag.artist().unwrap_or_default().to_string(),
                tag.album().unwrap_or_default().to_string(),
                tag.get_string(&ItemKey::AlbumArtist)
                    .unwrap_or_default()
                    .to_string(),
                tag.track().unwrap_or(0),
                tag.year().unwrap_or(0),
                tag.disk().unwrap_or(0),
                tag.get_string(&ItemKey::Genre)
                    .unwrap_or_default()
                    .to_string(),
            )
        } else {
            (
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                0,
                0,
                0,
                String::new(),
            )
        };

    let mut cover_path = None;
    let mut cover = None;
    if let Some(tag) = &tag {
        use lofty::picture::PictureType;

        let (front, other): (Vec<_>, Vec<_>) = tag.pictures().iter()
            .partition(|picture| picture.pic_type() == PictureType::CoverFront);
        for picture in front.into_iter().chain(other) {
            let bytes = picture.data();
            if let Some(art) = covers.embedded(bytes) {
                cover_path = cache.and_then(|cache| {
                    let file = cache.join(format!("{}.jpg", hash_bytes(bytes)));
                    (file.is_file() || art.save_jpeg(&file)).then_some(file)
                });
                cover = Some(art);
                break;
            }
        }
    }

    if cover.is_none()
        && let Some(parent) = path.parent()
    {
        for candidate in covers.sidecars_in(parent).to_vec() {
            if let Some(art) = covers.sidecar(&candidate) {
                cover = Some(art);
                cover_path = Some(candidate);
                break;
            }
        }
    }

    let title = if title.is_empty() {
        path.file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Unknown")
            .to_string()
    } else {
        title
    };

    let replay_gain = if let Some(ref tag) = tag {
        crate::domain::ReplayGain {
            track_gain_db: tag.get_string(&ItemKey::ReplayGainTrackGain).and_then(parse_gain_db),
            track_peak: tag.get_string(&ItemKey::ReplayGainTrackPeak).and_then(parse_peak),
            album_gain_db: tag.get_string(&ItemKey::ReplayGainAlbumGain).and_then(parse_gain_db),
            album_peak: tag.get_string(&ItemKey::ReplayGainAlbumPeak).and_then(parse_peak),
        }
    } else {
        crate::domain::ReplayGain::default()
    };

    Ok(Track {
        id: 0, // assigned by Library::add_track
        path: path.to_path_buf(),
        title,
        artist,
        album: if album.is_empty() {
            "Unknown Album".into()
        } else {
            album
        },
        album_artist,
        track_no,
        disc_no,
        year,
        genre,
        format,
        duration_secs,
        bitrate_kbps,
        sample_rate,
        channels,
        bit_depth,
        cover_path,
        cover,
        // File mtime orders "Recently added", so a rescan keeps the order; now() is
        // the fallback when the stat fails.
        added_at: std::fs::metadata(path)
            .and_then(|m| m.modified())
            .unwrap_or_else(|_| std::time::SystemTime::now())
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
        play_count: 0,
        last_played_seq: 0,
        last_played_unix: 0,
        replay_gain,
        host_path: None,
    })
}

/// Parse a `REPLAYGAIN_*_GAIN` tag value into a dB float.
///
/// Accepts `-6.24 dB`, `+1.5`, comma decimals (`-6,24 dB`) and any unit
/// case. Rejects non-finite values and magnitudes beyond ±[`GAIN_SANITY_DB`],
/// which would drive the sink into destructive gain.
pub fn parse_gain_db(raw: &str) -> Option<f32> {
    let t = raw.trim();
    let t = t
        .strip_suffix("dB")
        .or_else(|| t.strip_suffix("DB"))
        .or_else(|| t.strip_suffix("Db"))
        .or_else(|| t.strip_suffix("db"))
        .unwrap_or(t)
        .trim();
    if t.is_empty() {
        return None;
    }
    let v: f32 = t.replace(',', ".").parse().ok()?;
    if !v.is_finite() || v.abs() > GAIN_SANITY_DB {
        return None;
    }
    Some(v)
}

/// The largest plausible ReplayGain magnitude, in dB. Anything beyond this is
/// treated as a corrupt tag.
pub const GAIN_SANITY_DB: f32 = 24.0;

/// Parse a `REPLAYGAIN_*_PEAK` tag value into a linear sample peak.
///
/// Peaks above 1.0 are legal (the file already clips). Comma decimals are
/// accepted. Zero, negative and non-finite peaks are rejected, since clip
/// protection divides by the peak.
pub fn parse_peak(raw: &str) -> Option<f32> {
    let v: f32 = raw.trim().replace(',', ".").parse().ok()?;
    if !v.is_finite() || v <= 0.0 || v > 4.0 {
        return None;
    }
    Some(v)
}

fn hash_bytes(bytes: &[u8]) -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- ReplayGain tag parsing ----

    #[test]
    fn gain_parsing_survives_every_real_world_spelling() {
        assert_eq!(parse_gain_db("-6.24 dB"), Some(-6.24));
        assert_eq!(parse_gain_db("+1.5 dB"), Some(1.5));
        assert_eq!(parse_gain_db("-6.24"), Some(-6.24));
        assert_eq!(parse_gain_db("-6,24 dB"), Some(-6.24), "comma decimal");
        assert_eq!(parse_gain_db("-6.24 DB"), Some(-6.24), "upper case unit");
        assert_eq!(parse_gain_db("-6.24 Db"), Some(-6.24), "mixed case unit");
        assert_eq!(parse_gain_db("   -6.24  dB   "), Some(-6.24), "whitespace");
        // 0 dB is a real value (already at reference loudness), not absent.
        assert_eq!(parse_gain_db("0.00 dB"), Some(0.0));
    }

    #[test]
    fn gain_parsing_rejects_nonsense_and_destructive_magnitudes() {
        for bad in ["", "   ", "loud", "dB", "nan dB", "inf dB", "-inf"] {
            assert_eq!(parse_gain_db(bad), None, "{bad:?} must be rejected");
        }
        assert_eq!(parse_gain_db("100 dB"), None, "absurdly loud");
        assert_eq!(parse_gain_db("-100 dB"), None, "absurdly quiet");
        // The boundary itself is accepted; just past it is not.
        assert_eq!(parse_gain_db("24 dB"), Some(GAIN_SANITY_DB));
        assert_eq!(parse_gain_db("24.5 dB"), None);
    }

    #[test]
    fn peak_parsing_keeps_valid_peaks_and_rejects_degenerate_ones() {
        assert_eq!(parse_peak("0.98481"), Some(0.98481));
        assert_eq!(parse_peak("0,984812"), Some(0.984812), "comma decimal");
        assert_eq!(parse_peak(" 1.0 "), Some(1.0));
        assert_eq!(parse_peak("1.25"), Some(1.25), "a peak > 1 is legal");

        for bad in ["0", "0.0", "-0.5", "nan", "inf", "", "loud"] {
            assert_eq!(
                parse_peak(bad),
                None,
                "{bad:?} must be rejected — a zero peak would make clip \
                 protection divide by zero"
            );
        }
    }

    #[test]
    fn parsed_tags_feed_the_clip_protection() {
        use crate::domain::{
            EqState, PlaybackState, ReplayGain, ReplayGainMode, ReplayGainState,
            effective_sample_scale_with_rg,
        };

        let rg = ReplayGain {
            track_gain_db: parse_gain_db("+6.00 dB"),
            track_peak: parse_peak("0.98"),
            album_gain_db: None,
            album_peak: None,
        };
        assert!(rg.has_any(), "the parsers must have produced a gain");
        let peak = rg
            .track_peak
            .expect("the parsers must have produced a peak");

        let pb = PlaybackState {
            volume: 1.0,
            ..PlaybackState::default()
        };
        let eq = EqState::default();
        let on = ReplayGainState {
            mode: ReplayGainMode::Track,
            prevent_clip: true,
            ..ReplayGainState::default()
        };

        let protected = effective_sample_scale_with_rg(&pb, &eq, &on, &rg);
        assert!(
            peak * protected <= 1.0 + 1e-6,
            "the PARSED peak must be what caps the scale; got {} ",
            peak * protected
        );

        let mut off = on;
        off.prevent_clip = false;
        assert!(
            peak * effective_sample_scale_with_rg(&pb, &eq, &off, &rg) > 1.0,
            "and without protection this parsed track must clip, or the tags \
             are not reaching the audio path at all"
        );
    }
}

#[test]
fn scans_adts_files_at_both_common_sample_rates() {
    for rate in [44_100, 48_000] {
        let path = PathBuf::from(format!("tests/fixtures/aac/adts-{rate}.aac"));
        let tracks = crate::desktop_open::scan_opened_paths(&[path]).unwrap();
        let track = &tracks[0];
        assert_eq!(track.sample_rate, rate);
        assert_eq!(track.channels, 2);
        assert!(track.duration_secs > 0.1);
    }
}

#[test]
fn scans_replay_gain_from_id3_user_text() {
    use lofty::config::WriteOptions;
    use lofty::id3::v2::Id3v2Tag;
    use lofty::prelude::*;

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("tagged.mp3");
    std::fs::copy("tests/fixtures/covered/01 - alpha.mp3", &path).unwrap();
    let mut tag = Id3v2Tag::new();
    for (name, value) in [
        ("REPLAYGAIN_TRACK_GAIN", "-6.50 dB"),
        ("REPLAYGAIN_TRACK_PEAK", "0.98765"),
        ("REPLAYGAIN_ALBUM_GAIN", "-4.50 dB"),
        ("REPLAYGAIN_ALBUM_PEAK", "0.95"),
    ] {
        tag.insert_user_text(name.into(), value.into());
    }
    tag.save_to_path(&path, WriteOptions::default()).unwrap();

    let track = scan_track_with_covers(&path, None, &mut CoverCache::new()).unwrap();
    assert_eq!(track.replay_gain.track_gain_db, Some(-6.5));
    assert_eq!(track.replay_gain.track_peak, Some(0.98765));
    assert_eq!(track.replay_gain.album_gain_db, Some(-4.5));
    assert_eq!(track.replay_gain.album_peak, Some(0.95));
}

#[test]
fn selects_embedded_front_cover_and_accepts_front_sidecar() {
    use lofty::config::WriteOptions;
    use lofty::id3::v2::Id3v2Tag;
    use lofty::picture::{MimeType, Picture, PictureType};
    use lofty::prelude::*;

    let temporary = tempfile::tempdir().unwrap();
    let path = temporary.path().join("album.mp3");
    std::fs::copy("tests/fixtures/covered/01 - alpha.mp3", &path).unwrap();
    let png = |width| {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(width, 10)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        bytes.into_inner()
    };
    let mut tag = Id3v2Tag::new();
    for (kind, width) in [(PictureType::CoverBack, 15), (PictureType::CoverFront, 20)] {
        tag.insert_picture(Picture::new_unchecked(kind, Some(MimeType::Png), None, png(width)));
    }
    tag.save_to_path(&path, WriteOptions::default()).unwrap();
    let mut covers = CoverCache::new();
    let track = scan_track_with_covers(&path, None, &mut covers).unwrap();
    assert_eq!(track.cover.unwrap().dimensions(), (20, 10));

    let mut tag = Id3v2Tag::new();
    tag.insert_user_text("NOTE".into(), "Sidecar".into());
    tag.save_to_path(&path, WriteOptions::default()).unwrap();
    std::fs::write(temporary.path().join("cover.jpg"), b"invalid").unwrap();
    let sidecar = temporary.path().join("front.png");
    std::fs::write(&sidecar, png(25)).unwrap();
    let track = scan_track_with_covers(&path, None, &mut covers).unwrap();
    assert_eq!(track.cover_path, Some(sidecar));
    assert_eq!(track.cover.unwrap().dimensions(), (25, 10));
}

#[cfg(test)]
fn sidecar_fixture(images: &[(&str, u32)]) -> (tempfile::TempDir, Track) {
    let temporary = tempfile::tempdir().unwrap();
    let path = temporary.path().join("01.mp3");
    std::fs::copy("tests/fixtures/covered/01 - alpha.mp3", &path).unwrap();
    let mut tag = lofty::id3::v2::Id3v2Tag::new();
    tag.insert_user_text("NOTE".into(), "Sidecar".into());
    lofty::prelude::TagExt::save_to_path(&tag, &path, lofty::config::WriteOptions::default())
        .unwrap();
    for &(name, width) in images {
        // Other extensions get PNG bytes, which the decoder would accept.
        let format = image::ImageFormat::from_path(name)
            .ok()
            .filter(|format| [image::ImageFormat::Jpeg, image::ImageFormat::WebP].contains(format))
            .unwrap_or(image::ImageFormat::Png);
        image::DynamicImage::new_rgb8(width, 10)
            .save_with_format(temporary.path().join(name), format)
            .unwrap();
    }
    let track = scan_track_with_covers(&path, None, &mut CoverCache::new()).unwrap();
    (temporary, track)
}

#[test]
fn recognizes_common_sidecar_names_in_any_case() {
    for name in [
        "Front.jpg", "Cover.jpg", "cover.jpeg", "COVER.PNG", "Folder.jpg", "folder.png",
        "album.jpg", "Album.webp", "AlbumArtSmall.jpg", "AlbumArtLarge.jpg",
        "AlbumArt_{6D7A5B3C-0000-0000-0000-000000000000}_Large.jpg", "front.webp",
    ] {
        let (temporary, track) = sidecar_fixture(&[(name, 12)]);
        assert_eq!(track.cover_path, Some(temporary.path().join(name)), "{name}");
        assert_eq!(track.cover.unwrap().dimensions(), (12, 10), "{name}");
    }
}

#[test]
fn ignores_unrelated_images_and_formats() {
    for name in ["booklet.jpg", "back.png", "cover.gif", "cover.bmp", "scan.webp"] {
        let (_temporary, track) = sidecar_fixture(&[(name, 12)]);
        assert_eq!(track.cover_path, None, "{name}");
    }
}

#[test]
fn prefers_front_and_cover_over_folder_and_album_art() {
    let (temporary, track) =
        sidecar_fixture(&[("Folder.jpg", 400), ("AlbumArtLarge.jpg", 500), ("Cover.png", 30)]);
    assert_eq!(track.cover_path, Some(temporary.path().join("Cover.png")));

    let (temporary, track) = sidecar_fixture(&[("album.png", 400), ("Front.jpeg", 30)]);
    assert_eq!(track.cover_path, Some(temporary.path().join("Front.jpeg")));
}

#[test]
fn prefers_the_larger_sidecar_within_a_tier() {
    let (temporary, track) =
        sidecar_fixture(&[("AlbumArtSmall.jpg", 75), ("AlbumArtLarge.jpg", 300)]);
    assert_eq!(track.cover_path, Some(temporary.path().join("AlbumArtLarge.jpg")));

    let (temporary, track) = sidecar_fixture(&[("front.png", 40), ("Cover.jpg", 90)]);
    assert_eq!(track.cover_path, Some(temporary.path().join("Cover.jpg")));
}

#[test]
fn falls_back_past_an_undecodable_preferred_sidecar() {
    let (temporary, track) = sidecar_fixture(&[("folder.png", 20)]);
    std::fs::write(temporary.path().join("Cover.jpg"), b"invalid").unwrap();
    assert_eq!(track.cover_path, Some(temporary.path().join("folder.png")));
    let track =
        scan_track_with_covers(&temporary.path().join("01.mp3"), None, &mut CoverCache::new())
            .unwrap();
    assert_eq!(track.cover_path, Some(temporary.path().join("folder.png")));
}
