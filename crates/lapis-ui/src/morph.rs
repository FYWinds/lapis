//! An icon that turns into another one when it changes.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    AnyElement, App, Bounds, Effect, ElementId, Hsla, IntoElement, LineCap, LineJoin, PathBuilder,
    PathStyle, Pixels, Point, RenderOnce, StrokeOptions, Window, canvas, div, point, prelude::*,
    px, with_effect,
};
use gpui_base::Easing;
use kurbo::{BezPath, ParamCurve as _, ParamCurveArclen as _, PathSeg};

use crate::text::parts as text;
use crate::{Icon, IconName, motion};

/// How a [`MorphIcon`] gets from one icon to the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MorphStyle {
    /// Lines both icons have stay where they are and only the rest is drawn
    /// or taken back. Without such lines the old icon sinks away while the new
    /// one springs in.
    #[default]
    Replace,
    /// Both at once, blurred halfway.
    Blur,
    /// The old lines are taken back along their paths and the new ones drawn.
    Draw,
}

impl MorphStyle {
    pub const ALL: [Self; 3] = [Self::Replace, Self::Blur, Self::Draw];

    pub fn name(self) -> &'static str {
        match self {
            Self::Replace => text::morph_replace(),
            Self::Blur => text::morph_blur(),
            Self::Draw => text::morph_draw(),
        }
    }

    /// Stable identifier, for storing the choice.
    pub fn id(self) -> &'static str {
        match self {
            Self::Replace => "replace",
            Self::Blur => "blur",
            Self::Draw => "draw",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|style| style.id() == id)
    }
}

/// Lucide draws on a square of this side, with lines this thick.
const GRID: f32 = 24.;
const THICKNESS: f32 = 2.;

/// One line of an icon.
struct Stroke {
    /// The source it was read from, to tell the same line in two icons.
    source: String,
    segments: Vec<(PathSeg, f64)>,
    length: f64,
}

/// The lines of an icon whose drawing consists of paths only, as those of the
/// play modes do.
fn strokes(icon: IconName) -> Vec<Stroke> {
    icon.source()
        .split("<path")
        .skip(1)
        .filter_map(|element| {
            let source = element.split(" d=\"").nth(1)?.split('"').next()?;
            let path = BezPath::from_svg(source).ok()?;
            let segments: Vec<_> = path
                .segments()
                .map(|segment| (segment, segment.arclen(0.01)))
                .collect();
            Some(Stroke {
                length: segments.iter().map(|(_, length)| length).sum(),
                source: source.to_owned(),
                segments,
            })
        })
        .collect()
}

/// One line of an icon at one moment.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Line {
    /// How far it is drawn, from 0 to 1.
    drawn: f32,
    opacity: f32,
}

impl Line {
    const WHOLE: Self = Self {
        drawn: 1.,
        opacity: 1.,
    };
    const NONE: Self = Self {
        drawn: 0.,
        opacity: 0.,
    };

    /// On its way in: it fades in with its first stretch.
    fn drawing(done: f32) -> Self {
        Self {
            drawn: done,
            opacity: (done / 0.12).min(1.),
        }
    }

    /// Taken back along its path, from how it was.
    fn erasing(self, gone: f32) -> Self {
        Self {
            drawn: self.drawn * (1. - gone),
            opacity: self.opacity * (1. - gone),
        }
    }
}

/// Paints the lines of an icon, each as far as it is drawn.
fn paint_strokes(
    strokes: &[Stroke],
    lines: &[Line],
    bounds: Bounds<Pixels>,
    color: Hsla,
    window: &mut Window,
) {
    let scale = bounds.size.width.as_f32() / GRID;
    let place = |at: kurbo::Point| -> Point<Pixels> {
        bounds.origin + point(px(at.x as f32 * scale), px(at.y as f32 * scale))
    };
    for (stroke, line) in strokes.iter().zip(lines) {
        if line.drawn <= 0. {
            continue;
        }
        let mut left = stroke.length * f64::from(line.drawn.min(1.));
        let mut path = PathBuilder::default().with_style(PathStyle::Stroke(StrokeOptions {
            line_width: THICKNESS * scale,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..StrokeOptions::default()
        }));
        let mut end = None;
        for &(segment, length) in &stroke.segments {
            if left <= 0. {
                break;
            }
            let part = if length <= left {
                segment
            } else {
                segment.subsegment(0.0..segment.inv_arclen(left, 0.01))
            };
            left -= length;
            // Another subpath of the same line starts somewhere else.
            if end != Some(part.start()) {
                path.move_to(place(part.start()));
            }
            end = Some(segment.end());
            match part {
                PathSeg::Line(line) => path.line_to(place(line.p1)),
                PathSeg::Quad(curve) => path.curve_to(place(curve.p2), place(curve.p1)),
                PathSeg::Cubic(curve) => {
                    path.cubic_bezier_to(place(curve.p3), place(curve.p1), place(curve.p2));
                }
            }
        }
        if let Ok(path) = path.build() {
            window.paint_path(path, color.opacity(line.opacity));
        }
    }
}

