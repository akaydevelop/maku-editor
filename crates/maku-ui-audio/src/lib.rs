//! Waveform peak storage and timeline audio controls.

mod fader;
mod lines;
pub mod timeline_volume;

pub use fader::{FADER_RANGE, FADER_SCALE};
pub use lines::{LineData, sampled};

pub const MAX_PEAKS: usize = 1 << 24;
/// On-disk header magic for cached `.fcpeaks` waveform files.
const PEAKS_CACHE_MAGIC: &[u8; 8] = b"FCPEAK01";

pub fn encode_peaks(peaks: &[(f32, f32)]) -> Vec<u8> {
    let mut out = Vec::with_capacity(16 + peaks.len() * 8);
    out.extend_from_slice(PEAKS_CACHE_MAGIC);
    out.extend_from_slice(&(peaks.len() as u64).to_le_bytes());
    for &(lo, hi) in peaks {
        out.extend_from_slice(&lo.to_le_bytes());
        out.extend_from_slice(&hi.to_le_bytes());
    }
    out
}

pub fn decode_peaks(data: &[u8]) -> Option<Vec<(f32, f32)>> {
    if data.len() < 16 || data.get(..8) != Some(PEAKS_CACHE_MAGIC.as_slice()) {
        return None;
    }
    let count_bytes: [u8; 8] = data.get(8..16)?.try_into().ok()?;
    let count = usize::try_from(u64::from_le_bytes(count_bytes)).ok()?;
    if count > MAX_PEAKS || 16usize.checked_add(count.checked_mul(8)?) != Some(data.len()) {
        return None;
    }
    decode_pairs(&data[16..])
}

fn decode_pairs(data: &[u8]) -> Option<Vec<(f32, f32)>> {
    let mut out = Vec::with_capacity(data.len() / 8);
    for chunk in data.as_chunks::<8>().0 {
        let lo = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        let hi = f32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
        if !lo.is_finite() || !hi.is_finite() {
            return None;
        }
        out.push((lo, hi));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn waveform_peak_cache_round_trips_and_rejects_corrupt_data() {
        let sample = vec![(-0.75, 0.8), (-0.1, 0.2), (0.0, 0.0)];
        let bytes = encode_peaks(&sample);
        assert_eq!(decode_peaks(&bytes), Some(sample));
        assert!(decode_peaks(&bytes[..bytes.len() - 1]).is_none());
        let mut bad_magic = bytes.clone();
        bad_magic[0] = b'X';
        assert!(decode_peaks(&bad_magic).is_none());
    }
}

/// Keep an open handle to the exact cache generation, even across eviction or relink.
/// All seek/read work runs on the host job queue.
pub struct Pages {
    file: std::sync::Mutex<std::fs::File>,
    pub len: usize,
}

impl Pages {
    pub fn open(path: &std::path::Path, expected: usize) -> Option<Self> {
        use std::io::Read;
        if !(262144..=MAX_PEAKS).contains(&expected) {
            return None;
        }
        let mut file = std::fs::File::open(path).ok()?;
        let mut header = [0u8; 16];
        file.read_exact(&mut header).ok()?;
        if &header[..8] != PEAKS_CACHE_MAGIC || header[8..] != (expected as u64).to_le_bytes() || file.metadata().ok()?.len() != (16 + expected * 8) as u64 {
            return None;
        }
        Some(Self { file: std::sync::Mutex::new(file), len: expected })
    }

    pub fn read(&self, start: usize, end: usize) -> Option<Vec<(f32, f32)>> {
        use std::io::{Read, Seek, SeekFrom};
        if start >= end || end > self.len {
            return None;
        }
        let mut bytes = vec![0; (end - start) * 8];
        let mut file = self.file.lock().ok()?;
        file.seek(SeekFrom::Start((16 + start * 8) as u64)).ok()?;
        file.read_exact(&mut bytes).ok()?;
        drop(file);
        decode_pairs(&bytes)
    }
}

#[cfg(test)]
mod paging {
    use super::*;
    #[test]
    fn range_reads_preserve_sample_offsets_and_reject_truncation() {
        let path = std::env::temp_dir().join(format!("maku-peaks-{}.tmp", std::process::id()));
        let mut data = vec![(0., 0.); 262144];
        data[65536] = (-0.25, 0.75);
        std::fs::write(&path, encode_peaks(&data)).unwrap();
        let pages = Pages::open(&path, data.len()).unwrap();
        assert_eq!(pages.read(65535, 65538).unwrap(), data[65535..65538]);
        assert!(pages.read(0, data.len() + 1).is_none());
        drop(pages);
        std::fs::write(&path, b"FCPEAK01").unwrap();
        assert!(Pages::open(&path, data.len()).is_none());
        std::fs::remove_file(path).unwrap();
    }
}
