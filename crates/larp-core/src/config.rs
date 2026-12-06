//! Where the user's files live: each from its environment variable, else
//! the default.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::policy::ensure_outside_repo;

#[derive(Debug, Default, Clone)]
pub struct Config {
    /// The user's dump of the title (`LARP_GAME_DIR`).
    pub game_dir: Option<PathBuf>,
    /// Root for all derived data (`LARP_CACHE_DIR`). Always outside the
    /// repository.
    pub cache_dir: PathBuf,
    /// What titles write and must keep, persistent local storage
    /// (`LARP_DATA_DIR`). Never inside the cache, which may be deleted at
    /// any time.
    pub data_dir: PathBuf,
}

impl Config {
    /// Loads configuration from the environment.
    pub fn load() -> Result<Self> {
        let env_path = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
        let game_dir = env_path("LARP_GAME_DIR");
        let cache_dir = resolve_cache_dir(env_path("LARP_CACHE_DIR"), game_dir.as_deref())?;
        tracing::info!(cache_dir = %cache_dir.display(), "cache directory resolved");
        let data_dir = env_path("LARP_DATA_DIR").map_or_else(|| default_dir("data"), Ok)?;
        Ok(Config { game_dir, cache_dir, data_dir })
    }

    /// Returns `<cache>/<sub>`, creating it on first use, after checking that it is outside the source tree.
    pub fn cache_subdir(&self, sub: &str) -> Result<PathBuf> {
        #[cfg(windows)]
        let explicit_cache =
            std::env::var_os("LARP_CACHE_DIR").is_some_and(|value| !value.is_empty());
        #[cfg(windows)]
        let fallback = (!explicit_cache)
            .then(|| self.game_dir.as_deref().and_then(game_cache_dir))
            .flatten()
            .filter(|candidate| candidate == &self.cache_dir)
            .map(|_| default_dir("cache"))
            .transpose()?;

        #[cfg(not(windows))]
        let fallback: Option<PathBuf> = None;

        subdir_with_fallback(&self.cache_dir, fallback.as_deref(), sub)
    }

    /// Returns `<data>/<sub>`, creating it, after checking that it is outside the source tree.
    pub fn data_subdir(&self, sub: &str) -> Result<PathBuf> {
        subdir(&self.data_dir, sub)
    }
}

fn subdir(root: &Path, sub: &str) -> Result<PathBuf> {
    subdir_with_fallback(root, None, sub)
}

/// Creates a cache subdirectory, falling back only when the preferred root cannot be created.
fn subdir_with_fallback(root: &Path, fallback: Option<&Path>, sub: &str) -> Result<PathBuf> {
    let dir = root.join(sub);
    if let Err(error) = ensure_outside_repo(&dir) {
        let Some(fallback) = fallback else {
            return Err(error.into());
        };
        tracing::warn!(
            cache_dir = %root.display(),
            fallback = %fallback.display(),
            %error,
            "game-volume cache is unavailable; using the per-user cache"
        );
        return subdir(fallback, sub);
    }
    match std::fs::create_dir_all(&dir) {
        Ok(()) => Ok(dir),
        Err(error) => {
            let Some(fallback) = fallback else {
                return Err(error).with_context(|| format!("creating {}", dir.display()));
            };
            tracing::warn!(
                cache_dir = %root.display(),
                fallback = %fallback.display(),
                %error,
                "game-volume cache is unavailable; using the per-user cache"
            );
            subdir(fallback, sub)
        }
    }
}

/// What asked for a pipelines folder other than `<cache>/pipelines`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PipelinesFrom {
    /// `LARP_PIPELINE_CACHE_DIR`.
    Env,
    /// `pipeline_cache_dir` in the title's settings file.
    Settings,
}

/// The pipelines folder asked for and what asked: the environment's
/// (`LARP_PIPELINE_CACHE_DIR`) before the settings file's
/// (`pipeline_cache_dir`). An empty value, or `default` in the file, asks
/// for none: `<cache>/pipelines` is then the folder.
pub fn pipelines_override(env: Option<&OsStr>, setting: Option<&str>) -> Option<(PathBuf, PipelinesFrom)> {
    if let Some(dir) = env.filter(|v| !v.is_empty()) {
        return Some((PathBuf::from(dir), PipelinesFrom::Env));
    }
    let dir = setting
        .map(|v| v.trim().trim_matches('"').trim())
        .filter(|v| !v.is_empty() && !v.eq_ignore_ascii_case("default"))?;
    Some((PathBuf::from(dir), PipelinesFrom::Settings))
}

