//! Experiments: temporary switches between alternative behaviours.
//!
//! An experiment is declared in code with [`experiment!`] and listed in
//! [`registry::ALL`]. Code asks [`Experiments::get`] which treatment is active.
//! The answer is the local override if one is set, otherwise the first
//! treatment, which is the default. A layer for remotely supplied assignments
//! would sit between those two in [`Experiments::active`]; none exists.
//!
//! An experiment is meant to be deleted. Each one states the condition for its
//! removal and a date after which [`stale`] reports it, so a forgotten switch
//! fails the test of the registry instead of staying in the code.
//!
//! Experiments are not user settings and not debug switches: a setting is a
//! lasting choice of the user, a debug switch only exists in development builds.

pub mod registry;

use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// One treatment of an experiment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TreatmentInfo {
    /// Stable identifier, stored in the override file.
    pub id: &'static str,
    /// What this treatment does, shown in the override panel.
    pub label: &'static str,
}

/// The declaration of an experiment.
#[derive(Debug, PartialEq, Eq)]
pub struct Experiment {
    /// Stable identifier, stored in the override file.
    pub id: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    /// `YYYY-MM-DD`.
    pub created: &'static str,
    /// `YYYY-MM-DD`. From this day on [`stale`] reports the experiment.
    pub review_by: &'static str,
    /// The condition under which the experiment is deleted from the code.
    pub remove_when: &'static str,
    /// At least two; the first is the default.
    pub treatments: &'static [TreatmentInfo],
}

/// The typed side of an experiment: an enum with one variant per treatment.
/// Implemented by [`experiment!`].
pub trait Treatment: Copy + 'static {
    const EXPERIMENT: &'static Experiment;
    /// In the order of `EXPERIMENT.treatments`.
    const VARIANTS: &'static [Self];
}

/// Declares an experiment as an enum. The first treatment is the default.
///
/// ```
/// lapis_experiments::experiment! {
///     /// Which greeting the start page shows.
///     pub enum Greeting {
///         id: "greeting",
///         title: "Greeting",
///         description: "Wording of the greeting on the start page",
///         created: "2026-12-18",
///         review_by: "2027-03-01",
///         remove_when: "a wording is chosen",
///         treatments: {
///             Plain = "plain" => "Hello",
///             Warm = "warm" => "Welcome back",
///         },
///     }
/// }
/// ```
#[macro_export]
macro_rules! experiment {
    (
        $(#[$meta:meta])*
        $vis:vis enum $name:ident {
            id: $id:literal,
            title: $title:literal,
            description: $description:literal,
            created: $created:literal,
            review_by: $review_by:literal,
            remove_when: $remove_when:literal,
            treatments: {
                $($variant:ident = $treatment_id:literal => $label:literal),+ $(,)?
            } $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        $vis enum $name {
            $($variant),+
        }

        impl $crate::Treatment for $name {
            const EXPERIMENT: &'static $crate::Experiment = &$crate::Experiment {
                id: $id,
                title: $title,
                description: $description,
                created: $created,
                review_by: $review_by,
                remove_when: $remove_when,
                treatments: &[
                    $($crate::TreatmentInfo { id: $treatment_id, label: $label }),+
                ],
            };
            const VARIANTS: &'static [Self] = &[$(Self::$variant),+];
        }
    };
}

/// Where the active treatment of an experiment comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Default,
    Override,
}

#[derive(Debug, PartialEq, Eq)]
pub enum OverrideError {
    UnknownExperiment(String),
    UnknownTreatment {
        experiment: &'static str,
        treatment: String,
    },
}

impl fmt::Display for OverrideError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownExperiment(id) => write!(f, "unknown experiment `{id}`"),
            Self::UnknownTreatment {
                experiment,
                treatment,
            } => {
                write!(
                    f,
                    "experiment `{experiment}` has no treatment `{treatment}`"
                )
            }
        }
    }
}

impl std::error::Error for OverrideError {}

