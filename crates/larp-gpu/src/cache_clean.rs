//! Translator-stamp validation and safe cleanup of larp-owned shader and
//! pipeline cache entries.
//!
//! Kept in its own module so `shader_cache.rs` remains byte-identical when
//! cache-maintenance logic changes (avoiding unnecessary shader-cache
//! invalidation across upgrades).

use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

const STAMP_FILE: &str = "translator.stamp";
const STALE_PREFIX: &str = ".larp-stale-";
const CATALOG_FILES: [&str; 3] = [
    "created-pipelines.bin",
    "quad-pipelines.txt",
    "imported-hints.txt",
];

static RUNTIME_DIRS: OnceLock<(PathBuf, PathBuf, PathBuf, Option<PathBuf>)> = OnceLock::new();
static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Result of a manual `clean-cache` run, distinguishing an absent cache from
/// an empty existing cache or a rejected unsafe path (`Err`).
#[derive(Debug, PartialEq, Eq)]
pub enum CleanOutcome {
    Absent,
    AlreadyClean,
    Removed(Vec<PathBuf>),
}

/// Registers the active `shaders_dir`, `pipelines_dir`, `data_dir`, and optional
/// `game_dir` for runtime stamp validation (honoring `LARP_PIPELINE_CACHE_DIR`
/// and settings).
pub fn configure_runtime_dirs(
    shaders_dir: PathBuf,
    pipelines_dir: PathBuf,
    data_dir: PathBuf,
    game_dir: Option<PathBuf>,
) {
    let _ = RUNTIME_DIRS.set((shaders_dir, pipelines_dir, data_dir, game_dir));
}

/// Runs automatic translator-stamp validation once per process, right before
/// the first shader translation (after the host GPU has been probed).
pub(crate) fn sync_runtime_once() {
    let Some((shaders_dir, pipelines_dir, data_dir, game_dir)) = RUNTIME_DIRS.get() else {
        return;
    };
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let digest = translator_digest();
        let clean_pipelines = clean_pipelines_on_upgrade();
        if let Err(err) = sync_stamp(
            shaders_dir,
            pipelines_dir,
            data_dir,
            game_dir.as_deref(),
            &digest,
            clean_pipelines,
            true,
        ) {
            tracing::warn!(
                error = %err,
                "shader cache: skipped automatic stale-cache pruning due to safety or I/O error"
            );
        }
    });
}

/// Computes the exact same translator build digest as `shader_cache::build()`.
fn translator_digest() -> [u8; 32] {
    let limit = larp_shader::emit::loop_limit();
    let mut hash = blake3::Hasher::new();
    for source in larp_shader::sources()
        .iter()
        .copied()
        .chain([include_str!("shader_cache.rs")])
    {
        hash.update(&(source.len() as u64).to_le_bytes());
        hash.update(source.as_bytes());
    }
    hash.update(env!("CARGO_PKG_VERSION").as_bytes());
    hash.update(&limit.to_le_bytes());
    crate::descriptor::host::probe_view_limit();
    hash.update(&larp_shader::emit::view_heap_limit().to_le_bytes());
    hash.update(&larp_shader::emit::view_title_limit().to_le_bytes());
    hash.update(&[u8::from(larp_shader::emit::host_uses_wave32())]);
    for name in larp_shader::SWITCHES {
        hash.update(name.as_bytes());
        hash.update(b"=");
        if let Some(value) = std::env::var_os(name) {
            hash.update(value.as_encoded_bytes());
        }
        hash.update(&[0]);
    }
    hash.update(&larp_shader::emit::shader_opt().to_le_bytes());
    *hash.finalize().as_bytes()
}

fn clean_pipelines_on_upgrade() -> bool {
    std::env::var("LARP_CLEAN_PIPELINES_ON_UPGRADE")
        .is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "on"))
}

