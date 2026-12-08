/*!
Serialization/deserialization of romanizers for caching initialization state.
*/
use daachorse::CharwiseDoubleArrayAhoCorasick;

use crate::HepburnRomanizer;
#[cfg(feature = "std")]
use crate::{HepburnRomanizerBuilder, hepburn_romanizer_builder};

impl HepburnRomanizer {
    /// Header magic bytes for cache file validation.
    const CACHE_MAGIC: &'static [u8] = b"IBROMAJI";
    /// Cache format version.
    const CACHE_VERSION: u8 = 3;

    const FLAG_KANA: u8 = 1 << 0;
    const FLAG_KANJI: u8 = 1 << 1;
    const FLAG_WORD: u8 = 1 << 2;
    const FLAGS_MASK: u8 = Self::FLAG_KANA | Self::FLAG_KANJI | Self::FLAG_WORD;

    /// Header layout:
    /// - `[0..8]`: magic (`"IBROMAJI"`)
    /// - `[8]`: format version
    /// - `[9]`: flags bitmask (`kana | kanji << 1 | word << 2`)
    /// - `[10..18]`: little-endian `u64` payload length
    /// - `[18..26]`: little-endian `u64` checksum over version, flags, length, and payload
    const HEADER_LEN: usize = 8 + 1 + 1 + 8 + 8;

    fn pack_flags(kana: bool, kanji: bool, word: bool) -> u8 {
        (if kana { Self::FLAG_KANA } else { 0 })
            | (if kanji { Self::FLAG_KANJI } else { 0 })
            | (if word { Self::FLAG_WORD } else { 0 })
    }

    /// Fast, deterministic, zero-dependency 64-bit integrity checksum (8-byte chunks).
    fn compute_checksum(version: u8, flags: u8, payload_len: u64, payload: &[u8]) -> u64 {
        const PRIME: u64 = 0x9E37_79B1_85EB_CA87;
        const MIX: u64 = 0xC2B2_AE3D_27D4_EB4F;

        let mut h: u64 = 0xCBF2_9CE4_8422_2325;
        h = (h ^ ((version as u64) | ((flags as u64) << 8))).wrapping_mul(PRIME);
        h = (h ^ payload_len).wrapping_mul(PRIME);

        let mut chunks = payload.chunks_exact(8);
        for chunk in &mut chunks {
            let v = u64::from_le_bytes(chunk.try_into().unwrap());
            h = (h ^ v).wrapping_mul(PRIME);
            h = h.rotate_left(27).wrapping_mul(MIX);
        }

        let rem = chunks.remainder();
        if !rem.is_empty() {
            let mut tail = [0u8; 8];
            tail[..rem.len()].copy_from_slice(rem);
            let v = u64::from_le_bytes(tail);
            h = (h ^ v).wrapping_mul(PRIME);
            h = h.rotate_left(27).wrapping_mul(MIX);
        }

        h ^ (h >> 33)
    }

    /// Serialize the HepburnRomanizer to bytes for caching.
    ///
    /// The serialized data can be saved to disk and later deserialized using
    /// [`deserialize_from_slice`](Self::deserialize_from_slice) to avoid the expensive
    /// initialization cost.
    ///
    /// ## Example
    /// ```ignore
    /// use ib_romaji::HepburnRomanizer;
    /// use std::fs;
    ///
    /// let romanizer = HepburnRomanizer::default();
    /// let cache_data = romanizer.serialize_to_vec();
    /// fs::write("romanizer.cache", &cache_data).unwrap();
    /// ```
    pub fn serialize_to_vec(&self) -> Vec<u8> {
        // Serialize the Aho-Corasick automaton first to get its size
        let ac_bytes = self.ac.serialize();
        let flags = Self::pack_flags(self.kana, self.kanji, self.word);
        let payload_len = ac_bytes.len() as u64;
        let checksum = Self::compute_checksum(Self::CACHE_VERSION, flags, payload_len, &ac_bytes);

        let mut buf = Vec::with_capacity(Self::HEADER_LEN + ac_bytes.len());
        buf.extend_from_slice(Self::CACHE_MAGIC);
        buf.push(Self::CACHE_VERSION);
        buf.push(flags);
        buf.extend_from_slice(&payload_len.to_le_bytes());
        buf.extend_from_slice(&checksum.to_le_bytes());
        buf.extend(ac_bytes);
        buf
    }

