//! What time it is for whoever looks at the pages.

use jiff::Timestamp;

#[cfg(feature = "devtools")]
static AHEAD: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

/// How far a development build pretends that the clock has run on.
#[cfg(feature = "devtools")]
pub fn set_ahead(ahead: jiff::SignedDuration) {
    AHEAD.store(ahead.as_secs(), std::sync::atomic::Ordering::Relaxed);
}

pub fn now() -> Timestamp {
    let now = Timestamp::now();
    #[cfg(feature = "devtools")]
    let now = {
        let ahead = AHEAD.load(std::sync::atomic::Ordering::Relaxed);
        now.saturating_add(jiff::SignedDuration::from_secs(ahead))
            .unwrap_or(now)
    };
    now
}
