//! Every experiment of the client, in one file so the list can be reviewed.
//!
//! To add one: declare it here with [`experiment!`](crate::experiment) and add
//! it to [`ALL`]. To end one: delete the declaration, its entry in [`ALL`], and
//! the code of the treatments that lost.

use crate::Experiment;

pub static ALL: &[&Experiment] = &[];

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
