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

    /// Fails from an experiment's `review_by` date on: decide it and delete
    /// it, or move the date with a reason.
    #[test]
    fn experiments_are_well_formed_and_none_is_past_its_review_date() {
        assert_eq!(crate::validate(ALL), Vec::<String>::new());
        assert_eq!(
            crate::stale(ALL, &crate::today()),
            Vec::<&Experiment>::new()
        );
    }
}
