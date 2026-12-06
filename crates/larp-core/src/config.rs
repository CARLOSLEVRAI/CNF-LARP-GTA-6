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
        let cache_dir = env_path("LARP_CACHE_DIR").map_or_else(|| default_dir("cache"), Ok)?;
        let data_dir = env_path("LARP_DATA_DIR").map_or_else(default_data_dir, Ok)?;
        Ok(Config { game_dir: env_path("LARP_GAME_DIR"), cache_dir, data_dir })
    }

    /// Returns `<cache>/<sub>`, creating it, after checking that it is outside the source tree.
    pub fn cache_subdir(&self, sub: &str) -> Result<PathBuf> {
        subdir(&self.cache_dir, sub)
    }

    /// Returns `<data>/<sub>`, creating it, after checking that it is outside the source tree.
    pub fn data_subdir(&self, sub: &str) -> Result<PathBuf> {
        subdir(&self.data_dir, sub)
    }
}

fn subdir(root: &Path, sub: &str) -> Result<PathBuf> {
    let dir = root.join(sub);
    ensure_outside_repo(&dir)?;
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    Ok(dir)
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

/// Persistent data follows XDG_DATA_HOME, unlike disposable cache files.
fn default_data_dir() -> Result<PathBuf> {
    let local_app_data = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let xdg_data_home = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from);
    let xdg_cache_home = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from);
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let legacy_data = xdg_cache_home
        .as_deref()
        .map(|base| base.join("larp").join("data"))
        .or_else(|| home.as_deref().map(|base| base.join(".cache").join("larp").join("data")));
    let legacy_data_exists = legacy_data.as_deref().is_some_and(|path| path.exists());

    default_data_dir_from(
        local_app_data.as_deref(),
        xdg_data_home.as_deref(),
        xdg_cache_home.as_deref(),
        home.as_deref(),
        legacy_data_exists,
    )
}

fn default_data_dir_from(
    local_app_data: Option<&Path>,
    xdg_data_home: Option<&Path>,
    xdg_cache_home: Option<&Path>,
    home: Option<&Path>,
    legacy_data_exists: bool,
) -> Result<PathBuf> {
    if let Some(base) = local_app_data {
        return Ok(base.join("larp").join("data"));
    }
    // Keep existing saves at their old cache-based location, even when
    // XDG_DATA_HOME is set: the old implementation ignored that variable.
    if legacy_data_exists {
        if let Some(base) = xdg_cache_home {
            return Ok(base.join("larp").join("data"));
        }
        let home = home.context("cannot determine a user directory; set LARP_DATA_DIR")?;
        return Ok(home.join(".cache").join("larp").join("data"));
    }
    if let Some(base) = xdg_data_home {
        return Ok(base.join("larp").join("data"));
    }
    let home = home.context("cannot determine a user directory; set LARP_DATA_DIR")?;
    Ok(home.join(".local").join("share").join("larp").join("data"))
}

/// The default cache folder: `%LOCALAPPDATA%/larp/<name>` or the XDG/home cache.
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

    #[test]
    fn data_dir_prefers_windows_local_app_data() {
        let path = default_data_dir_from(
            Some(Path::new("C:/Users/test/AppData/Local")),
            Some(Path::new("/xdg/data")),
            Some(Path::new("/xdg/cache")),
            Some(Path::new("/home/test")),
            true,
        ).unwrap();
        assert_eq!(path, PathBuf::from("C:/Users/test/AppData/Local/larp/data"));
    }

    #[test]
    fn data_dir_uses_xdg_data_home_for_new_linux_installs() {
        let path = default_data_dir_from(
            None,
            Some(Path::new("/home/test/.local/share")),
            Some(Path::new("/home/test/.cache")),
            Some(Path::new("/home/test")),
            false,
        ).unwrap();
        assert_eq!(path, PathBuf::from("/home/test/.local/share/larp/data"));
    }

    #[test]
    fn data_dir_preserves_legacy_saves_even_when_xdg_data_home_is_set() {
        let path = default_data_dir_from(
            None,
            Some(Path::new("/home/test/.local/share")),
            Some(Path::new("/home/test/.cache")),
            Some(Path::new("/home/test")),
            true,
        ).unwrap();
        assert_eq!(path, PathBuf::from("/home/test/.cache/larp/data"));
    }

    #[test]
    fn data_dir_preserves_an_existing_legacy_location() {
        let path = default_data_dir_from(None, None, None, Some(Path::new("/home/test")), true).unwrap();
        assert_eq!(path, PathBuf::from("/home/test/.cache/larp/data"));
    }

    #[test]
    fn data_dir_does_not_use_cache_home_for_new_installs() {
        let path = default_data_dir_from(
            None,
            None,
            Some(Path::new("/mnt/cache")),
            Some(Path::new("/home/test")),
            false,
        ).unwrap();
        assert_eq!(path, PathBuf::from("/home/test/.local/share/larp/data"));
    }

    #[test]
    fn data_dir_preserves_an_existing_xdg_cache_location() {
        let path = default_data_dir_from(
            None,
            None,
            Some(Path::new("/mnt/cache")),
            Some(Path::new("/home/test")),
            true,
        ).unwrap();
        assert_eq!(path, PathBuf::from("/mnt/cache/larp/data"));
    }
}
