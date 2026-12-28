//! The size of the capsule and its position above the player bar.

use std::ops::Range;
use std::time::{Duration, Instant};

use lapis_ui::motion::{self, mix};

const CHANGE: Duration = Duration::from_millis(420);

/// A width or height that is animated to its target.
#[derive(Clone, Copy)]
pub struct Stretch {
    from: f32,
    to: f32,
    since: Option<Instant>,
}

impl Stretch {
    pub fn at(length: f32) -> Self {
        Self {
            from: length,
            to: length,
            since: None,
        }
    }

    pub fn value(&self) -> f32 {
        let part = self.since.map_or(1., |since| {
            (motion::passed(since) / CHANGE.as_secs_f32()).min(1.)
        });
        mix(self.from, self.to, motion::EMPHASIZED_OUT.sample(part))
    }

    /// Animates from the current length to `to`. If it gets shorter, the
    /// animation starts after `wait`.
    pub fn change(&mut self, to: f32, wait: Duration) {
        let from = self.value();
        let wait = if to < from {
            motion::paced(wait)
        } else {
            Duration::ZERO
        };
        *self = Self {
            from,
            to,
            since: Some(Instant::now() + wait),
        };
    }

    /// Corrects the target of the current animation, if there is one, without
    /// starting another.
    pub fn correct(&mut self, to: f32) {
        self.to = to;
    }

    /// Returns whether the animation is still running.
    pub fn is_moving(&mut self) -> bool {
        let is_over = |since| motion::passed(since) >= CHANGE.as_secs_f32();
        self.since = self.since.filter(|since| !is_over(*since));
        self.since.is_some()
    }
}

/// Rounds a length in device pixels to an even number, as gpui does with the
/// size of every element. Otherwise its rounding would move an edge.
pub fn even(length: f32) -> f32 {
    (length / 2.).round() * 2.
}

/// Returns the left and right edges of a capsule of this width in `area`, in
/// device pixels. `align` is 0 for the left, 0.5 for the center and 1 for the
/// right. While the width changes, the left edge, the middle or the right edge
/// stays on exactly the same pixel.
pub fn edges(area: Range<f32>, width: f32, align: f32) -> Range<f32> {
    let (start, end) = (area.start.round(), area.end.round());
    let width = even(width.min(end - start - 1.));
    // The width only changes in steps of two, so rounding down never moves the
    // middle.
    let left = start + ((end - start - width) * align).floor();
    left..left + width
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_anchor_stays_on_its_pixel_at_every_width() {
        // The middle of the second area is between two pixels.
        for area in [240_f32..1140., 330.2..1171.4] {
            let (start, end) = (area.start.round(), area.end.round());
            for step in 0..3000 {
                let width = 60. + step as f32 * 0.37;
                let at = |align| edges(area.clone(), width, align);
                let (left, center, right) = (at(0.), at(0.5), at(1.));
                assert_eq!(left.start, start);
                assert_eq!(right.end, end);
                assert_eq!(
                    (center.start + center.end) / 2.,
                    ((start + end) / 2.).floor()
                );
                for edges in [left, center, right] {
                    let shown = edges.end - edges.start;
                    assert!((shown - width.min(end - start)).abs() <= 2.);
                    assert!(edges.start >= start && edges.end <= end);
                }
            }
        }
    }
}