fn is_lower_hex(s: &str, expected_len: usize) -> bool {
    s.len() == expected_len && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Content-addressed shader cache bucket (`00`..`ff`).
fn is_hex_bucket(name: &str) -> bool {
    is_lower_hex(name, 2)
}

/// Only staging directories created by this module: `.larp-stale-<pid>-<nanos>`.
fn is_owned_stale_dir(name: &str) -> bool {
    let Some(rest) = name.strip_prefix(STALE_PREFIX) else {
        return false;
    };
    let Some((pid, nanos)) = rest.split_once('-') else {
        return false;
    };
    !pid.is_empty()
        && pid.bytes().all(|b| b.is_ascii_digit())
        && !nanos.is_empty()
        && nanos.bytes().all(|b| b.is_ascii_digit())
}

/// Only pipeline blob directories demonstrably owned by `pipeline::blobs`:
/// - `blobs` (legacy / plain Wine)
/// - `blobs-pix` (Wine with PIX)
/// - `blobs-<16-hex>` (Wine vkd3d-proton host key)
/// - `blobs-windows-v1-<64-hex>-<16-hex>-(plain|pix)` (native Windows)
fn is_owned_blob_dir(name: &str) -> bool {
    if name == "blobs" || name == "blobs-pix" {
        return true;
    }
    if let Some(rest) = name.strip_prefix("blobs-windows-v1-") {
        let mut parts = rest.split('-');
        let Some(adapter) = parts.next() else { return false };
        let Some(driver) = parts.next() else { return false };
        let Some(mode) = parts.next() else { return false };
        return parts.next().is_none()
            && is_lower_hex(adapter, 64)
            && is_lower_hex(driver, 16)
            && matches!(mode, "plain" | "pix");
    }
    if let Some(host) = name.strip_prefix("blobs-") {
        return is_lower_hex(host, 16);
    }
    false
}

/// Resolves a path by canonicalizing its longest existing ancestor and
/// normalizing any non-existent trailing components (including `..`).
fn resolve_path(path: &Path) -> io::Result<PathBuf> {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut existing = abs.as_path();
    let mut tail: Vec<Component<'_>> = Vec::new();
    while !existing.exists() {
        let Some(last) = existing.components().next_back() else {
            break;
        };
        match last {
            Component::Prefix(_) | Component::RootDir => break,
            other => tail.push(other),
        }
        match existing.parent() {
            Some(parent) if parent != existing => existing = parent,
            _ => break,
        }
    }
    let mut out = if existing.exists() {
        std::fs::canonicalize(existing)?
    } else {
        existing.to_path_buf()
    };
    for comp in tail.into_iter().rev() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    Ok(out)
}

fn is_symlink_or_reparse(path: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return true;
        }
    }
    false
}

fn comparable_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        PathBuf::from(path.to_string_lossy().to_ascii_lowercase())
    }
    #[cfg(not(windows))]
    {
        path.to_path_buf()
    }
}

fn paths_overlap(a: &Path, b: &Path) -> bool {
    let a = comparable_path(a);
    let b = comparable_path(b);
    a == b || a.starts_with(&b) || b.starts_with(&a)
}

fn is_filesystem_root(resolved: &Path) -> bool {
    resolved.parent().is_none()
}

/// Validates every candidate path (and the cache roots) BEFORE any mutation:
/// - must not be a filesystem root (e.g. `C:\` or `/`),
/// - must not be a symlink or Windows reparse point (junction),
/// - must be outside any source tree (`.larp-root` / workspace root policy),
/// - must not overlap with `data_dir` or `game_dir` in either direction (after
///   alias resolution).
fn preflight_targets(
    roots: &[&Path],
    targets: &[PathBuf],
    data_dir: &Path,
    game_dir: Option<&Path>,
) -> Result<(), String> {
    let resolved_data = resolve_path(data_dir)
        .map_err(|e| format!("cannot resolve data directory {}: {e}", data_dir.display()))?;
    let resolved_game = match game_dir {
        Some(g) => Some(
            resolve_path(g)
                .map_err(|e| format!("cannot resolve game directory {}: {e}", g.display()))?,
        ),
        None => None,
    };

    let check_path = |path: &Path, label: &str| -> Result<(), String> {
        if is_symlink_or_reparse(path) {
            return Err(format!(
                "refusing to clean {label} {}: path is a symlink or reparse point",
                path.display()
            ));
        }
        larp_core::ensure_outside_repo(path).map_err(|e| e.to_string())?;
        let resolved = resolve_path(path)
            .map_err(|e| format!("cannot resolve {label} {}: {e}", path.display()))?;
        if is_filesystem_root(&resolved) {
            return Err(format!(
                "refusing to clean {label} {}: resolves to filesystem root {}",
                path.display(),
                resolved.display()
            ));
        }
        if paths_overlap(&resolved, &resolved_data) {
            return Err(format!(
                "refusing to clean {label} {}: overlaps with persistent data directory {}",
                path.display(),
                data_dir.display()
            ));
        }
        if let (Some(rg), Some(g)) = (&resolved_game, game_dir)
            && paths_overlap(&resolved, rg)
        {
            return Err(format!(
                "refusing to clean {label} {}: overlaps with game directory {}",
                path.display(),
                g.display()
            ));
        }
        Ok(())
    };

    for &root in roots {
        check_path(root, "cache directory")?;
    }
    for target in targets {
        check_path(target, "target")?;
    }
    Ok(())
}

