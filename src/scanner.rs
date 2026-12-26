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
            let tagged = probe
                .options(ParseOptions::new().read_properties(false))
                .read()
                .ok();
            let tag = tagged
                .as_ref()
                .and_then(|file| file.primary_tag().or_else(|| file.first_tag()))
                .cloned();
            (
                "Aac".into(),
                props.duration_secs,
                props.bitrate_kbps,
                props.sample_rate,
                props.channels,
                0,
                tag,
            )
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

        let (front, other): (Vec<_>, Vec<_>) = tag
            .pictures()
            .iter()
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
            track_gain_db: tag
                .get_string(&ItemKey::ReplayGainTrackGain)
                .and_then(parse_gain_db),
            track_peak: tag
                .get_string(&ItemKey::ReplayGainTrackPeak)
                .and_then(parse_peak),
            album_gain_db: tag
                .get_string(&ItemKey::ReplayGainAlbumGain)
                .and_then(parse_gain_db),
            album_peak: tag
                .get_string(&ItemKey::ReplayGainAlbumPeak)
                .and_then(parse_peak),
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
