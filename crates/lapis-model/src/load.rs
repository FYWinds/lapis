use crate::Error;

/// Data loaded by a page, together with the state of the request.
///
/// The two are kept separately so that a page can still show its old content
/// while it refreshes or after a refresh failed.
#[derive(Debug, Clone)]
pub struct Load<T> {
    value: Option<T>,
    phase: Phase,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Phase {
    /// Not requested yet.
    #[default]
    Idle,
    Loading,
    Ready,
    Failed(Error),
}

impl<T> Default for Load<T> {
    fn default() -> Self {
        Self {
            value: None,
            phase: Phase::Idle,
        }
    }
}

impl<T> Load<T> {
    pub fn ready(value: T) -> Self {
        Self {
            value: Some(value),
            phase: Phase::Ready,
        }
    }

    /// Starts with a cached value while a fresh one is being loaded.
    pub fn kept(value: T) -> Self {
        Self {
            value: Some(value),
            phase: Phase::Loading,
        }
    }

    pub fn value(&self) -> Option<&T> {
        self.value.as_ref()
    }

    pub fn value_mut(&mut self) -> Option<&mut T> {
        self.value.as_mut()
    }

    pub fn phase(&self) -> &Phase {
        &self.phase
    }

    pub fn is_loading(&self) -> bool {
        self.phase == Phase::Loading
    }

    /// The error of the last attempt, even if old content is still available.
    pub fn error(&self) -> Option<&Error> {
        match &self.phase {
            Phase::Failed(error) => Some(error),
            _ => None,
        }
    }

    /// Marks a request as started and keeps the current value.
    pub fn begin(&mut self) {
        self.phase = Phase::Loading;
    }

    pub fn finish(&mut self, answer: Result<T, Error>) {
        match answer {
            Ok(value) => *self = Self::ready(value),
            Err(error) => self.phase = Phase::Failed(error),
        }
    }

    /// Resets everything, used when the account changes.
    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ErrorKind;

    #[test]
    fn a_failed_refresh_keeps_the_old_content() {
        let mut load = Load::ready(1);
        load.begin();
        assert_eq!((load.value(), load.is_loading()), (Some(&1), true));

        load.finish(Err(Error::new(ErrorKind::Offline, "")));
        assert_eq!(load.value(), Some(&1));
        assert_eq!(load.error().map(|e| e.kind), Some(ErrorKind::Offline));

        load.finish(Ok(2));
        assert_eq!((load.value(), load.error()), (Some(&2), None));
    }
}
