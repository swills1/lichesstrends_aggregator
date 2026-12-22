// src/config.rs
// All settings come from one file, config.toml. Where it is looked up:
//   1. LICHESSTRENDS_CONFIG, if set and not blank: the path of the file to use.
//   2. Otherwise ~/.config/lichesstrends/config.toml, created from
//      config.example.toml if it does not exist.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context};
use serde::Deserialize;

use crate::dimensions::Dimensions;

/// Environment variable holding the path of the config file to use.
pub const CONFIG_ENV: &str = "LICHESSTRENDS_CONFIG";

/// Built into the binary, so the file can be created on any machine.
const EXAMPLE_TEXT: &str = include_str!("../config.example.toml");

/// A setting missing from the file gets its value from `Config::default()`.
/// A setting the app does not know is an error, so typos are not ignored.
#[derive(Debug, Deserialize, Clone, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// What to group by, in output order.
    pub dimensions: Dimensions,
    /// Width of each Elo bucket.
    pub elo_bucket_size: u16,
    /// Remote base URL, e.g. "https://database.lichess.org/standard"
    /// We derive {base}/list.txt and {base}/sha256sums.txt from this.
    pub remote_base_url: String,
    pub batch_size: usize,
    pub db_batch_rows: usize,
    pub rayon_threads: Option<usize>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            dimensions: Dimensions::default(),
            elo_bucket_size: 200,
            remote_base_url: "https://database.lichess.org/standard".to_string(),
            batch_size: 1000,
            db_batch_rows: 1000,
            rayon_threads: None,
        }
    }
}

impl Config {
    /// Find and load the config file (see the top of this file for the order).
    pub fn load() -> anyhow::Result<Self> {
        let home = non_blank(std::env::var_os("HOME"))
            .or_else(|| non_blank(std::env::var_os("USERPROFILE")));
        Self::load_with(std::env::var_os(CONFIG_ENV), home)
    }

    fn load_with(env_path: Option<OsString>, home: Option<OsString>) -> anyhow::Result<Self> {
        // 1. The environment variable wins. Its file must exist: creating one
        //    here would hide a mistyped path.
        if let Some(p) = non_blank(env_path) {
            let path = PathBuf::from(p);
            return Self::read(&path).with_context(|| format!("from {}", CONFIG_ENV));
        }

        // 2. The file in ~/.config, created from the example on first use.
        let Some(home) = home else {
            bail!("no home directory found; set {} to the path of a config file", CONFIG_ENV);
        };
        let path = Path::new(&home).join(".config").join("lichesstrends").join("config.toml");
        if !path.exists() {
            create_from_example(&path)
                .with_context(|| format!("creating {}", path.display()))?;
            eprintln!("created default config at {}", path.display());
        }
        Self::read(&path)
    }

    fn read(path: &Path) -> anyhow::Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("reading {}", path.display()))?;
        Self::parse(&text).with_context(|| format!("in {}", path.display()))
    }

    /// Parse the text of a config file.
    pub fn parse(text: &str) -> anyhow::Result<Self> {
        let cfg: Config = toml::from_str(text)?;
        if cfg.elo_bucket_size == 0 {
            bail!("elo_bucket_size must be at least 1");
        }
        Ok(cfg)
    }
}

/// Treat a blank value the same as an unset one.
fn non_blank(v: Option<OsString>) -> Option<OsString> {
    v.filter(|s| !s.to_string_lossy().trim().is_empty())
}

fn create_from_example(path: &Path) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, EXAMPLE_TEXT)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An empty directory of its own for each test.
    fn temp_home(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("lta-{}-{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn home_config(home: &Path) -> PathBuf {
        home.join(".config/lichesstrends/config.toml")
    }

    #[test]
    fn example_matches_built_in_defaults() {
        assert_eq!(Config::parse(EXAMPLE_TEXT).unwrap(), Config::default());
    }

    #[test]
    fn env_path_is_used_first() {
        let home = temp_home("env");
        let file = home.join("mine.toml");
        std::fs::write(&file, "elo_bucket_size = 100").unwrap();
        let cfg = Config::load_with(Some(file.into()), Some(home.clone().into())).unwrap();
        assert_eq!(cfg.elo_bucket_size, 100);
        assert!(!home_config(&home).exists());
    }

    #[test]
    fn env_path_that_does_not_exist_is_an_error() {
        let home = temp_home("env-missing");
        let file = home.join("nope.toml");
        assert!(Config::load_with(Some(file.clone().into()), Some(home.into())).is_err());
        assert!(!file.exists());
    }

    #[test]
    fn unset_or_blank_env_creates_home_file_from_example() {
        for (name, env) in [("unset", None), ("blank", Some(OsString::from(" ")))] {
            let home = temp_home(name);
            let cfg = Config::load_with(env, Some(home.clone().into())).unwrap();
            assert_eq!(cfg, Config::default());
            assert_eq!(std::fs::read_to_string(home_config(&home)).unwrap(), EXAMPLE_TEXT);
        }
    }

    #[test]
    fn existing_home_file_is_read_and_kept() {
        let home = temp_home("existing");
        let path = home_config(&home);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let text = "batch_size = 5\ndimensions = [\"speed\"]";
        std::fs::write(&path, text).unwrap();
        let cfg = Config::load_with(None, Some(home.into())).unwrap();
        assert_eq!(cfg.batch_size, 5);
        assert_eq!(cfg.dimensions.names(), ["speed"]);
        assert_eq!(cfg.db_batch_rows, 1000); // not in the file -> default
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    }

    #[test]
    fn bad_values_are_rejected() {
        assert!(Config::parse("elo_bucket_size = 0").is_err());
        assert!(Config::parse("bucket_size = 200").is_err()); // old name
        let err = Config::parse(r#"dimensions = ["mnth"]"#).unwrap_err();
        assert!(format!("{:#}", err).contains("unknown dimension"));
    }
}
