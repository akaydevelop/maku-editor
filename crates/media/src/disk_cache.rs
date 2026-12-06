//! Persistent, size-bounded disk cache for media container indexes (`.fcidx`) and audio waveform
//! peaks (`.fcpeaks`).
//!
//! - Lives inside the user's configured Media Cache folder (`<cache>/Indexes`, `<cache>/Waveforms`).
//! - Enforces a user-configured byte limit (`max_bytes`): once usage approaches the limit
//!   ([`HIGH_WATER_PCT`] = 85%), the oldest-used entries are evicted down to [`LOW_WATER_PCT`] = 70%
//!   so the cache stays comfortably below its ceiling without thrashing on every write.
//! - Uses atomic `.part` → rename writes so interrupted runs never leave corrupt cache files.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::reader::ByteReader;

/// Start evicting oldest files once total cache size reaches this percentage of `max_bytes`.
pub const HIGH_WATER_PCT: u64 = 85;
/// Evict oldest files down to this percentage of `max_bytes` once the high-water mark is crossed.
pub const LOW_WATER_PCT: u64 = 70;
/// Refuse to store any single cache file larger than this percentage of `max_bytes`.
pub const MAX_SINGLE_ENTRY_PCT: u64 = 50;

/// Bytes hashed at each end of a file for [`reader_fingerprint`] / [`file_fingerprint`].
const FINGERPRINT_SPAN: usize = 64 * 1024;
/// Minimum age before a cache hit refreshes the file's mtime (avoids touching disk on rapid hits).
const TOUCH_INTERVAL: Duration = Duration::from_secs(3600);

#[derive(Clone, Debug, Default)]
struct Config {
    dir: Option<PathBuf>,
    max_bytes: u64,
}

#[derive(Default)]
struct WriteAccounting {
    root: Option<PathBuf>,
    used_bytes: u64,
    writes_since_scan: u32,
}

static CONFIG: LazyLock<RwLock<Config>> = LazyLock::new(|| RwLock::new(Config::default()));
static WRITE_LOCK: LazyLock<Mutex<WriteAccounting>> = LazyLock::new(|| Mutex::new(WriteAccounting::default()));
static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Configure the process-wide media disk cache directory and byte limit.
pub fn configure(dir: Option<PathBuf>, max_bytes: u64) {
    let mut cfg = CONFIG.write().unwrap_or_else(PoisonError::into_inner);
    if cfg.dir != dir {
        let mut acct = WRITE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        acct.root = None;
        acct.used_bytes = 0;
        acct.writes_since_scan = 0;
    }
    cfg.dir = dir;
    cfg.max_bytes = max_bytes;
}

/// Current `(directory, max_bytes)` configuration.
pub fn config() -> (Option<PathBuf>, u64) {
    let cfg = CONFIG.read().unwrap_or_else(PoisonError::into_inner);
    (cfg.dir.clone(), cfg.max_bytes)
}

/// Current `(used_bytes, file_count, max_bytes)` across the configured cache directory.
pub fn stats() -> (u64, usize, u64) {
    let (dir, max_bytes) = config();
    let Some(dir) = dir else { return (0, 0, max_bytes) };
    let files = collect_files(&dir);
    let used: u64 = files.iter().map(|(_, len, _)| *len).fold(0u64, u64::saturating_add);
    (used, files.len(), max_bytes)
}

/// Fast 64-bit content fingerprint from `size`, `head` and `tail` bytes.
fn hash_ends(size: u64, head: &[u8], tail: &[u8]) -> u64 {
    let mut h: u64 = 0x243f_6a88_85a3_08d3 ^ size.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    let mut mix = |w: u64| {
        h = (h ^ w).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        h ^= h >> 29;
    };
    for part in [head, tail] {
        let (chunks, rem) = part.as_chunks::<8>();
        for c in chunks {
            mix(u64::from_le_bytes(*c));
        }
        let mut last = [0u8; 8];
        last[..rem.len()].copy_from_slice(rem);
        mix(u64::from_le_bytes(last) ^ ((rem.len() as u64) << 56));
        mix(part.len() as u64);
    }
    h
}

/// Fast 64-bit fingerprint of a [`ByteReader`] (reads at most 128 KiB total).
pub fn reader_fingerprint(r: &dyn ByteReader) -> Option<u64> {
    let len = r.len();
    if len == 0 {
        return Some(hash_ends(0, &[], &[]));
    }
    let head_len = (len as usize).min(FINGERPRINT_SPAN);
    let mut head = vec![0u8; head_len];
    r.read_at(0, &mut head).ok()?;
    let tail = if len > (FINGERPRINT_SPAN as u64) * 2 {
        let mut buf = vec![0u8; FINGERPRINT_SPAN];
        r.read_at(len - FINGERPRINT_SPAN as u64, &mut buf).ok()?;
        buf
    } else if len > head_len as u64 {
        let rem = (len - head_len as u64) as usize;
        let mut buf = vec![0u8; rem];
        r.read_at(head_len as u64, &mut buf).ok()?;
        buf
    } else {
        Vec::new()
    };
    Some(hash_ends(len, &head, &tail))
}

