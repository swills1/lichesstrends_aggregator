// src/dimensions.rs
// Which PGN-derived fields the aggregator groups by, and in what order.
// The list is the `dimensions` setting in config.toml (see config.rs).

use anyhow::bail;
use serde::Deserialize;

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

    /// Name used in config.toml, the CSV header and the database column.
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

/// The chosen dimensions, in output order.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(try_from = "Vec<String>")]
pub struct Dimensions {
    list: Vec<Dimension>,
}

impl Dimensions {
    pub fn list(&self) -> &[Dimension] {
        &self.list
    }

    pub fn names(&self) -> Vec<&'static str> {
        self.list.iter().map(|d| d.name()).collect()
    }

    /// True when the same dimensions as the built-in default are chosen
    /// (in any order). Those go to the original `aggregates` table.
    pub fn is_default(&self) -> bool {
        let default = Dimensions::default();
        self.list.len() == default.list.len()
            && self.list.iter().all(|d| default.list.contains(d))
    }

    /// Check a list of names and turn it into dimensions.
    pub fn from_names<S: AsRef<str>>(names: &[S]) -> anyhow::Result<Self> {
        let mut list: Vec<Dimension> = Vec::new();
        for name in names {
            let name = name.as_ref();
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
        Ok(Dimensions { list })
    }
}

/// Lets serde read the `dimensions` list straight into `Config`.
impl TryFrom<Vec<String>> for Dimensions {
    type Error = anyhow::Error;

    fn try_from(names: Vec<String>) -> anyhow::Result<Self> {
        Self::from_names(&names)
    }
}

/// The built-in default. Must match config.example.toml (a test checks this).
impl Default for Dimensions {
    fn default() -> Self {
        Dimensions {
            list: vec![
                Dimension::Month,
                Dimension::EcoGroup,
                Dimension::WhiteBucket,
                Dimension::BlackBucket,
            ],
        }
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
        let d = Dimensions::from_names(&["speed", "month"]).unwrap();
        assert_eq!(d.names(), ["speed", "month"]);
    }

    #[test]
    fn unknown_name_is_rejected() {
        let err = Dimensions::from_names(&["mnth"]).unwrap_err();
        assert!(err.to_string().contains("unknown dimension"));
    }

    #[test]
    fn duplicate_is_rejected() {
        assert!(Dimensions::from_names(&["month", "month"]).is_err());
    }

    #[test]
    fn empty_list_is_rejected() {
        assert!(Dimensions::from_names::<&str>(&[]).is_err());
    }

    #[test]
    fn default_set_in_any_order_is_default() {
        let d = Dimensions::from_names(&["black_bucket", "white_bucket", "eco_group", "month"])
            .unwrap();
        assert!(d.is_default());
        assert!(!Dimensions::from_names(&["month"]).unwrap().is_default());
    }
}