    /// Deserialize a HepburnRomanizer from cached bytes.
    ///
    /// Returns `None` if the cache is invalid, truncated, corrupted, or has an incompatible version.
    ///
    /// ## Example
    /// ```ignore
    /// use ib_romaji::HepburnRomanizer;
    /// use std::fs;
    ///
    /// let cache_data = fs::read("romanizer.cache").unwrap();
    /// let romanizer = HepburnRomanizer::deserialize_from_slice(&cache_data)
    ///     .expect("Failed to deserialize cache");
    /// ```
    ///
    /// ## Safety
    /// This function validates the magic header, format version, flags, exact payload length,
    /// and 64-bit payload checksum before invoking `daachorse`'s unchecked deserialization.
    /// Truncated or corrupted input returns `None`.
    pub fn deserialize_from_slice(data: &[u8]) -> Option<Self> {
        if data.len() < Self::HEADER_LEN {
            return None;
        }

        if &data[0..8] != Self::CACHE_MAGIC {
            return None;
        }

        let version = data[8];
        if version != Self::CACHE_VERSION {
            return None;
        }

        let flags = data[9];
        if flags & !Self::FLAGS_MASK != 0 {
            return None;
        }

        let expected_len = u64::from_le_bytes(data[10..18].try_into().ok()?);
        let expected_checksum = u64::from_le_bytes(data[18..26].try_into().ok()?);

        let payload = &data[Self::HEADER_LEN..];
        if payload.len() as u64 != expected_len {
            return None;
        }

        if Self::compute_checksum(version, flags, expected_len, payload) != expected_checksum {
            return None;
        }

        let kana = (flags & Self::FLAG_KANA) != 0;
        let kanji = (flags & Self::FLAG_KANJI) != 0;
        let word = (flags & Self::FLAG_WORD) != 0;

        // SAFETY: Magic, version, flags, exact payload length, and 64-bit checksum over
        // the entire payload have all been validated above, ensuring this slice matches
        // data produced by `serialize_to_vec`.
        let (ac, remaining) =
            unsafe { CharwiseDoubleArrayAhoCorasick::deserialize_unchecked(payload) };
        if !remaining.is_empty() {
            return None;
        }

        Some(Self {
            ac,
            kana,
            kanji,
            word,
        })
    }
}

#[cfg(feature = "std")]
impl HepburnRomanizer {
    /// Load a HepburnRomanizer from a cache file.
    ///
    /// Returns `None` if the file doesn't exist, is unreadable, or contains invalid cache data.
    ///
    /// ## Example
    /// ```ignore
    /// use ib_romaji::HepburnRomanizer;
    /// use std::path::Path;
    ///
    /// if let Some(romanizer) = HepburnRomanizer::from_cache("romanizer.cache") {
    ///     // Use cached romanizer
    /// }
    /// ```
    pub fn from_cache<P: AsRef<std::path::Path>>(path: P) -> Option<Self> {
        let data = std::fs::read(path).ok()?;
        Self::deserialize_from_slice(&data)
    }

    /// Save the HepburnRomanizer to a cache file atomically.
    ///
    /// Writes to a unique temporary file in the same directory and renames it into place
    /// so concurrent readers never observe a partially written cache file.
    ///
    /// Returns `Ok(())` if successful, or an IO error if the file couldn't be written.
    ///
    /// ## Example
    /// ```ignore
    /// use ib_romaji::HepburnRomanizer;
    ///
    /// let romanizer = HepburnRomanizer::default();
    /// romanizer.to_cache("romanizer.cache").unwrap();
    /// ```
    pub fn to_cache<P: AsRef<std::path::Path>>(&self, path: P) -> std::io::Result<()> {
        use std::ffi::OsString;
        use std::fs::{self, OpenOptions};
        use std::io::{ErrorKind, Write};
        use std::sync::atomic::{AtomicU64, Ordering};

        static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

        let path = path.as_ref();
        let data = self.serialize_to_vec();

        let parent = match path.parent() {
            Some(p) if !p.as_os_str().is_empty() => {
                fs::create_dir_all(p)?;
                p
            }
            _ => std::path::Path::new("."),
        };

        let file_name = path
            .file_name()
            .ok_or_else(|| std::io::Error::new(ErrorKind::InvalidInput, "invalid cache path"))?;
        let pid = std::process::id();

        let (mut file, tmp_path) = loop {
            let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let mut tmp_name = OsString::from(".");
            tmp_name.push(file_name);
            tmp_name.push(format!(".tmp.{pid}.{seq}"));
            let tmp_path = parent.join(tmp_name);

            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp_path)
            {
                Ok(file) => break (file, tmp_path),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        };

        if let Err(e) = file.write_all(&data) {
            drop(file);
            let _ = fs::remove_file(&tmp_path);
            return Err(e);
        }

        // Close before renaming (required on Windows)
        drop(file);

        if let Err(e) = fs::rename(&tmp_path, path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(e);
        }

        Ok(())
    }
}