/// Returns `dir` as an absolute path, creating it, after checking that it is
/// outside the source tree: a cache folder kept elsewhere than under the
/// cache's root.
pub fn cache_dir_at(dir: &Path) -> Result<PathBuf> {
    let dir = std::path::absolute(dir).with_context(|| format!("resolving {}", dir.display()))?;
    ensure_outside_repo(&dir)?;
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    Ok(dir)
}

fn resolve_cache_dir(explicit: Option<PathBuf>, game_dir: Option<&Path>) -> Result<PathBuf> {
    match explicit {
        Some(path) => Ok(path),
        None => default_cache_dir(game_dir),
    }
}

/// The default derived-data root. On Windows, prefer a sibling of the configured
/// game directory when it is outside the source tree. Directory creation is deferred
/// until the first cache subdirectory is opened; write failures fall back per-user.
fn default_cache_dir(game_dir: Option<&Path>) -> Result<PathBuf> {
    #[cfg(not(windows))]
    let _ = game_dir;

    #[cfg(windows)]
    if let Some(game_dir) = game_dir.filter(|p| p.is_dir())
        && let Some(candidate) = game_cache_dir(game_dir)
    {
        match ensure_outside_repo(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(error) => tracing::warn!(
                game_dir = %game_dir.display(),
                cache_dir = %candidate.display(),
                %error,
                "game-volume cache is unavailable; using the per-user cache"
            ),
        }
    }

    default_dir("cache")
}

/// A cache sibling named after the game directory, outside the game files.
#[cfg(windows)]
fn game_cache_dir(game_dir: &Path) -> Option<PathBuf> {
    // Resolve junctions/symlinks so the sibling cache follows the volume that actually holds the game.
    let game_dir = std::fs::canonicalize(game_dir).ok()?;
    let name = game_dir.file_name()?.to_string_lossy();
    Some(game_dir.with_file_name(format!("{name}.larp-cache")))
}