/// The registered experiments and the local overrides.
pub struct Experiments {
    registry: &'static [&'static Experiment],
    /// Experiment id to index into its treatments.
    overrides: BTreeMap<&'static str, usize>,
    path: Option<PathBuf>,
}

impl Experiments {
    /// No overrides: every experiment is at its default.
    pub fn new(registry: &'static [&'static Experiment]) -> Self {
        Self {
            registry,
            overrides: BTreeMap::new(),
            path: None,
        }
    }

    /// Reads overrides from `path`; [`save`](Self::save) writes back to it.
    ///
    /// A missing file means no overrides. Entries naming an experiment or
    /// treatment that no longer exists are dropped and returned, so a deleted
    /// experiment does not leave the file unreadable.
    pub fn load(
        registry: &'static [&'static Experiment],
        path: &Path,
    ) -> io::Result<(Self, Vec<OverrideError>)> {
        let mut this = Self {
            registry,
            overrides: BTreeMap::new(),
            path: Some(path.to_owned()),
        };
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok((this, Vec::new())),
            Err(err) => return Err(err),
        };
        let file: serde_json::Value = serde_json::from_str(&text)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        let mut dropped = Vec::new();
        if let Some(overrides) = file.get("overrides").and_then(|v| v.as_object()) {
            for (experiment, treatment) in overrides {
                if let Err(err) =
                    this.set_override(experiment, treatment.as_str().unwrap_or_default())
                {
                    dropped.push(err);
                }
            }
        }
        Ok((this, dropped))
    }

    pub fn registry(&self) -> &'static [&'static Experiment] {
        self.registry
    }

    /// The active treatment of `T`'s experiment.
    pub fn get<T: Treatment>(&self) -> T {
        T::VARIANTS[self.active(T::EXPERIMENT).0]
    }

    /// Index of the active treatment and where it comes from.
    pub fn active(&self, experiment: &Experiment) -> (usize, Source) {
        match self.overrides.get(experiment.id) {
            Some(&index) => (index, Source::Override),
            None => (0, Source::Default),
        }
    }

    pub fn set_override(&mut self, experiment: &str, treatment: &str) -> Result<(), OverrideError> {
        let found = self
            .registry
            .iter()
            .find(|e| e.id == experiment)
            .ok_or_else(|| OverrideError::UnknownExperiment(experiment.to_owned()))?;
        let index = found
            .treatments
            .iter()
            .position(|t| t.id == treatment)
            .ok_or_else(|| OverrideError::UnknownTreatment {
                experiment: found.id,
                treatment: treatment.to_owned(),
            })?;
        self.overrides.insert(found.id, index);
        Ok(())
    }

    pub fn clear_override(&mut self, experiment: &str) {
        self.overrides.remove(experiment);
    }

    pub fn clear_overrides(&mut self) {
        self.overrides.clear();
    }

    pub fn has_overrides(&self) -> bool {
        !self.overrides.is_empty()
    }

    /// `(experiment id, active treatment id)` for every registered experiment.
    pub fn snapshot(&self) -> Vec<(&'static str, &'static str)> {
        self.registry
            .iter()
            .map(|e| (e.id, e.treatments[self.active(e).0].id))
            .collect()
    }

    /// Writes the overrides to the file given to [`load`](Self::load).
    /// Does nothing when there is no file.
    pub fn save(&self) -> io::Result<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let overrides: serde_json::Map<String, serde_json::Value> = self
            .registry
            .iter()
            .filter_map(|e| {
                let index = *self.overrides.get(e.id)?;
                Some((e.id.to_owned(), e.treatments[index].id.into()))
            })
            .collect();
        let text = serde_json::to_string_pretty(&serde_json::json!({ "overrides": overrides }))
            .expect("a map of strings serializes");
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, text + "\n")
    }
}

