use crate::Error;

/// Something a page asks for: what is there to show, and how asking is going.
///
/// The two are apart on purpose. A page that refreshes, or whose refresh
/// failed, still has its old content to show.
#[derive(Debug, Clone)]
pub struct Load<T> {
    value: Option<T>,
    phase: Phase,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Phase {
    /// Nobody asked yet.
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

    /// What was there last time, while it is asked for again.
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

    /// The error of the last attempt, whether or not there is old content.
    pub fn error(&self) -> Option<&Error> {
        match &self.phase {
            Phase::Failed(error) => Some(error),
            _ => None,
        }
    }

    /// Asks (again); what is there stays.
    pub fn begin(&mut self) {
        self.phase = Phase::Loading;
    }

    pub fn finish(&mut self, answer: Result<T, Error>) {
        match answer {
            Ok(value) => *self = Self::ready(value),
            Err(error) => self.phase = Phase::Failed(error),
        }
    }

    /// Forgets everything, for a change of account.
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