fn unique_suffix() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{}-{nanos}-{seq}", std::process::id())
}

fn unique_stale_tag() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let combined = nanos.saturating_add(u128::from(seq));
    format!("{STALE_PREFIX}{}-{combined}", std::process::id())
}

/// Atomically writes `want` to `stamp_path` before any old cache files are
/// discarded, so a failed stamp write never leaves the previous stamp behind
/// and causes repeated cold starts.
fn commit_stamp(shaders_dir: &Path, stamp_path: &Path, want: &str) -> Result<(), String> {
    if let Ok(meta) = std::fs::symlink_metadata(stamp_path)
        && (meta.is_dir() || meta.file_type().is_symlink())
    {
        return Err(format!(
            "cannot update stamp {}: path is a directory or symlink",
            stamp_path.display()
        ));
    }
    let tmp = shaders_dir.join(format!("{STAMP_FILE}.{}.tmp", unique_suffix()));
    if tmp.exists() {
        return Err(format!(
            "temporary stamp path {} already exists",
            tmp.display()
        ));
    }
    std::fs::write(&tmp, format!("{want}\n"))
        .map_err(|e| format!("failed to write temporary stamp {}: {e}", tmp.display()))?;
    if let Err(e) = std::fs::rename(&tmp, stamp_path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!(
            "failed to commit stamp {}: {e}",
            stamp_path.display()
        ));
    }
    Ok(())
}

fn collect_owned_stale_dirs(parent: &Path, out: &mut Vec<PathBuf>) {
    if let Ok(entries) = std::fs::read_dir(parent) {
        for entry in entries.flatten() {
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if is_owned_stale_dir(&name) && entry.path().is_dir() {
                out.push(entry.path());
            }
        }
    }
}

fn collect_shader_buckets(shaders_dir: &Path, out: &mut Vec<PathBuf>) {
    if let Ok(entries) = std::fs::read_dir(shaders_dir) {
        for entry in entries.flatten() {
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if is_hex_bucket(&name) && entry.path().is_dir() {
                out.push(entry.path());
            }
        }
    }
}

fn collect_pipeline_targets(pipelines_dir: &Path, include_catalog: bool, out: &mut Vec<PathBuf>) {
    if !pipelines_dir.is_dir() {
        return;
    }
    if let Ok(entries) = std::fs::read_dir(pipelines_dir) {
        for entry in entries.flatten() {
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let path = entry.path();
            let owned_blob = is_owned_blob_dir(&name) && path.is_dir();
            let catalog_file = include_catalog
                && CATALOG_FILES.contains(&name.as_str())
                && path.is_file();
            if owned_blob || catalog_file {
                out.push(path);
            }
        }
    }
}