/// Problems in the declarations of `registry`; empty when it is well formed.
pub fn validate(registry: &[&Experiment]) -> Vec<String> {
    let mut problems = Vec::new();
    for (i, e) in registry.iter().enumerate() {
        if e.id.is_empty() || registry[..i].iter().any(|other| other.id == e.id) {
            problems.push(format!("`{}`: id is empty or used twice", e.id));
        }
        if e.treatments.len() < 2 {
            problems.push(format!("`{}`: needs at least two treatments", e.id));
        }
        for (j, t) in e.treatments.iter().enumerate() {
            if t.id.is_empty() || e.treatments[..j].iter().any(|other| other.id == t.id) {
                problems.push(format!(
                    "`{}`: treatment id `{}` is empty or used twice",
                    e.id, t.id
                ));
            }
        }
        if !is_date(e.created) || !is_date(e.review_by) {
            problems.push(format!(
                "`{}`: created and review_by must be YYYY-MM-DD",
                e.id
            ));
        } else if e.review_by <= e.created {
            problems.push(format!("`{}`: review_by must be after created", e.id));
        }
        if e.remove_when.trim().is_empty() {
            problems.push(format!("`{}`: remove_when is empty", e.id));
        }
    }
    problems
}

/// The experiments whose `review_by` is `today` (`YYYY-MM-DD`) or earlier.
pub fn stale<'a>(registry: &[&'a Experiment], today: &str) -> Vec<&'a Experiment> {
    registry
        .iter()
        .copied()
        .filter(|e| e.review_by <= today)
        .collect()
}

/// Today's date in UTC as `YYYY-MM-DD`.
pub fn today() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    date_from_days((seconds / 86_400) as i64)
}

fn is_date(text: &str) -> bool {
    let bytes = text.as_bytes();
    let digits = |range: std::ops::Range<usize>| bytes[range].iter().all(u8::is_ascii_digit);
    if bytes.len() != 10
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || !digits(0..4)
        || !digits(5..7)
        || !digits(8..10)
    {
        return false;
    }
    let month: u32 = text[5..7].parse().unwrap_or(0);
    let day: u32 = text[8..10].parse().unwrap_or(0);
    (1..=12).contains(&month) && (1..=31).contains(&day)
}