/// Fast `(file_size, fingerprint)` for a file on disk (reads at most 128 KiB total).
pub fn file_fingerprint(path: &Path) -> Option<(u64, u64)> {
    let mut f = std::fs::File::open(path).ok()?;
    let meta = f.metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    let len = meta.len();
    let head_len = (len as usize).min(FINGERPRINT_SPAN);
    let mut head = vec![0u8; head_len];
    f.read_exact(&mut head).ok()?;
    let tail = if len > (FINGERPRINT_SPAN as u64) * 2 {
        f.seek(SeekFrom::Start(len - FINGERPRINT_SPAN as u64)).ok()?;
        let mut buf = vec![0u8; FINGERPRINT_SPAN];
        f.read_exact(&mut buf).ok()?;
        buf
    } else if len > head_len as u64 {
        let rem = (len - head_len as u64) as usize;
        let mut buf = vec![0u8; rem];
        f.read_exact(&mut buf).ok()?;
        buf
    } else {
        Vec::new()
    };
    Some((len, hash_ends(len, &head, &tail)))
}

/// High-water byte threshold where proactive cleanup begins.
pub fn high_water_bytes(max_bytes: u64) -> u64 {
    ((u128::from(max_bytes) * u128::from(HIGH_WATER_PCT)) / 100) as u64
}

/// Low-water byte target that cleanup trims down to once triggered.
pub fn low_water_bytes(max_bytes: u64) -> u64 {
    ((u128::from(max_bytes) * u128::from(LOW_WATER_PCT)) / 100) as u64
}

fn sanitize_key(key: &str) -> Option<String> {
    if key.is_empty() || key.len() > 160 {
        return None;
    }
    if key.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')) && !key.contains("..") { Some(key.to_string()) } else { None }
}

fn real_dir(dir: &Path) -> bool {
    std::fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_dir())
}

fn collect_files(dir: &Path) -> Vec<(PathBuf, u64, SystemTime)> {
    let mut out = Vec::new();
    if !real_dir(dir) {
        return out;
    }
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for entry in rd.flatten() {
            let Ok(ft) = entry.file_type() else { continue };
            let p = entry.path();
            if ft.is_dir() {
                stack.push(p);
            } else if ft.is_file()
                && let Ok(md) = entry.metadata()
            {
                out.push((p, md.len(), md.modified().unwrap_or(UNIX_EPOCH)));
            }
        }
    }
    out
}

/// Read an entry from the configured cache directory, refreshing its LRU mtime when stale.
pub fn read_entry(subdir: &str, key: &str) -> Option<Vec<u8>> {
    let (dir, max_bytes) = config();
    if max_bytes == 0 {
        return None;
    }
    read_from(&dir?, subdir, key)
}

/// Read an entry from a specific cache root directory.
pub fn read_from(root: &Path, subdir: &str, key: &str) -> Option<Vec<u8>> {
    let key = sanitize_key(key)?;
    if !real_dir(root) {
        return None;
    }
    let path = root.join(subdir).join(key);
    let data = std::fs::read(&path).ok()?;
    let now = SystemTime::now();
    if let Ok(md) = std::fs::metadata(&path)
        && let Ok(mtime) = md.modified()
        && now.duration_since(mtime).is_ok_and(|age| age >= TOUCH_INTERVAL)
        && let Ok(f) = std::fs::File::options().write(true).open(&path)
    {
        let _ = f.set_modified(now);
    }
    Some(data)
}

/// Write an entry to the configured cache directory, evicting oldest entries when approaching the
/// configured byte limit.
pub fn write_entry(subdir: &str, key: &str, data: &[u8]) -> bool {
    let (dir, max_bytes) = config();
    let Some(dir) = dir else { return false };
    write_to(&dir, max_bytes, subdir, key, data)
}

/// Write an entry into `root/subdir/key`, enforcing `max_bytes` with 85% high-water → 70% low-water
/// LRU eviction.
pub fn write_to(root: &Path, max_bytes: u64, subdir: &str, key: &str, data: &[u8]) -> bool {
    let Some(key) = sanitize_key(key) else { return false };
    let incoming = data.len() as u64;
    if max_bytes == 0 || incoming == 0 {
        return false;
    }
    let max_single = ((u128::from(max_bytes) * u128::from(MAX_SINGLE_ENTRY_PCT)) / 100) as u64;
    if incoming > max_single.max(1) {
        return false;
    }
    let mut acct = WRITE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    if !root.exists() && std::fs::create_dir_all(root).is_err() {
        return false;
    }
    if !real_dir(root) {
        return false;
    }
    let sub = root.join(subdir);
    if std::fs::create_dir_all(&sub).is_err() || !real_dir(&sub) {
        return false;
    }
    let dest = sub.join(&key);
    let old_len = std::fs::metadata(&dest).map(|m| m.len()).unwrap_or(0);
    let needs_seed = acct.root.as_deref() != Some(root) || acct.writes_since_scan >= 64;
    if needs_seed {
        let files = collect_files(root);
        acct.root = Some(root.to_path_buf());
        acct.used_bytes = files.iter().map(|(_, len, _)| *len).fold(0u64, u64::saturating_add);
        acct.writes_since_scan = 0;
    }
    let projected = acct.used_bytes.saturating_sub(old_len).saturating_add(incoming);
    if projected >= high_water_bytes(max_bytes) {
        let (_, removed) = evict_near_limit(root, max_bytes, incoming, Some(&dest));
        acct.used_bytes = acct.used_bytes.saturating_sub(removed);
        acct.writes_since_scan = 0;
    }
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = sub.join(format!("{key}.{}.{seq}.part", std::process::id()));
    if std::fs::write(&tmp, data).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return false;
    }
    if std::fs::rename(&tmp, &dest).is_err() {
        // On Windows rename can fail if destination exists and is open; replace cleanly.
        let _ = std::fs::remove_file(&dest);
        if std::fs::rename(&tmp, &dest).is_err() {
            let _ = std::fs::remove_file(&tmp);
            return false;
        }
    }
    acct.used_bytes = acct.used_bytes.saturating_sub(old_len).saturating_add(incoming);
    acct.writes_since_scan = acct.writes_since_scan.saturating_add(1);
    true
}

