//! The user's own messages that the list of the service does not contain yet.

use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Sending,
    /// Accepted by the service, which did not return the message. It is part of
    /// the next first page.
    Accepted,
    /// Only sent again if the user asks for it, because it may have arrived.
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outgoing {
    pub number: u64,
    pub text: Arc<str>,
    pub at: i64,
    pub state: State,
}

/// The messages in the order they were sent.
#[derive(Default)]
pub struct Outbox {
    all: Vec<Outgoing>,
    count: u64,
}

impl Outbox {
    pub fn all(&self) -> &[Outgoing] {
        &self.all
    }

    pub fn is_sending(&self) -> bool {
        self.all.iter().any(|it| it.state == State::Sending)
    }

    /// Adds a message that is being sent, and returns its number.
    pub fn add(&mut self, text: Arc<str>, at: i64) -> u64 {
        self.count += 1;
        self.all.push(Outgoing {
            number: self.count,
            text,
            at,
            state: State::Sending,
        });
        self.count
    }

    pub fn set(&mut self, number: u64, state: State) {
        if let Some(outgoing) = self.all.iter_mut().find(|it| it.number == number) {
            outgoing.state = state;
        }
    }

    pub fn remove(&mut self, number: u64) {
        self.all.retain(|it| it.number != number);
    }

    /// Takes out a failed message to send it again. `None` if it did not fail.
    pub fn take_failed(&mut self, number: u64) -> Option<Arc<str>> {
        let is_it = |it: &Outgoing| it.number == number && it.state == State::Failed;
        let at = self.all.iter().position(is_it)?;
        Some(self.all.remove(at).text)
    }

    /// Call when a first page has arrived that was requested after the last
    /// message was accepted.
    pub fn renewed(&mut self) {
        self.all.retain(|it| it.state != State::Accepted);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_failed_messages_are_sent_again_and_only_accepted_ones_are_replaced() {
        let mut outbox = Outbox::default();
        let [first, second, third] = ["1", "2", "3"].map(|text| outbox.add(text.into(), 0));
        assert!(outbox.is_sending());
        outbox.set(first, State::Failed);
        outbox.set(second, State::Accepted);
        assert_eq!(outbox.take_failed(second), None);

        outbox.renewed();
        let left: Vec<_> = outbox.all().iter().map(|it| it.number).collect();
        assert_eq!(left, [first, third]);

        assert_eq!(outbox.take_failed(first).as_deref(), Some("1"));
        assert_eq!(outbox.take_failed(first), None);
        outbox.remove(third);
        assert!(outbox.all().is_empty() && !outbox.is_sending());
    }
}
