//! All experiments of the client, in one file so that the list is easy to
//! review.
//!
//! To add one, declare it here with [`experiment!`](crate::experiment) and add
//! it to [`ALL`]. To remove one, delete the declaration, its entry in [`ALL`],
//! and the code of the treatments that were not chosen.

use crate::Experiment;

pub static ALL: &[&Experiment] = &[];

#[cfg(test)]
mod tests {
    use super::*;

    /// Fails from an experiment's `review_by` date on. Either choose a treatment
    /// and delete the experiment, or postpone the date and give a reason.
    #[test]
    fn experiments_are_well_formed_and_none_is_past_its_review_date() {
        assert_eq!(crate::validate(ALL), Vec::<String>::new());
        assert_eq!(
            crate::stale(ALL, &crate::today()),
            Vec::<&Experiment>::new()
        );
    }
}
