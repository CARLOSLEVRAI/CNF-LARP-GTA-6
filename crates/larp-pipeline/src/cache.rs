use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result};

use crate::Converter;

/// Identifies one conversion result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CacheKey(blake3::Hash);

impl CacheKey {
    pub fn new(converter: &dyn Converter, input: &[u8]) -> Self {
        Self::from_slices(converter.id(), converter.version(), &[input])
    }

    /// Computes a cache key over multiple input slices without concatenating them.
    pub fn from_slices(id: &str, version: u32, inputs: &[&[u8]]) -> Self {
        let mut h = blake3::Hasher::new();
        h.update(id.as_bytes());
        h.update(&[0]);
        h.update(&version.to_le_bytes());
        for slice in inputs {
            h.update(slice);
        }
        CacheKey(h.finalize())
    }

    pub fn to_hex(&self) -> String {
        self.0.to_hex().to_string()
    }

    /// The 0..=255 bucket index corresponding to the first two hex digits.
    fn shard(&self) -> usize {
        usize::from(self.0.as_bytes()[0])
    }
}

/// Content-addressed store under the user's cache directory.
#[derive(Debug, Clone)]
pub struct Cache {
    root: PathBuf,
    dirs_created: Arc<[AtomicBool; 256]>,
}

impl Cache {
    /// Opens (creating) a cache at `root`. Refuses locations inside the repo.
    pub fn open(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        larp_core::ensure_outside_repo(&root)?;
        std::fs::create_dir_all(&root).with_context(|| format!("creating {}", root.display()))?;
        Ok(Cache {
            root,
            dirs_created: Arc::new([const { AtomicBool::new(false) }; 256]),
        })
    }

    pub fn path_for(&self, key: &CacheKey) -> PathBuf {
        let hex = key.to_hex();
        self.root.join(&hex[..2]).join(&hex[2..])
    }

    /// Reads the cached bytes for `key` directly without a separate `stat`.
    pub fn read(&self, key: &CacheKey) -> std::io::Result<Vec<u8>> {
        std::fs::read(self.path_for(key))
    }

    /// Atomically writes `output` into the cache under `key`.
    pub fn put(&self, key: &CacheKey, output: &[u8]) -> Result<PathBuf> {
        let _zone = larp_tracy::zone!("cache: write");
        let path = self.path_for(key);
        let dir = path.parent().expect("hashed path has a parent");
        let shard = key.shard();
        if !self.dirs_created[shard].load(Ordering::Relaxed) {
            std::fs::create_dir_all(dir)?;
            self.dirs_created[shard].store(true, Ordering::Relaxed);
        }
        // Write-then-rename so readers never see partial output.
        let tmp = tempfile_in(dir);
        let open_tmp = || {
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp)
        };
        let mut file = match open_tmp() {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                std::fs::create_dir_all(dir)?;
                open_tmp()?
            }
            Err(e) => return Err(e.into()),
        };
        let written = file.write_all(output);
        drop(file);
        match written {
            Ok(()) => match std::fs::rename(&tmp, &path) {
                Ok(()) => Ok(path),
                Err(e) => {
                    let _ = std::fs::remove_file(&tmp);
                    // Content-addressed cache: if a concurrent writer published the
                    // same key first, Windows rename can fail with PermissionDenied
                    // or AlreadyExists while the target is already complete on disk.
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::PermissionDenied
                    ) && path.is_file()
                    {
                        Ok(path)
                    } else {
                        Err(e.into())
                    }
                }
            },
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                Err(e.into())
            }
        }
    }

    /// Returns the cached output for `input`, converting it first if needed.
    pub fn get_or_convert(&self, converter: &dyn Converter, input: &[u8]) -> Result<PathBuf> {
        let looking = larp_tracy::zone!("cache: look up");
        let key = CacheKey::new(converter, input);
        let path = self.path_for(&key);
        let found = path.is_file();
        drop(looking);
        if found {
            tracing::trace!(converter = converter.id(), key = %key.to_hex(), "cache: hit");
            return Ok(path);
        }
        let output = converter
            .convert(input)
            .with_context(|| format!("converter {} v{}", converter.id(), converter.version()))?;
        self.put(&key, &output)
    }
}

fn tempfile_in(dir: &Path) -> PathBuf {
    use std::sync::atomic::AtomicU64;
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    dir.join(format!(".tmp-{}-{n}", std::process::id()))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dummy;
    impl Converter for Dummy {
        fn id(&self) -> &'static str {
            "test.dummy"
        }
        fn version(&self) -> u32 {
            2
        }
        fn convert(&self, input: &[u8]) -> Result<Vec<u8>> {
            Ok(input.to_vec())
        }
    }

    #[test]
    fn from_slices_matches_concatenated_key() {
        let a = b"build-hash-bytes";
        let b = &[1u8];
        let c = b"shader-container-payload";
        let joined = [a.as_slice(), b.as_slice(), c.as_slice()].concat();
        assert_eq!(
            CacheKey::new(&Dummy, &joined),
            CacheKey::from_slices("test.dummy", 2, &[a, b, c])
        );
    }

    #[test]
    fn concurrent_puts_on_same_and_distinct_keys_succeed_atomically() {
        struct TempDir(PathBuf);
        impl Drop for TempDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = TempDir(
            std::env::temp_dir().join(format!("larp-cache-stress-{}-{nonce}", std::process::id())),
        );
        let cache = Cache::open(&dir.0).unwrap();
        let keys: Arc<Vec<(CacheKey, Vec<u8>)>> = Arc::new(
            (0u32..16)
                .map(|i| {
                    let payload = format!("dxil-output-{i:04}-{}", "z".repeat(512)).into_bytes();
                    let key = CacheKey::new(&Dummy, &payload);
                    (key, payload)
                })
                .collect(),
        );

        let barrier = Arc::new(std::sync::Barrier::new(8));
        let handles: Vec<_> = (0..8)
            .map(|tid| {
                let cache = cache.clone();
                let keys = Arc::clone(&keys);
                let barrier = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    barrier.wait();
                    for round in 0..8 {
                        for offset in 0..keys.len() {
                            let idx = (offset + tid + round) % keys.len();
                            let (key, payload) = &keys[idx];
                            cache.put(key, payload).unwrap();
                            let read_back = cache.read(key).unwrap();
                            assert_eq!(read_back, *payload);
                        }
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }

        // Verify no stray temp files remain in any shard directory.
        for shard in std::fs::read_dir(&dir.0).unwrap().flatten() {
            if shard.path().is_dir() {
                for entry in std::fs::read_dir(shard.path()).unwrap().flatten() {
                    let name = entry.file_name();
                    assert!(
                        !name.to_string_lossy().starts_with(".tmp-"),
                        "stray temp file left behind: {name:?}"
                    );
                }
            }
        }
    }
}