/// How an icon looks at one moment.
#[derive(Debug, Clone, PartialEq)]
struct Look {
    opacity: f32,
    scale: f32,
    blur: f32,
    /// Downwards.
    shift: f32,
    /// Of an icon that is not whole.
    lines: Option<Vec<Line>>,
}

impl Look {
    const STILL: Self = Self {
        opacity: 1.,
        scale: 1.,
        blur: 0.,
        shift: 0.,
        lines: None,
    };

    fn lines(lines: Vec<Line>) -> Self {
        Self {
            lines: Some(lines),
            ..Self::STILL
        }
    }

    /// Between two looks, without their lines.
    fn between(&self, to: &Self, done: f32) -> Self {
        let mix = |from: f32, to: f32| from + (to - from) * done;
        Self {
            opacity: mix(self.opacity, to.opacity),
            scale: mix(self.scale, to.scale),
            blur: mix(self.blur, to.blur),
            shift: mix(self.shift, to.shift),
            lines: self.lines.clone(),
        }
    }

    fn line(&self, index: usize) -> Line {
        self.lines
            .as_ref()
            .and_then(|lines| lines.get(index).copied())
            .unwrap_or(Line::WHOLE)
    }
}

/// Progress of a step that starts `delay` milliseconds in and takes `length`.
fn step(since: f32, delay: f32, length: f32, easing: Easing) -> f32 {
    easing.sample(((since - delay) / length).clamp(0., 1.))
}

const OUT: Easing = Easing::CubicBezier {
    x1: 0.4,
    y1: 0.,
    x2: 1.,
    y2: 1.,
};
const SPRINGING: Easing = Easing::CubicBezier {
    x1: 0.3,
    y1: 0.7,
    x2: 0.4,
    y2: 1.,
};

/// Which lines of `of` are in `with`, too, if there are enough of them for the
/// others to be drawn around them.
fn shared(of: &[Stroke], with: &[Stroke]) -> Option<Vec<bool>> {
    let both: Vec<bool> = of
        .iter()
        .map(|stroke| with.iter().any(|other| other.source == stroke.source))
        .collect();
    (both.iter().filter(|&&both| both).count() >= 2).then_some(both)
}

/// How the icon that was there gives way to the new one. Decided when that
/// comes, by what is on screen then.
#[derive(Debug, Clone, PartialEq)]
enum Change {
    /// Lines both have stay; `old` and `new` say which.
    Around {
        old: Vec<bool>,
        new: Vec<bool>,
    },
    Swap,
    Blur,
    Draw,
}

impl Change {
    fn new(style: MorphStyle, old: &[Stroke], new: &[Stroke], old_is_whole: bool) -> Self {
        match style {
            MorphStyle::Blur => Self::Blur,
            MorphStyle::Draw => Self::Draw,
            MorphStyle::Replace => match (shared(old, new), shared(new, old)) {
                (Some(old), Some(new)) if old_is_whole => Self::Around { old, new },
                _ => Self::Swap,
            },
        }
    }

    /// Milliseconds until the last line of an icon with so many has come.
    fn length(&self, lines: usize) -> f32 {
        match self {
            Self::Around { .. } | Self::Swap => 340.,
            Self::Blur => 200.,
            Self::Draw => 380. + 22. * lines.saturating_sub(1) as f32,
        }
    }

    /// The new icon this many milliseconds after it began to come.
    fn coming(&self, lines: usize, since: f32) -> Look {
        match self {
            Self::Blur => {
                let from = Look {
                    opacity: 0.,
                    scale: 0.9,
                    blur: 3.,
                    ..Look::STILL
                };
                from.between(&Look::STILL, step(since, 0., 200., motion::EMPHASIZED_OUT))
            }
            Self::Draw => {
                let line = |index: usize| {
                    let delay = 130. + index as f32 * 22.;
                    Line::drawing(step(since, delay, 250., motion::EMPHASIZED_OUT))
                };
                Look::lines((0..lines).map(line).collect())
            }
            Self::Around { new, .. } => {
                let drawn = Line::drawing(step(since, 40., 300., motion::EMPHASIZED_OUT));
                let line = |&stays: &bool| if stays { Line::WHOLE } else { drawn };
                Look::lines(new.iter().map(line).collect())
            }
            Self::Swap => {
                // In from 0.6, a little too far, and back.
                let at = |opacity, scale, blur, shift| Look {
                    opacity,
                    scale,
                    blur,
                    shift,
                    lines: None,
                };
                let stops = [
                    (0., at(0., 0.6, 2., -1.5)),
                    (0.55, at(1., 1.1, 0., 0.)),
                    (0.8, at(1., 0.98, 0., 0.)),
                    (1., Look::STILL),
                ];
                let done = step(since, 60., 280., SPRINGING);
                let next = stops.partition_point(|(stop, _)| *stop <= done);
                match (stops.get(next.saturating_sub(1)), stops.get(next)) {
                    (Some((start, from)), Some((end, to))) => {
                        from.between(to, (done - start) / (end - start))
                    }
                    _ => Look::STILL,
                }
            }
        }
    }

