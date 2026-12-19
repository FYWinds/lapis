//! Every experiment of the client, in one file so the list can be reviewed.
//!
//! To add one: declare it here with [`experiment!`](crate::experiment) and add
//! it to [`ALL`]. To end one: delete the declaration, its entry in [`ALL`], and
//! the code of the treatments that lost.

use crate::{Experiment, Treatment, experiment};

experiment! {
    /// Height of a track row in track lists.
    pub enum TrackRowDensity {
        id: "track-row-density",
        title: "歌曲行密度",
        description: "歌曲列表每一行的高度",
        created: "2026-12-18",
        review_by: "2027-03-01",
        remove_when: "歌单页定稿、行高确定之后",
        treatments: {
            Comfortable = "comfortable" => "宽松：56 px，带封面",
            Compact = "compact" => "紧凑：40 px，不带封面",
        },
    }
}

pub static ALL: &[&Experiment] = &[TrackRowDensity::EXPERIMENT];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn declarations_are_well_formed() {
        assert_eq!(crate::validate(ALL), Vec::<String>::new());
    }

    /// Fails from an experiment's `review_by` date on: decide it and delete
    /// it, or move the date with a reason.
    #[test]
    fn no_experiment_is_past_its_review_date() {
        let overdue: Vec<_> = crate::stale(ALL, &crate::today())
            .iter()
            .map(|e| e.id)
            .collect();
        assert_eq!(overdue, Vec::<&str>::new());
    }
}