/// `%LOCALAPPDATA%/larp/<name>` (elsewhere the XDG or home cache).
fn default_dir(name: &str) -> Result<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("XDG_CACHE_HOME"))
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .context("cannot determine a user directory; set LARP_CACHE_DIR and LARP_DATA_DIR")?;
    Ok(base.join("larp").join(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(v: &str) -> Option<&OsStr> {
        Some(OsStr::new(v))
    }

    #[test]
    fn an_explicit_cache_directory_wins_over_the_game_volume_default() {
        let explicit = PathBuf::from(r"E:\LarpCache");
        assert_eq!(resolve_cache_dir(Some(explicit.clone()), None).unwrap(), explicit);
    }

    #[cfg(windows)]
    #[test]
    fn the_default_game_cache_is_a_sibling_without_creating_it() {
        let root = scratch("game-volume");
        let game = root.join("Game");
        std::fs::create_dir_all(&game).expect("the game folder");
        let expected = std::fs::canonicalize(&game)
            .unwrap()
            .with_file_name("Game.larp-cache");
        let cache = default_cache_dir(Some(&game)).expect("the game-volume cache path");
        assert_eq!(cache, expected);
        assert!(
            !cache.exists(),
            "loading configuration must not create the cache"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(windows)]
    #[test]
    fn a_game_volume_cache_inside_the_source_tree_uses_the_user_default() {
        let root = scratch("game-volume-in-source-tree");
        std::fs::create_dir_all(&root).expect("the scratch folder");
        std::fs::write(root.join(".larp-root"), b"").expect("the repo marker");
        let game = root.join("Game");
        std::fs::create_dir_all(&game).expect("the game folder");
        let blocked = game.with_file_name("Game.larp-cache");
        let cache = default_cache_dir(Some(&game)).expect("the per-user fallback");
        assert_eq!(cache, default_dir("cache").unwrap());
        assert!(!blocked.exists(), "loading configuration must not create the cache");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn an_unwritable_game_volume_cache_falls_back_when_first_opened() {
        let root = scratch("game-volume-refused");
        std::fs::create_dir_all(&root).expect("the scratch folder");
        let blocked = root.join("Game.larp-cache");
        std::fs::write(&blocked, b"not a directory").expect("the blocking file");
        let fallback = root.join("user-cache");
        let cache = subdir_with_fallback(&blocked, Some(&fallback), "pipelines")
            .expect("the per-user fallback");
        assert_eq!(cache, fallback.join("pipelines"));
        assert!(cache.is_dir());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_game_volume_cache_inside_the_source_tree_falls_back() {
        let root = scratch("game-volume-inside-repo");
        std::fs::create_dir_all(&root).expect("the scratch folder");
        std::fs::write(root.join(".larp-root"), b"").expect("the repo marker");
        let game = root.join("Game");
        std::fs::create_dir_all(&game).expect("the game folder");
        let blocked = game.with_file_name("Game.larp-cache");
        let fallback = root.with_file_name(format!(
            "larp-core-config-user-cache-{}",
            std::process::id()
        ));
        let cache = subdir_with_fallback(&blocked, Some(&fallback), "pipelines")
            .expect("the per-user fallback");
        assert_eq!(cache, fallback.join("pipelines"));
        assert!(cache.is_dir());
        assert!(!blocked.exists(), "the source tree must remain untouched");
        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(fallback);
    }

    #[test]
    fn neither_asks_for_no_pipelines_folder() {
        assert_eq!(pipelines_override(None, None), None);
    }

    #[test]
    fn the_environment_names_the_pipelines_folder() {
        assert_eq!(
            pipelines_override(env(r"D:\pso"), None),
            Some((PathBuf::from(r"D:\pso"), PipelinesFrom::Env))
        );
    }

    #[test]
    fn the_settings_file_names_the_pipelines_folder() {
        assert_eq!(
            pipelines_override(None, Some(r"E:\larp\pipelines")),
            Some((PathBuf::from(r"E:\larp\pipelines"), PipelinesFrom::Settings))
        );
    }

    #[test]
    fn the_environment_wins_over_the_settings_file() {
        assert_eq!(
            pipelines_override(env(r"D:\pso"), Some(r"E:\larp\pipelines")),
            Some((PathBuf::from(r"D:\pso"), PipelinesFrom::Env))
        );
    }

    #[test]
    fn an_empty_environment_value_is_as_unset() {
        assert_eq!(pipelines_override(env(""), None), None);
        assert_eq!(
            pipelines_override(env(""), Some(r"E:\larp\pipelines")),
            Some((PathBuf::from(r"E:\larp\pipelines"), PipelinesFrom::Settings))
        );
    }

    #[test]
    fn default_or_nothing_in_the_settings_file_is_as_unset() {
        for nothing in ["", "   ", "default", "Default", " default ", "\"\""] {
            assert_eq!(pipelines_override(None, Some(nothing)), None, "{nothing:?}");
        }
        assert_eq!(
            pipelines_override(env(r"D:\pso"), Some("default")),
            Some((PathBuf::from(r"D:\pso"), PipelinesFrom::Env))
        );
    }

    #[test]
    fn the_settings_file_value_is_trimmed_and_unquoted() {
        assert_eq!(
            pipelines_override(None, Some("  \"E:\\my cache\\pipelines\" ")),
            Some((PathBuf::from(r"E:\my cache\pipelines"), PipelinesFrom::Settings))
        );
    }

    /// A folder of this test's own under the system's temporary folder.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("larp-core-config-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn a_cache_folder_elsewhere_is_created_and_absolute() {
        let root = scratch("made");
        let made = cache_dir_at(&root.join("a").join("pipelines")).expect("a folder under the temporary folder");
        assert!(made.is_absolute());
        assert!(made.is_dir());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_cache_folder_that_cannot_be_made_is_refused() {
        let root = scratch("refused");
        std::fs::create_dir_all(&root).expect("the scratch folder");
        let file = root.join("a-file");
        std::fs::write(&file, b"").expect("the scratch file");
        assert!(cache_dir_at(&file.join("pipelines")).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_cache_folder_inside_the_source_tree_is_refused() {
        let inside = Path::new(env!("CARGO_MANIFEST_DIR")).join("pipelines-never-made");
        assert!(cache_dir_at(&inside).is_err());
        assert!(!inside.exists());
    }
}
