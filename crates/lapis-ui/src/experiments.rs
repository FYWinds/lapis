use gpui::{App, Global};
use lapis_experiments::{Experiments, Treatment};

/// The experiments of the running client.
pub struct ActiveExperiments(pub Experiments);

impl Global for ActiveExperiments {}

pub trait ExperimentsExt {
    /// The active treatment of `T`'s experiment.
    fn experiment<T: Treatment>(&self) -> T;
}

impl ExperimentsExt for App {
    fn experiment<T: Treatment>(&self) -> T {
        self.global::<ActiveExperiments>().0.get()
    }
}