/// Days since 1970-01-01 to a proleptic Gregorian date.
fn date_from_days(days: i64) -> String {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    experiment! {
        enum Density {
            id: "density",
            title: "Density",
            description: "Row height",
            created: "2026-12-18",
            review_by: "2027-03-01",
            remove_when: "a height is chosen",
            treatments: {
                Roomy = "roomy" => "56 px",
                Tight = "tight" => "40 px",
                Tiny = "tiny" => "32 px",
            },
        }
    }

    experiment! {
        enum Order {
            id: "order",
            title: "Order",
            description: "Sort order",
            created: "2026-11-01",
            review_by: "2026-12-01",
            remove_when: "never mind",
            treatments: {
                Newest = "newest" => "Newest first",
                Oldest = "oldest" => "Oldest first",
            },
        }
    }

    static REGISTRY: &[&Experiment] = &[Density::EXPERIMENT, Order::EXPERIMENT];

    fn temp_file(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("lapis-experiments-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("nested").join("experiments.json")
    }

    #[test]
    fn default_is_the_first_treatment_until_overridden() {
        let mut experiments = Experiments::new(REGISTRY);
        assert_eq!(experiments.get::<Density>(), Density::Roomy);
        assert_eq!(
            experiments.active(Density::EXPERIMENT),
            (0, Source::Default)
        );

        experiments.set_override("density", "tiny").unwrap();
        assert_eq!(experiments.get::<Density>(), Density::Tiny);
        assert_eq!(
            experiments.active(Density::EXPERIMENT),
            (2, Source::Override)
        );
        assert_eq!(experiments.get::<Order>(), Order::Newest);

        experiments.clear_override("density");
        assert_eq!(experiments.get::<Density>(), Density::Roomy);
    }

    #[test]
    fn override_of_something_unknown_is_refused() {
        let mut experiments = Experiments::new(REGISTRY);
        assert_eq!(
            experiments.set_override("gone", "x"),
            Err(OverrideError::UnknownExperiment("gone".into()))
        );
        assert_eq!(
            experiments.set_override("density", "huge"),
            Err(OverrideError::UnknownTreatment {
                experiment: "density",
                treatment: "huge".into()
            })
        );
        assert!(!experiments.has_overrides());
    }

    #[test]
    fn overrides_survive_save_and_load() {
        let path = temp_file("roundtrip");
        let (mut experiments, dropped) = Experiments::load(REGISTRY, &path).unwrap();
        assert!(dropped.is_empty());
        experiments.set_override("order", "oldest").unwrap();
        experiments.save().unwrap();

        let (reloaded, dropped) = Experiments::load(REGISTRY, &path).unwrap();
        assert!(dropped.is_empty());
        assert_eq!(reloaded.get::<Order>(), Order::Oldest);
        assert_eq!(
            reloaded.snapshot(),
            vec![("density", "roomy"), ("order", "oldest")]
        );
    }

    #[test]
    fn load_drops_entries_for_deleted_experiments_and_keeps_the_rest() {
        let path = temp_file("dropped");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"{"overrides":{"density":"tight","removed":"a","order":"sideways"}}"#,
        )
        .unwrap();

        let (experiments, mut dropped) = Experiments::load(REGISTRY, &path).unwrap();
        // The order follows the JSON map, which depends on a serde_json feature.
        dropped.sort_by_key(|err| err.to_string());
        assert_eq!(experiments.get::<Density>(), Density::Tight);
        assert_eq!(experiments.get::<Order>(), Order::Newest);
        assert_eq!(
            dropped,
            vec![
                OverrideError::UnknownTreatment {
                    experiment: "order",
                    treatment: "sideways".into()
                },
                OverrideError::UnknownExperiment("removed".into()),
            ]
        );
    }

    #[test]
    fn load_reports_a_file_that_is_not_json() {
        let path = temp_file("broken");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{ not json").unwrap();
        let err = Experiments::load(REGISTRY, &path).err().expect("must fail");
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn stale_starts_on_the_review_date() {
        let ids = |today: &str| {
            stale(REGISTRY, today)
                .iter()
                .map(|e| e.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids("2026-11-30"), Vec::<&str>::new());
        assert_eq!(ids("2026-12-01"), vec!["order"]);
        assert_eq!(ids("2027-03-01"), vec!["density", "order"]);
    }

    #[test]
    fn validate_names_each_problem() {
        static SINGLE: Experiment = Experiment {
            id: "density",
            title: "",
            description: "",
            created: "2026-13-01",
            review_by: "2026-12-01",
            remove_when: " ",
            treatments: &[TreatmentInfo {
                id: "only",
                label: "",
            }],
        };
        static BACKWARDS: Experiment = Experiment {
            id: "backwards",
            title: "",
            description: "",
            created: "2026-12-18",
            review_by: "2026-12-18",
            remove_when: "x",
            treatments: &[
                TreatmentInfo { id: "a", label: "" },
                TreatmentInfo { id: "a", label: "" },
            ],
        };
        assert!(validate(REGISTRY).is_empty());
        let problems = validate(&[Density::EXPERIMENT, &SINGLE, &BACKWARDS]);
        assert_eq!(
            problems,
            vec![
                "`density`: id is empty or used twice",
                "`density`: needs at least two treatments",
                "`density`: created and review_by must be YYYY-MM-DD",
                "`density`: remove_when is empty",
                "`backwards`: treatment id `a` is empty or used twice",
                "`backwards`: review_by must be after created",
            ]
        );
    }

    #[test]
    fn dates_from_day_numbers() {
        assert_eq!(date_from_days(0), "1970-01-01");
        assert_eq!(date_from_days(19_723), "2024-01-01");
        assert_eq!(date_from_days(19_782), "2024-02-29");
        assert_eq!(date_from_days(20_805), "2026-12-18");
        assert_eq!(date_from_days(-1), "1969-12-31");
    }
}