/// Extension trait for `HepburnRomanizerBuilder` to support cached builds.
#[cfg(feature = "std")]
impl<S: hepburn_romanizer_builder::State> HepburnRomanizerBuilder<S>
where
    S::Kana: hepburn_romanizer_builder::IsSet,
    S::Kanji: hepburn_romanizer_builder::IsSet,
    S::Word: hepburn_romanizer_builder::IsSet,
{
    /// Build a HepburnRomanizer with caching support.
    ///
    /// This method attempts to load from the cache file first. If the cache is invalid,
    /// corrupted, has mismatched options (`kana`/`kanji`/`word`), or doesn't exist,
    /// it builds the romanizer from scratch and saves it to the cache.
    ///
    /// This is an alternative to `build()` that adds caching. Use it when initialization
    /// time is a concern.
    ///
    /// ## Example
    /// ```ignore
    /// use ib_romaji::HepburnRomanizer;
    ///
    /// let romanizer = HepburnRomanizer::builder()
    ///     .kana(true)
    ///     .kanji(true)
    ///     .word(true)
    ///     .build_cached("romanizer.cache");
    /// ```
    pub fn build_cached<P: AsRef<std::path::Path>>(self, cache_path: P) -> HepburnRomanizer {
        let kana = self.get_kana().copied().unwrap_or(false);
        let kanji = self.get_kanji().copied().unwrap_or(false);
        let word = self.get_word().copied().unwrap_or(false);

        if let Some(romanizer) = HepburnRomanizer::from_cache(&cache_path) {
            if romanizer.kana == kana && romanizer.kanji == kanji && romanizer.word == word {
                return romanizer;
            }
        }

        let romanizer = self.build();
        let _ = romanizer.to_cache(&cache_path);
        romanizer
    }
}