/// When `current_bytes + incoming_bytes` reaches [`HIGH_WATER_PCT`] of `max_bytes`, remove the
/// oldest files in `root` (skipping anything under `keep`) until usage is at or below
/// [`LOW_WATER_PCT`] of `max_bytes`. Returns `(files_removed, bytes_removed)`.
pub fn evict_near_limit(root: &Path, max_bytes: u64, incoming_bytes: u64, keep: Option<&Path>) -> (usize, u64) {
    if !real_dir(root) {
        return (0, 0);
    }
    let mut files = collect_files(root);
    let existing_total: u64 = files.iter().map(|(_, len, _)| *len).fold(0u64, u64::saturating_add);
    let high = high_water_bytes(max_bytes);
    if max_bytes > 0 && existing_total.saturating_add(incoming_bytes) < high {
        return (0, 0);
    }
    let target = if max_bytes == 0 { 0 } else { low_water_bytes(max_bytes) };
    files.sort_by_key(|(_, _, mtime)| *mtime);
    let mut total = existing_total.saturating_add(incoming_bytes);
    let mut removed_files = 0usize;
    let mut removed_bytes = 0u64;
    for (path, len, _) in files {
        if total <= target {
            break;
        }
        if keep.is_some_and(|k| path == k || path.starts_with(k)) {
            continue;
        }
        if std::fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(len);
            removed_files = removed_files.saturating_add(1);
            removed_bytes = removed_bytes.saturating_add(len);
        }
    }
    (removed_files, removed_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fc-disk-cache-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn round_trip_and_near_limit_lru_cleanup() {
        let root = tmp("lru");
        // 10 KB budget -> high-water 8.5 KB, low-water 7 KB, max single entry 5 KB.
        let max_bytes = 10_000;
        let payload = vec![42u8; 2_000];
        let old_time = UNIX_EPOCH + Duration::from_secs(1_700_000_000);

        for (i, name) in ["a.fcidx", "b.fcidx", "c.fcidx", "d.fcidx"].iter().enumerate() {
            assert!(write_to(&root, max_bytes, "Indexes", name, &payload));
            let p = root.join("Indexes").join(name);
            let f = std::fs::File::options().write(true).open(&p).unwrap();
            f.set_modified(old_time + Duration::from_secs((i as u64) * 60)).unwrap();
        }
        // Currently 8,000 bytes (< 8,500 high-water): all 4 entries stay.
        assert!(read_from(&root, "Indexes", "a.fcidx").is_some());
        // Reading a.fcidx refreshed its mtime to now, so b.fcidx is now the oldest!

        // Writing e.fcidx (2,000 bytes) pushes projected total to 10,000 >= 8,500 high-water,
        // so cleanup evicts oldest files down to <= 7,000 bytes (evicting b and c, keeping a, d, e).
        assert!(write_to(&root, max_bytes, "Indexes", "e.fcidx", &payload));
        assert!(read_from(&root, "Indexes", "a.fcidx").is_some(), "recently read entry must stay");
        assert!(read_from(&root, "Indexes", "d.fcidx").is_some(), "newer entry must stay");
        assert!(read_from(&root, "Indexes", "e.fcidx").is_some(), "new entry must be written");
        assert!(read_from(&root, "Indexes", "b.fcidx").is_none(), "oldest untouched entry must be evicted");

        let remaining: u64 = collect_files(&root).iter().map(|(_, l, _)| *l).sum();
        assert!(remaining <= low_water_bytes(max_bytes), "cache trimmed to low-water target: {remaining}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn oversized_entry_is_rejected_without_evicting_existing_cache() {
        let root = tmp("oversized");
        let max_bytes = 10_000;
        assert!(write_to(&root, max_bytes, "Indexes", "small.fcidx", &vec![1u8; 2_000]));
        assert!(!write_to(&root, max_bytes, "Indexes", "huge.fcidx", &vec![2u8; 6_000]));
        assert!(read_from(&root, "Indexes", "small.fcidx").is_some());
        let _ = std::fs::remove_dir_all(&root);
    }
}
