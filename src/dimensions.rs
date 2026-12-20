// src/dimensions.rs
// Which PGN-derived fields the aggregator groups by, and in what order.
// The list comes from dimensions.toml; if that file is missing it is created
// from the built-in default (a copy of dimensions.example.toml).

use std::path::Path;

use anyhow::{bail, Context};
use serde::Deserialize;

/// File looked up in the current directory.
pub const CONFIG_FILE: &str = "dimensions.toml";

/// Built into the binary so a missing file never stops the program.
const DEFAULT_TEXT: &str = include_str!("../dimensions.example.toml");

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Dimension {
    Month,
    EcoGroup,
    Speed,
    EcoCode,
    Opening,
    Termination,
    WhiteBucket,
    BlackBucket,
}

impl Dimension {
    pub const ALL: [Dimension; 8] = [
        Dimension::Month,
        Dimension::EcoGroup,
        Dimension::Speed,
        Dimension::EcoCode,
        Dimension::Opening,
        Dimension::Termination,
        Dimension::WhiteBucket,
        Dimension::BlackBucket,
    ];

    /// Name used in dimensions.toml, the CSV header and the database column.
    pub fn name(self) -> &'static str {
        match self {
            Dimension::Month => "month",
            Dimension::EcoGroup => "eco_group",
            Dimension::Speed => "speed",
            Dimension::EcoCode => "eco_code",
            Dimension::Opening => "opening",
            Dimension::Termination => "termination",
            Dimension::WhiteBucket => "white_bucket",
            Dimension::BlackBucket => "black_bucket",
        }
    }

    /// True for the two Elo bucket dimensions (stored as integers).
    pub fn is_bucket(self) -> bool {
        matches!(self, Dimension::WhiteBucket | Dimension::BlackBucket)
    }

    fn from_name(name: &str) -> Option<Dimension> {
        Dimension::ALL.into_iter().find(|d| d.name() == name)
    }
}

/// The chosen dimensions, in output order, plus the [options] section.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Dimensions {
    list: Vec<Dimension>,
    elo_bucket_size: Option<u16>,
}

#[derive(Default, Deserialize)]
struct RawOptions {
    elo_bucket_size: Option<u16>,
}

#[derive(Deserialize)]
struct Raw {
    dimensions: Vec<String>,
    #[serde(default)]
    options: RawOptions,
}

impl Dimensions {
    pub fn list(&self) -> &[Dimension] {
        &self.list
    }

    pub fn names(&self) -> Vec<&'static str> {
        self.list.iter().map(|d| d.name()).collect()
    }

    /// Elo bucket width from [options], if the file sets one.
    pub fn elo_bucket_size(&self) -> Option<u16> {
        self.elo_bucket_size
    }

    /// True when the same dimensions as the built-in default are chosen
    /// (in any order). Those go to the original `aggregates` table.
    pub fn is_default(&self) -> bool {
        let default = Dimensions::default();
        self.list.len() == default.list.len()
            && self.list.iter().all(|d| default.list.contains(d))
    }

    /// Parse the text of a dimensions file.
    pub fn parse(text: &str) -> anyhow::Result<Self> {
        let raw: Raw = toml::from_str(text).context("invalid dimensions file")?;

        let mut list: Vec<Dimension> = Vec::new();
        for name in &raw.dimensions {
            let Some(dim) = Dimension::from_name(name) else {
                let valid: Vec<&str> = Dimension::ALL.iter().map(|d| d.name()).collect();
                bail!("unknown dimension \"{}\" (valid: {})", name, valid.join(", "));
            };
            if list.contains(&dim) {
                bail!("dimension \"{}\" is listed twice", name);
            }
            list.push(dim);
        }
        if list.is_empty() {
            bail!("the dimensions list is empty; list at least one");
        }
        if raw.options.elo_bucket_size == Some(0) {
            bail!("elo_bucket_size must be at least 1");
        }
        Ok(Dimensions { list, elo_bucket_size: raw.options.elo_bucket_size })
    }

    /// Load dimensions.toml from the current directory, creating it from the
    /// built-in default if it does not exist.
    pub fn load() -> anyhow::Result<Self> {
        Self::load_from(Path::new(CONFIG_FILE))
    }

    pub fn load_from(path: &Path) -> anyhow::Result<Self> {
        let text = if path.exists() {
            std::fs::read_to_string(path)
                .with_context(|| format!("reading {}", path.display()))?
        } else {
            match std::fs::write(path, DEFAULT_TEXT) {
                Ok(()) => eprintln!("created {} from the built-in default", path.display()),
                Err(e) => eprintln!(
                    "could not create {} ({}); using the built-in default",
                    path.display(),
                    e
                ),
            }
            DEFAULT_TEXT.to_string()
        };
        Self::parse(&text).with_context(|| format!("in {}", path.display()))
    }
}

/// The built-in default: month, eco_group, white_bucket, black_bucket.
impl Default for Dimensions {
    fn default() -> Self {
        Self::parse(DEFAULT_TEXT).expect("built-in dimensions default is valid")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_matches_original_columns() {
        assert_eq!(
            Dimensions::default().names(),
            ["month", "eco_group", "white_bucket", "black_bucket"]
        );
    }

    #[test]
    fn list_order_is_kept() {
        let d = Dimensions::parse(r#"dimensions = ["speed", "month"]"#).unwrap();
        assert_eq!(d.names(), ["speed", "month"]);
    }

    #[test]
    fn unknown_name_is_rejected() {
        let err = Dimensions::parse(r#"dimensions = ["mnth"]"#).unwrap_err();
        assert!(err.to_string().contains("unknown dimension"));
    }

    #[test]
    fn duplicate_is_rejected() {
        assert!(Dimensions::parse(r#"dimensions = ["month", "month"]"#).is_err());
    }

    #[test]
    fn empty_list_is_rejected() {
        assert!(Dimensions::parse("dimensions = []").is_err());
    }

    #[test]
    fn bucket_size_is_read() {
        assert_eq!(Dimensions::default().elo_bucket_size(), Some(200));
        let d = Dimensions::parse("dimensions = [\"month\"]\n[options]\nelo_bucket_size = 100").unwrap();
        assert_eq!(d.elo_bucket_size(), Some(100));
    }

    #[test]
    fn options_section_is_optional() {
        let d = Dimensions::parse(r#"dimensions = ["month"]"#).unwrap();
        assert_eq!(d.elo_bucket_size(), None);
    }

    #[test]
    fn zero_bucket_size_is_rejected() {
        let text = "dimensions = [\"month\"]\n[options]\nelo_bucket_size = 0";
        assert!(Dimensions::parse(text).is_err());
    }

    #[test]
    fn default_set_in_any_order_is_default() {
        let d = Dimensions::parse(
            r#"dimensions = ["black_bucket", "white_bucket", "eco_group", "month"]"#,
        )
        .unwrap();
        assert!(d.is_default());
        assert!(!Dimensions::parse(r#"dimensions = ["month"]"#).unwrap().is_default());
    }
}