    /// The old icon this many milliseconds after it began to leave, from how
    /// it was then; `None` once it is gone.
    fn leaving(&self, from: &Look, lines: usize, since: f32) -> Option<Look> {
        let to = |opacity, scale, blur, shift| Look {
            opacity,
            scale,
            blur,
            shift,
            lines: None,
        };
        match self {
            Self::Blur => (since < 200.).then(|| {
                let gone = step(since, 0., 200., motion::EMPHASIZED_OUT);
                from.between(&to(0., 0.9, 3., 0.), gone)
            }),
            Self::Swap => (since < 170.)
                .then(|| from.between(&to(0., 0.6, 2., 1.5), step(since, 0., 170., OUT))),
            Self::Draw => {
                let last = 170. + 12. * lines.saturating_sub(1) as f32;
                (since < last).then(|| {
                    let line = |index: usize| {
                        let gone = step(since, index as f32 * 12., 170., OUT);
                        from.line(index).erasing(gone)
                    };
                    Look {
                        lines: Some((0..lines).map(line).collect()),
                        ..from.clone()
                    }
                })
            }
            Self::Around { old, .. } => (since < 200.).then(|| {
                let gone = step(since, 0., 200., OUT);
                let line = |(index, &stays): (usize, &bool)| {
                    if stays {
                        // The new icon draws it.
                        Line::NONE
                    } else {
                        from.line(index).erasing(gone)
                    }
                };
                Look {
                    lines: Some(old.iter().enumerate().map(line).collect()),
                    ..from.clone()
                }
            }),
        }
    }
}

/// An icon on screen, coming or going.
struct Layer {
    icon: IconName,
    /// Since when it is coming, if it is not simply there.
    came: Option<(Instant, Rc<Change>)>,
    /// Since when it is leaving, and how it was then.
    left: Option<(Instant, Rc<Change>, Look)>,
}

impl Layer {
    /// `None` once it is gone.
    fn look(&self, lines: usize, now: Instant) -> Option<Look> {
        let millis = |since: Instant| (now - since).as_secs_f32() * 1000. / motion::pace();
        if let Some((since, change, from)) = &self.left {
            return change.leaving(from, lines, millis(*since));
        }
        Some(match &self.came {
            Some((since, change)) if millis(*since) < change.length(lines) => {
                change.coming(lines, millis(*since))
            }
            _ => Look::STILL,
        })
    }
}

/// An icon for a button that goes through several states: given another icon it
/// changes into that one. A change before the last one is over starts from
/// what is on screen.
#[derive(IntoElement)]
pub struct MorphIcon {
    id: ElementId,
    icon: IconName,
    size: Pixels,
    color: Hsla,
    style: MorphStyle,
}

impl MorphIcon {
    pub fn new(id: impl Into<ElementId>, icon: IconName, size: Pixels, color: Hsla) -> Self {
        Self {
            id: id.into(),
            icon,
            size,
            color,
            style: MorphStyle::default(),
        }
    }

    pub fn style(mut self, style: MorphStyle) -> Self {
        self.style = style;
        self
    }

    fn draw(&self, icon: IconName, look: Look) -> AnyElement {
        let Look {
            opacity,
            scale,
            blur,
            shift,
            lines,
        } = look;
        let color = self.color;
        let picture = match lines {
            None => Icon::new(icon)
                .size(self.size)
                .color(color)
                .into_any_element(),
            Some(lines) => canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    paint_strokes(&strokes(icon), &lines, bounds, color, window);
                },
            )
            .size(self.size)
            .into_any_element(),
        };
        if (opacity, scale, blur, shift) == (1., 1., 0., 0.) {
            return picture;
        }
        with_effect(
            div().size(self.size).child(picture),
            Effect::new()
                .opacity(opacity)
                .scale(scale)
                .blur(px(blur))
                .translate(point(px(0.), px(shift))),
        )
        .into_any_element()
    }
}

