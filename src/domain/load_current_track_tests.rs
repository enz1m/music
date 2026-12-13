use super::*;
use std::path::PathBuf;

pub(super) fn track_with_duration(secs: f64) -> Track {
    Track {
        id: 0,
        path: PathBuf::from("/fixture/song.mp3"),
        title: "Fixture".into(),
        artist: "Fixture Artist".into(),
        album: "Fixture Album".into(),
        album_artist: "Fixture Artist".into(),
        track_no: 1,
        disc_no: 1,
        year: 2024,
        genre: "Test".into(),
        format: "MP3".into(),
        duration_secs: secs,
        bitrate_kbps: 320,
        sample_rate: 44100,
        channels: 2,
        bit_depth: 16,
        cover_path: None,
        cover: None,
        added_at: 0,
        play_count: 0,
        last_played_seq: 0,
        last_played_unix: 0,
        host_path: None,
        replay_gain: ReplayGain::default(),
    }
}