/// Validates `<cache_dir>/shaders/translator.stamp` against `digest`.
///
/// When the translator build changes:
/// 1. Preflights all candidate targets (outside repo, no overlap with `data_dir`).
/// 2. Commits the new stamp first (aborting without deleting anything on error).
/// 3. Moves provably unreachable shader buckets (and optionally owned pipeline
///    blobs + catalog files when `clean_pipelines` is true) into a
///    `.larp-stale-<pid>-<nanos>` staging folder and removes them.
pub fn sync_stamp(
    shaders_dir: &Path,
    pipelines_dir: &Path,
    data_dir: &Path,
    game_dir: Option<&Path>,
    digest: &[u8; 32],
    clean_pipelines: bool,
    async_delete: bool,
) -> Result<(), String> {
    if !shaders_dir.is_dir() {
        return Ok(());
    }

    let want = blake3::Hash::from_bytes(*digest).to_hex().to_string();
    let stamp_path = shaders_dir.join(STAMP_FILE);

    let mut leftover_stale = Vec::new();
    collect_owned_stale_dirs(shaders_dir, &mut leftover_stale);
    collect_owned_stale_dirs(pipelines_dir, &mut leftover_stale);

    let existing = std::fs::read_to_string(&stamp_path).ok();
    let matches = existing.as_deref().map(str::trim) == Some(want.as_str());

    let mut shader_buckets = Vec::new();
    let mut pipeline_items = Vec::new();
    if !matches {
        collect_shader_buckets(shaders_dir, &mut shader_buckets);
        if clean_pipelines {
            collect_pipeline_targets(pipelines_dir, true, &mut pipeline_items);
        }
    }

    let mut all_targets = Vec::with_capacity(
        leftover_stale.len() + shader_buckets.len() + pipeline_items.len(),
    );
    all_targets.extend(leftover_stale.iter().cloned());
    all_targets.extend(shader_buckets.iter().cloned());
    all_targets.extend(pipeline_items.iter().cloned());

    preflight_targets(&[shaders_dir, pipelines_dir], &all_targets, data_dir, game_dir)?;

    let mut to_remove = leftover_stale;
    if !matches {
        // Commit the new stamp BEFORE discarding old entries so a write
        // failure can never cause repeated cold starts.
        commit_stamp(shaders_dir, &stamp_path, &want)?;

        let stale_tag = unique_stale_tag();
        let mut moved_shaders = 0usize;
        if !shader_buckets.is_empty() {
            let stale_shaders = shaders_dir.join(&stale_tag);
            std::fs::create_dir_all(&stale_shaders).map_err(|e| {
                format!("failed to create staging dir {}: {e}", stale_shaders.display())
            })?;
            for bucket in shader_buckets {
                if let Some(name) = bucket.file_name()
                    && std::fs::rename(&bucket, stale_shaders.join(name)).is_ok()
                {
                    moved_shaders += 1;
                }
            }
            to_remove.push(stale_shaders);
        }

        let mut moved_pipes = 0usize;
        if !pipeline_items.is_empty() {
            let stale_pipes = pipelines_dir.join(&stale_tag);
            std::fs::create_dir_all(&stale_pipes).map_err(|e| {
                format!("failed to create staging dir {}: {e}", stale_pipes.display())
            })?;
            for item in pipeline_items {
                if let Some(name) = item.file_name()
                    && std::fs::rename(&item, stale_pipes.join(name)).is_ok()
                {
                    moved_pipes += 1;
                }
            }
            to_remove.push(stale_pipes);
        }

        if moved_shaders > 0 || moved_pipes > 0 {
            tracing::info!(
                previous = existing.as_deref().map(str::trim).unwrap_or("none"),
                current = %want,
                moved_shader_buckets = moved_shaders,
                moved_pipeline_items = moved_pipes,
                "shader cache: translator build changed, pruned stale cache entries"
            );
        }
    }

    if !to_remove.is_empty() {
        let cleanup = move || {
            for path in to_remove {
                let _ = if path.is_dir() {
                    std::fs::remove_dir_all(&path)
                } else {
                    std::fs::remove_file(&path)
                };
            }
        };
        if async_delete {
            let _ = std::thread::Builder::new()
                .name("larp-cache-prune".into())
                .spawn(cleanup);
        } else {
            cleanup();
        }
    }
    Ok(())
}