impl RenderOnce for MorphIcon {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let icon = self.icon;
        let layers = window
            .use_keyed_state(self.id.clone(), cx, |_, _| {
                let first = Layer {
                    icon,
                    came: None,
                    left: None,
                };
                Rc::new(RefCell::new(vec![first]))
            })
            .read(cx)
            .clone();
        let mut layers = layers.borrow_mut();
        let now = Instant::now();
        if let Some(last) = layers.last_mut().filter(|last| last.icon != icon) {
            let (old, new) = (strokes(last.icon), strokes(icon));
            let look = last.look(old.len(), now).unwrap_or(Look::STILL);
            let change = Rc::new(Change::new(self.style, &old, &new, look == Look::STILL));
            last.left = Some((now, change.clone(), look));
            layers.push(Layer {
                icon,
                came: Some((now, change)),
                left: None,
            });
        }
        if cx.reduce_motion() {
            layers.retain(|layer| layer.left.is_none());
            layers.iter_mut().for_each(|layer| layer.came = None);
        }

        let mut shown = Vec::with_capacity(layers.len());
        layers.retain(|layer| {
            let look = layer.look(strokes(layer.icon).len(), now);
            let stays = look.is_some();
            shown.extend(look.map(|look| (layer.icon, look)));
            stays
        });
        if shown.iter().any(|(_, look)| *look != Look::STILL) {
            window.request_animation_frame();
        }
        div().relative().flex_none().size(self.size).children(
            shown
                .into_iter()
                .map(|(icon, look)| div().absolute().inset_0().child(self.draw(icon, look))),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODES: [IconName; 5] = [
        IconName::ListOrdered,
        IconName::Repeat,
        IconName::RepeatOne,
        IconName::Shuffle,
        IconName::HeartPulse,
    ];

    #[test]
    fn every_line_of_the_play_modes_is_read() {
        for icon in MODES {
            let lines = icon.source().matches("<path").count();
            let strokes = strokes(icon);
            assert_eq!(strokes.len(), lines, "{icon:?}");
            assert!(strokes.iter().all(|stroke| stroke.length > 1.), "{icon:?}");
        }
    }

    fn change(style: MorphStyle, old: IconName, new: IconName) -> Change {
        Change::new(style, &strokes(old), &strokes(new), true)
    }

    #[test]
    fn repeating_one_only_draws_the_one() {
        let change = change(MorphStyle::Replace, IconName::Repeat, IconName::RepeatOne);
        let drawn = |since| -> Vec<f32> {
            let lines = change.coming(5, since).lines.unwrap_or_default();
            lines.iter().map(|line| line.drawn).collect()
        };
        assert_eq!(drawn(40.), [1., 1., 1., 1., 0.]);
        let half = drawn(100.);
        assert!(
            half[..4] == [1.; 4] && half[4] > 0.1 && half[4] < 0.95,
            "{half:?}"
        );
    }

    #[test]
    fn swapping_goes_a_little_too_far_and_back() {
        let change = change(MorphStyle::Replace, IconName::RepeatOne, IconName::Shuffle);
        assert_eq!(change, Change::Swap);
        let scales: Vec<f32> = (0..=34)
            .map(|tenth| change.coming(5, tenth as f32 * 10.).scale)
            .collect();
        let most = scales.iter().copied().fold(0., f32::max);
        assert_eq!((scales[0], scales[34]), (0.6, 1.));
        assert!((1.05..=1.1).contains(&most), "{most}");
        assert!(scales.iter().skip(15).any(|&scale| scale < 0.99));
    }

    #[test]
    fn one_that_is_interrupted_leaves_from_where_it_is() {
        for style in MorphStyle::ALL {
            let first = change(style, IconName::Repeat, IconName::RepeatOne);
            let half = first.coming(5, 100.);
            let next = Change::new(
                style,
                &strokes(IconName::RepeatOne),
                &strokes(IconName::Shuffle),
                false,
            );
            let start = next.leaving(&half, 5, 0.);
            let seen = |look: &Look| {
                let lines: Vec<_> = (0..5).map(|index| look.line(index)).collect();
                (look.opacity, look.scale, look.blur, look.shift, lines)
            };
            assert_eq!(start.as_ref().map(seen), Some(seen(&half)), "{style:?}");
        }
    }

    #[test]
    fn every_change_ends_with_the_new_icon_whole_and_the_old_one_gone() {
        for style in MorphStyle::ALL {
            for pair in MODES.windows(2) {
                let (old, new) = (strokes(pair[0]).len(), strokes(pair[1]).len());
                let change = change(style, pair[0], pair[1]);
                let end = change.length(new);
                assert_eq!(change.leaving(&Look::STILL, old, end), None);
                let look = change.coming(new, end);
                assert!((look.scale - 1.).abs() < 1e-4 && look.opacity > 0.999);
                assert!(
                    (0..new).all(|index| look.line(index).drawn > 0.999),
                    "{style:?}"
                );
            }
        }
    }
}