#[cfg(all(test, feature = "std"))]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    fn temp_cache_dir(name: &str) -> PathBuf {
        static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);
        let seq = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "ib_romaji_cache_test_{name}_{}_{seq}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn roundtrip_serialize_deserialize() {
        let r = HepburnRomanizer::builder()
            .kana(true)
            .kanji(true)
            .word(false)
            .build();
        let bytes = r.serialize_to_vec();
        let restored = HepburnRomanizer::deserialize_from_slice(&bytes).expect("valid cache");

        assert!(restored.kana);
        assert!(restored.kanji);
        assert!(!restored.word);
        assert_eq!(restored.romanize_vec("ジョジョ"), r.romanize_vec("ジョジョ"));
        assert_eq!(restored.romanize_vec("日は"), r.romanize_vec("日は"));
    }

    #[test]
    fn reject_invalid_header_truncated_and_corrupted_payload() {
        let r = HepburnRomanizer::builder()
            .kana(true)
            .kanji(false)
            .word(false)
            .build();
        let valid = r.serialize_to_vec();
        assert!(valid.len() > HepburnRomanizer::HEADER_LEN + 16);

        // Wrong magic
        let mut bad_magic = valid.clone();
        bad_magic[0] = b'X';
        assert!(HepburnRomanizer::deserialize_from_slice(&bad_magic).is_none());

        // Incompatible version (e.g. v2)
        let mut old_ver = valid.clone();
        old_ver[8] = 2;
        assert!(HepburnRomanizer::deserialize_from_slice(&old_ver).is_none());

        // Unknown reserved flag bits
        let mut bad_flags = valid.clone();
        bad_flags[9] |= 0x80;
        assert!(HepburnRomanizer::deserialize_from_slice(&bad_flags).is_none());

        // Truncated at various points (must return None, never panic/UB)
        for cut in [
            0,
            8,
            10,
            HepburnRomanizer::HEADER_LEN - 1,
            HepburnRomanizer::HEADER_LEN,
            HepburnRomanizer::HEADER_LEN + 8,
            valid.len() / 2,
            valid.len() - 1,
        ] {
            assert!(
                HepburnRomanizer::deserialize_from_slice(&valid[..cut]).is_none(),
                "expected None for truncated cache of len {cut}"
            );
        }

        // Trailing garbage
        let mut trailing = valid.clone();
        trailing.push(0);
        assert!(HepburnRomanizer::deserialize_from_slice(&trailing).is_none());

        // Single-bit flip in payload
        let mut corrupted = valid.clone();
        let mid = HepburnRomanizer::HEADER_LEN + (valid.len() - HepburnRomanizer::HEADER_LEN) / 2;
        corrupted[mid] ^= 0x01;
        assert!(HepburnRomanizer::deserialize_from_slice(&corrupted).is_none());
    }

    #[test]
    fn build_cached_validates_kana_kanji_and_word_flags() {
        let dir = temp_cache_dir("flags");
        let cache_path = dir.join("romanizer.cache");

        // 1. Build with kana=true, kanji=true, word=false
        let r1 = HepburnRomanizer::builder()
            .kana(true)
            .kanji(true)
            .word(false)
            .build_cached(&cache_path);
        assert_eq!(r1.romanize_kana("は"), Some((3, "ha")));
        assert!(!r1.romanize_vec("日は").is_empty());
        assert!(!r1.romanize_vec("今日").contains(&(6, "kyou")));

        // 2. Request word=true on same path -> must rebuild, not reuse r1
        let r2 = HepburnRomanizer::builder()
            .kana(true)
            .kanji(true)
            .word(true)
            .build_cached(&cache_path);
        assert!(r2.romanize_vec("今日").contains(&(6, "kyou")));

        // 3. Request kana=false, word=true on same path -> must rebuild, not reuse r2
        let r3 = HepburnRomanizer::builder()
            .kana(false)
            .kanji(true)
            .word(true)
            .build_cached(&cache_path);
        assert_eq!(r3.romanize_kana("は"), None);
        assert!(!r3.romanize_vec("日は").is_empty());

        // 4. Request kana=true, kanji=false, word=false on same path -> must rebuild
        let r4 = HepburnRomanizer::builder()
            .kana(true)
            .kanji(false)
            .word(false)
            .build_cached(&cache_path);
        assert_eq!(r4.romanize_kana("は"), Some((3, "ha")));
        assert!(r4.romanize_vec("日は").is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn concurrent_cache_read_write_is_safe() {
        let dir = temp_cache_dir("concurrent");
        let cache_path = Arc::new(dir.join("romanizer.cache"));
        let base = Arc::new(
            HepburnRomanizer::builder()
                .kana(true)
                .kanji(true)
                .word(false)
                .build(),
        );

        let handles: Vec<_> = (0..8)
            .map(|id| {
                let path = Arc::clone(&cache_path);
                let romanizer = Arc::clone(&base);
                std::thread::spawn(move || {
                    for i in 0..20 {
                        if (id + i) % 2 == 0 {
                            let _ = romanizer.to_cache(&*path);
                        } else if let Some(loaded) = HepburnRomanizer::from_cache(&*path) {
                            assert_eq!(loaded.romanize_kana("ジョジョ"), Some((6, "jo")));
                        }
                    }
                })
            })
            .collect();

        for h in handles {
            h.join().unwrap();
        }

        // Final cache file must be valid and no temporary files should remain
        let final_r = HepburnRomanizer::from_cache(&*cache_path).expect("final cache valid");
        assert_eq!(final_r.romanize_kana("ジョジョ"), Some((6, "jo")));

        let entries: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(entries, vec![std::ffi::OsStr::new("romanizer.cache")]);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