/// Manual cleanup used by `larp clean-cache [--all]`.
///
/// Preflights all owned targets against `.larp-root` and `data_dir` overlap
/// before deleting anything. Only deletes larp-owned shader cache buckets,
/// `translator.stamp`, owned `.larp-stale-*` dirs, owned `pipelines/blobs*`
/// directories, and (when `all` is true) `created-pipelines.bin`,
/// `quad-pipelines.txt`, and `imported-hints.txt`.
pub fn clean_cache(
    shaders_dir: &Path,
    pipelines_dir: &Path,
    data_dir: &Path,
    game_dir: Option<&Path>,
    all: bool,
) -> Result<CleanOutcome, String> {
    let mut targets = Vec::new();
    let shaders_present = shaders_dir.exists();
    let pipelines_present = pipelines_dir.exists();
    if shaders_dir.is_dir() {
        collect_shader_buckets(shaders_dir, &mut targets);
        collect_owned_stale_dirs(shaders_dir, &mut targets);
        let stamp = shaders_dir.join(STAMP_FILE);
        if stamp.is_file() {
            targets.push(stamp);
        }
    }
    if pipelines_dir.is_dir() {
        collect_pipeline_targets(pipelines_dir, all, &mut targets);
        collect_owned_stale_dirs(pipelines_dir, &mut targets);
    }

    preflight_targets(&[shaders_dir, pipelines_dir], &targets, data_dir, game_dir)?;

    if !shaders_present && !pipelines_present {
        return Ok(CleanOutcome::Absent);
    }
    if targets.is_empty() {
        return Ok(CleanOutcome::AlreadyClean);
    }

    let mut removed = Vec::with_capacity(targets.len());
    for target in targets {
        let res = if target.is_dir() {
            std::fs::remove_dir_all(&target)
        } else {
            std::fs::remove_file(&target)
        };
        res.map_err(|e| format!("failed to remove {}: {e}", target.display()))?;
        removed.push(target);
    }
    Ok(CleanOutcome::Removed(removed))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(label: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("larp-{label}-{}", unique_suffix()));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn owned_name_matchers_are_strict() {
        assert!(is_hex_bucket("00"));
        assert!(is_hex_bucket("af"));
        assert!(!is_hex_bucket("AF"));
        assert!(!is_hex_bucket("abc"));
        assert!(!is_hex_bucket("notes"));

        assert!(is_owned_stale_dir(".larp-stale-1234-999999"));
        assert!(!is_owned_stale_dir(".stale-notes"));
        assert!(!is_owned_stale_dir(".larp-stale-notes"));
        assert!(!is_owned_stale_dir(".larp-stale-1234-abc"));

        assert!(is_owned_blob_dir("blobs"));
        assert!(is_owned_blob_dir("blobs-pix"));
        assert!(is_owned_blob_dir("blobs-0123456789abcdef"));
        assert!(is_owned_blob_dir(&format!(
            "blobs-windows-v1-{}-0123456789abcdef-plain",
            "a".repeat(64)
        )));
        assert!(is_owned_blob_dir(&format!(
            "blobs-windows-v1-{}-0123456789abcdef-pix",
            "f".repeat(64)
        )));
        assert!(!is_owned_blob_dir("blobs-backup"));
        assert!(!is_owned_blob_dir("blobs-windows-v1-short-1234-plain"));
        assert!(!is_owned_blob_dir("blobs-windows-v1-badmode"));
    }

    #[test]
    fn preflight_rejects_data_dir_inside_shaders_without_mutation() {
        let root = temp_root("overlap");
        let cache = root.join("cache");
        let shaders = cache.join("shaders");
        let pipelines = cache.join("pipelines");
        let data = shaders.join("nested-data");
        std::fs::create_dir_all(shaders.join("ab")).unwrap();
        std::fs::write(shaders.join("ab").join("entry"), b"dxil").unwrap();
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("settings.ini"), b"keep=1").unwrap();

        let err = clean_cache(&shaders, &pipelines, &data, None, true).unwrap_err();
        assert!(err.contains("overlaps"), "unexpected error: {err}");
        assert!(data.join("settings.ini").exists(), "settings.ini must survive");
        assert!(shaders.join("ab").join("entry").exists(), "no mutation before preflight");

        let err_sync = sync_stamp(&shaders, &pipelines, &data, None, &[0xAA; 32], true, false).unwrap_err();
        assert!(err_sync.contains("overlaps"), "unexpected error: {err_sync}");
        assert!(data.join("settings.ini").exists());
        assert!(shaders.join("ab").join("entry").exists());

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn preflight_rejects_larp_root_marker_without_mutation() {
        let root = temp_root("repo-marker");
        std::fs::write(root.join(".larp-root"), b"").unwrap();
        let cache = root.join("cache");
        let shaders = cache.join("shaders");
        let pipelines = cache.join("pipelines");
        let data = std::env::temp_dir().join(format!("larp-data-out-{}", unique_suffix()));
        std::fs::create_dir_all(shaders.join("ab")).unwrap();
        std::fs::write(shaders.join("ab").join("entry"), b"dxil").unwrap();
        std::fs::create_dir_all(&data).unwrap();

        assert!(clean_cache(&shaders, &pipelines, &data, None, false).is_err());
        assert!(shaders.join("ab").join("entry").exists());

        assert!(sync_stamp(&shaders, &pipelines, &data, None, &[0xAA; 32], false, false).is_err());
        assert!(shaders.join("ab").join("entry").exists());

        std::fs::remove_dir_all(root).unwrap();
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn sync_stamp_preserves_unowned_dirs_and_blobs_by_default() {
        let root = temp_root("unowned");
        let cache = root.join("cache");
        let data = root.join("data");
        let shaders = cache.join("shaders");
        let pipelines = cache.join("pipelines");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(shaders.join("ab")).unwrap();
        std::fs::write(shaders.join("ab").join("old"), b"old-dxil").unwrap();
        std::fs::create_dir_all(pipelines.join(".stale-notes")).unwrap();
        std::fs::create_dir_all(pipelines.join("blobs-backup")).unwrap();
        std::fs::create_dir_all(pipelines.join("blobs")).unwrap();
        std::fs::create_dir_all(pipelines.join(".larp-stale-999-123456")).unwrap();

        let digest_a = [0xAA; 32];
        sync_stamp(&shaders, &pipelines, &data, None, &digest_a, false, false).unwrap();

        assert!(!shaders.join("ab").exists(), "stale shader bucket pruned");
        assert!(!pipelines.join(".larp-stale-999-123456").exists(), "owned stale dir pruned");
        assert!(pipelines.join(".stale-notes").exists(), "user .stale-notes must survive");
        assert!(pipelines.join("blobs-backup").exists(), "user blobs-backup must survive");
        assert!(pipelines.join("blobs").exists(), "blobs kept when clean_pipelines=false");

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn blocked_stamp_commit_aborts_cleanly_without_repeated_cold_starts() {
        let root = temp_root("blocked-stamp");
        let cache = root.join("cache");
        let data = root.join("data");
        let shaders = cache.join("shaders");
        let pipelines = cache.join("pipelines");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(shaders.join("ab")).unwrap();
        std::fs::write(shaders.join("ab").join("gen_a"), b"a").unwrap();

        let digest_a = [0xAA; 32];
        sync_stamp(&shaders, &pipelines, &data, None, &digest_a, false, false).unwrap();

        // Populate generation A under valid stamp A, then obstruct stamp_path with a dir.
        std::fs::create_dir_all(shaders.join("ab")).unwrap();
        std::fs::write(shaders.join("ab").join("gen_a"), b"a").unwrap();
        std::fs::remove_file(shaders.join(STAMP_FILE)).unwrap();
        std::fs::create_dir_all(shaders.join(STAMP_FILE)).unwrap();

        let digest_b = [0xBB; 32];
        assert!(sync_stamp(&shaders, &pipelines, &data, None, &digest_b, false, false).is_err());
        assert!(
            shaders.join("ab").join("gen_a").exists(),
            "old bucket must NOT be discarded when stamp commit fails"
        );

        // Remove obstruction: sync B commits stamp B and prunes old bucket once.
        std::fs::remove_dir_all(shaders.join(STAMP_FILE)).unwrap();
        sync_stamp(&shaders, &pipelines, &data, None, &digest_b, false, false).unwrap();
        assert!(!shaders.join("ab").exists());

        // Fresh generation B bucket survives subsequent syncs with digest B.
        std::fs::create_dir_all(shaders.join("cd")).unwrap();
        std::fs::write(shaders.join("cd").join("gen_b"), b"b").unwrap();
        sync_stamp(&shaders, &pipelines, &data, None, &digest_b, false, false).unwrap();
        assert!(shaders.join("cd").join("gen_b").exists());

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn catalog_reset_invalidates_imported_hints_too() {
        let root = temp_root("hints");
        let cache = root.join("cache");
        let data = root.join("data");
        let shaders = cache.join("shaders");
        let pipelines = cache.join("pipelines");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(shaders.join("ab")).unwrap();
        std::fs::create_dir_all(pipelines.join("blobs")).unwrap();
        std::fs::create_dir_all(pipelines.join("blobs-backup")).unwrap();
        std::fs::write(pipelines.join("created-pipelines.bin"), b"cat").unwrap();
        std::fs::write(pipelines.join("quad-pipelines.txt"), b"quad").unwrap();
        std::fs::write(pipelines.join("imported-hints.txt"), b"hash1").unwrap();

        // Plain clean-cache removes shaders + owned blobs, preserves catalog + imported-hints + user backup.
        assert!(matches!(
            clean_cache(&shaders, &pipelines, &data, None, false).unwrap(),
            CleanOutcome::Removed(_)
        ));
        assert!(!shaders.join("ab").exists());
        assert!(!pipelines.join("blobs").exists());
        assert!(pipelines.join("blobs-backup").exists());
        assert!(pipelines.join("created-pipelines.bin").exists());
        assert!(pipelines.join("imported-hints.txt").exists());

        // clean-cache --all removes catalog AND imported-hints.txt so PR #530 re-imports.
        assert!(matches!(
            clean_cache(&shaders, &pipelines, &data, None, true).unwrap(),
            CleanOutcome::Removed(_)
        ));
        assert!(!pipelines.join("created-pipelines.bin").exists());
        assert!(!pipelines.join("quad-pipelines.txt").exists());
        assert!(!pipelines.join("imported-hints.txt").exists());
        assert!(pipelines.join("blobs-backup").exists());

        // Opt-in upgrade catalog prune also removes imported-hints.txt.
        std::fs::create_dir_all(shaders.join("ef")).unwrap();
        std::fs::write(pipelines.join("created-pipelines.bin"), b"cat").unwrap();
        std::fs::write(pipelines.join("imported-hints.txt"), b"hash1").unwrap();
        sync_stamp(&shaders, &pipelines, &data, None, &[0xCC; 32], true, false).unwrap();
        assert!(!pipelines.join("created-pipelines.bin").exists());
        assert!(!pipelines.join("imported-hints.txt").exists());

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn preflight_catches_parent_dir_alias_overlap() {
        let root = temp_root("alias-overlap");
        let cache = root.join("cache");
        let shaders = cache.join("shaders");
        let pipelines = cache.join("pipelines");
        let data = cache.join("shaders").join("..").join("shaders").join("subdata");
        std::fs::create_dir_all(shaders.join("ab")).unwrap();
        std::fs::write(shaders.join("ab").join("entry"), b"dxil").unwrap();

        let err = clean_cache(&shaders, &pipelines, &data, None, false).unwrap_err();
        assert!(err.contains("overlaps"), "unexpected error: {err}");
        assert!(shaders.join("ab").join("entry").exists());

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn preflight_rejects_game_root_and_data_dir_for_pipeline_and_shader_paths() {
        let root = temp_root("game-root");
        let game = root.join("game");
        let data = root.join("data");
        let cache = root.join("cache");
        let shaders = cache.join("shaders");
        let pipelines = cache.join("pipelines");
        std::fs::create_dir_all(game.join("blobs")).unwrap();
        std::fs::write(game.join("blobs").join("asset.dat"), b"game").unwrap();
        std::fs::create_dir_all(data.join("blobs")).unwrap();
        std::fs::write(data.join("blobs").join("save.dat"), b"save").unwrap();
        std::fs::create_dir_all(shaders.join("ab")).unwrap();
        std::fs::create_dir_all(pipelines.join("blobs")).unwrap();

        // pipelines_dir pointing to game root must be rejected without touching anything.
        let err_game_pipe = clean_cache(&shaders, &game, &data, Some(&game), true).unwrap_err();
        assert!(err_game_pipe.contains("game directory"), "unexpected: {err_game_pipe}");
        assert!(game.join("blobs").join("asset.dat").exists());
        assert!(shaders.join("ab").exists());

        // shaders_dir inside game root must also be rejected.
        let err_game_sh = clean_cache(&game.join("shaders"), &pipelines, &data, Some(&game), true).unwrap_err();
        assert!(err_game_sh.contains("game directory"), "unexpected: {err_game_sh}");
        assert!(pipelines.join("blobs").exists());

        // pipelines_dir pointing to data_dir must be rejected.
        let err_data_pipe = clean_cache(&shaders, &data, &data, Some(&game), true).unwrap_err();
        assert!(err_data_pipe.contains("data directory"), "unexpected: {err_data_pipe}");
        assert!(data.join("blobs").join("save.dat").exists());
        assert!(shaders.join("ab").exists());

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn preflight_rejects_filesystem_root() {
        let root = temp_root("fs-root");
        let data = root.join("data");
        let shaders = root.join("cache").join("shaders");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&shaders).unwrap();
        let fs_root = std::fs::canonicalize(&root)
            .unwrap()
            .ancestors()
            .last()
            .unwrap()
            .to_path_buf();

        let err = clean_cache(&shaders, &fs_root, &data, None, false).unwrap_err();
        assert!(err.contains("filesystem root"), "unexpected: {err}");

        let err2 = clean_cache(&fs_root, &root.join("cache").join("pipelines"), &data, None, false).unwrap_err();
        assert!(err2.contains("filesystem root"), "unexpected: {err2}");

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn preflight_rejects_symlink_or_junction_pointing_outside() {
        let root = temp_root("junction");
        let outside = temp_root("outside-target");
        std::fs::write(outside.join("keep.txt"), b"important").unwrap();
        let data = root.join("data");
        let shaders = root.join("cache").join("shaders");
        let pipelines = root.join("cache").join("pipelines");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&shaders).unwrap();
        std::fs::create_dir_all(&pipelines).unwrap();

        let link_path = pipelines.join("blobs");
        #[cfg(windows)]
        let linked = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link_path)
            .arg(&outside)
            .output()
            .is_ok_and(|o| o.status.success());
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&outside, &link_path).is_ok();

        if linked {
            let err = clean_cache(&shaders, &pipelines, &data, None, false).unwrap_err();
            assert!(err.contains("symlink or reparse"), "unexpected: {err}");
            assert!(outside.join("keep.txt").exists(), "outside target must survive");
            let _ = std::fs::remove_dir(&link_path);
        }

        std::fs::remove_dir_all(root).unwrap();
        std::fs::remove_dir_all(outside).unwrap();
    }

    #[test]
    fn clean_cache_succeeds_on_legitimate_external_pipeline_cache_override() {
        let root = temp_root("ext-pipe");
        let external = temp_root("ext-drive-pipelines");
        let game = root.join("game");
        let data = root.join("data");
        let shaders = root.join("cache").join("shaders");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("settings.ini"), b"ok=1").unwrap();
        std::fs::create_dir_all(shaders.join("ab")).unwrap();
        std::fs::create_dir_all(external.join("blobs")).unwrap();
        std::fs::write(external.join("blobs").join("b1"), b"pso").unwrap();
        std::fs::write(external.join("created-pipelines.bin"), b"cat").unwrap();

        let outcome = clean_cache(&shaders, &external, &data, Some(&game), true).unwrap();
        assert!(matches!(outcome, CleanOutcome::Removed(ref v) if v.len() >= 3));
        assert!(!shaders.join("ab").exists());
        assert!(!external.join("blobs").exists());
        assert!(!external.join("created-pipelines.bin").exists());
        assert!(data.join("settings.ini").exists());

        std::fs::remove_dir_all(root).unwrap();
        std::fs::remove_dir_all(external).unwrap();
    }

    #[test]
    fn clean_cache_distinguishes_absent_cache_from_rejected_unsafe_path() {
        let root = temp_root("absent-vs-unsafe");
        let game = root.join("game");
        let data = root.join("data");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::create_dir_all(&data).unwrap();

        // Safe non-existent cache -> Ok(CleanOutcome::Absent)
        let missing_shaders = root.join("nonexistent-cache").join("shaders");
        let missing_pipelines = root.join("nonexistent-cache").join("pipelines");
        assert_eq!(
            clean_cache(&missing_shaders, &missing_pipelines, &data, Some(&game), false).unwrap(),
            CleanOutcome::Absent
        );

        // Unsafe non-existent cache inside game_dir -> Err (rejected, NOT Absent)
        let unsafe_shaders = game.join("nonexistent-shaders");
        assert!(
            clean_cache(&unsafe_shaders, &missing_pipelines, &data, Some(&game), false).is_err()
        );

        std::fs::remove_dir_all(root).unwrap();
    }
}
