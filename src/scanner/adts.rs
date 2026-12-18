use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

pub(super) struct Properties {
    pub(super) duration_secs: f64,
    pub(super) sample_rate: u32,
    pub(super) channels: u8,
    pub(super) bitrate_kbps: u32,
}

pub(super) fn read(path: &Path) -> io::Result<Properties> {
    const SAMPLE_RATES: [u32; 13] = [
        96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025,
        8_000, 7_350,
    ];
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid ADTS frame");
    let file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    let mut reader = BufReader::new(file);
    let mut prefix = [0; 10];
    reader.read_exact(&mut prefix)?;
    let start = if &prefix[..3] == b"ID3" {
        if prefix[6..10].iter().any(|byte| byte & 0x80 != 0) {
            return Err(invalid());
        }
        let size = prefix[6..10]
            .iter()
            .fold(0u64, |size, byte| (size << 7) | u64::from(*byte));
        10 + size
            + if prefix[3] == 4 && prefix[5] & 0x10 != 0 {
                10
            } else {
                0
            }
    } else {
        0
    };
    reader.seek(SeekFrom::Start(start))?;

    let mut offset = start;
    let mut audio_end = len;
    let mut samples = 0u32;
    let mut sample_rate = 0;
    let mut channels = 0;
    // Sample complete frames at their declared boundaries, never AAC payload sync bytes.
    for _ in 0..128 {
        let mut header = [0; 7];
        reader.read_exact(&mut header)?;
        if header[0] != 0xff || header[1] & 0xf6 != 0xf0 {
            return Err(invalid());
        }
        let rate = *SAMPLE_RATES
            .get(usize::from((header[2] >> 2) & 0x0f))
            .ok_or_else(invalid)?;
        let frame_len = (u64::from(header[3] & 3) << 11)
            | (u64::from(header[4]) << 3)
            | u64::from(header[5] >> 5);
        let header_len = if header[1] & 1 == 0 { 9 } else { 7 };
        if frame_len <= header_len || frame_len > len - offset {
            return Err(invalid());
        }
        if sample_rate != 0 && sample_rate != rate {
            return Err(invalid());
        }
        sample_rate = rate;
        channels = ((header[2] & 1) << 2) | (header[3] >> 6);
        if channels == 7 {
            channels = 8;
        }
        samples += 1024 * (u32::from(header[6] & 3) + 1);
        offset += frame_len;
        if offset == len {
            break;
        }
        reader.seek(SeekFrom::Start(offset))?;
        if len - offset == 128 {
            let mut tag = [0; 3];
            reader.read_exact(&mut tag)?;
            if &tag == b"TAG" {
                audio_end = offset;
                break;
            }
            reader.seek(SeekFrom::Start(offset))?;
        }
    }

    let probed_seconds = f64::from(samples) / f64::from(sample_rate);
    let bytes_per_second = (offset - start) as f64 / probed_seconds;
    let audio_len = audio_end - start;
    Ok(Properties {
        duration_secs: audio_len as f64 / bytes_per_second,
        sample_rate,
        channels,
        bitrate_kbps: (bytes_per_second * 0.008).round() as u32,
    })
}
