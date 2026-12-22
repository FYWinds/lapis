//! An icon that turns into another one when it changes.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, Effect, ElementId, Hsla, IntoElement, LineCap, LineJoin, PathBuilder,
    PathStyle, Pixels, Point, RenderOnce, StrokeOptions, Window, canvas, div, point, prelude::*,
    px, with_effect,
};
use gpui_base::Easing;
use kurbo::{BezPath, ParamCurve as _, ParamCurveArclen as _, PathSeg};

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
            Self::Replace => "替换",
            Self::Blur => "模糊",
            Self::Draw => "描线",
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

    /// From the change until everything has come to rest.
    fn length(self) -> Duration {
        Duration::from_millis(match self {
            Self::Replace => 340,
            Self::Blur => 200,
            Self::Draw => 470,
        })
    }
}

/// Lucide draws on a square of this side, with lines this thick.
const GRID: f32 = 24.;
const LINE: f32 = 2.;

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

/// How far each line of an icon is drawn, from 0 to 1.
type Drawn = Vec<f32>;

/// Paints the lines of an icon, each as far as it is drawn.
fn paint_strokes(
    strokes: &[Stroke],
    drawn: &[f32],
    bounds: Bounds<Pixels>,
    color: Hsla,
    window: &mut Window,
) {
    let scale = bounds.size.width.as_f32() / GRID;
    let place = |at: kurbo::Point| -> Point<Pixels> {
        bounds.origin + point(px(at.x as f32 * scale), px(at.y as f32 * scale))
    };
    for (stroke, &drawn) in strokes.iter().zip(drawn) {
        if drawn <= 0. {
            continue;
        }
        let mut left = stroke.length * f64::from(drawn.min(1.));
        let mut path = PathBuilder::default().with_style(PathStyle::Stroke(StrokeOptions {
            line_width: LINE * scale,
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
            // A line fades in with its first stretch.
            window.paint_path(path, color.opacity((drawn / 0.12).min(1.)));
        }
    }
}

/// An icon on screen, coming or going.
struct Layer {
    icon: IconName,
    born: Instant,
    /// The icon it came after.
    after: Option<IconName>,
    /// Since when it is leaving, how visible it was then, and for what.
    left: Option<(Instant, f32, IconName)>,
}

/// How a layer looks at one moment.
#[derive(Debug, Clone, PartialEq)]
enum Look {
    Still,
    Moved {
        opacity: f32,
        scale: f32,
        blur: f32,
        rise: f32,
    },
    Drawn(Drawn),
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

/// Whether two icons share enough lines for the others to be drawn around
/// them, and which lines of `of` they are.
fn shared(of: &[Stroke], with: &[Stroke]) -> Option<Vec<bool>> {
    let both: Vec<bool> = of
        .iter()
        .map(|stroke| with.iter().any(|other| other.source == stroke.source))
        .collect();
    (both.iter().filter(|&&both| both).count() >= 2).then_some(both)
}

/// The look of an icon this many milliseconds after it began to come in.
fn coming(style: MorphStyle, icon: &[Stroke], after: &[Stroke], since: f32) -> Look {
    match style {
        MorphStyle::Blur => {
            let done = step(since, 0., 200., motion::EMPHASIZED_OUT);
            Look::Moved {
                opacity: done,
                scale: 0.9 + 0.1 * done,
                blur: 3. * (1. - done),
                rise: 0.,
            }
        }
        MorphStyle::Draw => Look::Drawn(
            (0..icon.len())
                .map(|index| {
                    let delay = 130. + index as f32 * 22.;
                    step(since, delay, 250., motion::EMPHASIZED_OUT)
                })
                .collect(),
        ),
        MorphStyle::Replace => match shared(icon, after) {
            Some(both) => Look::Drawn(
                both.into_iter()
                    .map(|both| {
                        if both {
                            1.
                        } else {
                            step(since, 40., 300., motion::EMPHASIZED_OUT)
                        }
                    })
                    .collect(),
            ),
            None => {
                // In from 0.6, a little too far, and back.
                let at = ((since - 60.) / 280.).clamp(0., 1.);
                let part = |from: f32, to: f32| {
                    let t = ((at - from) / (to - from)).clamp(0., 1.);
                    t * t * (3. - 2. * t)
                };
                let grown = part(0., 0.55);
                Look::Moved {
                    opacity: grown,
                    scale: 0.6 + 0.5 * grown - 0.12 * part(0.55, 0.8) + 0.02 * part(0.8, 1.),
                    blur: 2. * (1. - grown),
                    rise: -1.5 * (1. - grown),
                }
            }
        },
    }
}

/// The look of an icon this many milliseconds after it began to leave; `None`
/// once it is gone. `seen` is how much of it there was to begin with.
fn leaving(
    style: MorphStyle,
    icon: &[Stroke],
    next: &[Stroke],
    seen: f32,
    since: f32,
) -> Option<Look> {
    match style {
        MorphStyle::Blur => {
            let gone = step(since, 0., 200., motion::EMPHASIZED_OUT);
            (since < 200.).then_some(Look::Moved {
                opacity: seen * (1. - gone),
                scale: 1. - 0.1 * gone,
                blur: 3. * gone,
                rise: 0.,
            })
        }
        MorphStyle::Draw => {
            let last = 170. + 12. * icon.len() as f32;
            (since < last).then(|| {
                Look::Drawn(
                    (0..icon.len())
                        .map(|index| seen * (1. - step(since, index as f32 * 12., 170., OUT)))
                        .collect(),
                )
            })
        }
        MorphStyle::Replace => match shared(icon, next) {
            // The new icon draws the lines that stay.
            Some(both) => (since < 200.).then(|| {
                Look::Drawn(
                    both.into_iter()
                        .map(|both| {
                            if both {
                                0.
                            } else {
                                seen * (1. - step(since, 0., 200., OUT))
                            }
                        })
                        .collect(),
                )
            }),
            None => {
                let gone = step(since, 0., 170., OUT);
                (since < 170.).then_some(Look::Moved {
                    opacity: seen * (1. - gone),
                    scale: 1. - 0.4 * gone,
                    blur: 2. * gone,
                    rise: 1.5 * gone,
                })
            }
        },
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
        let still = || Icon::new(icon).size(self.size).color(self.color);
        match look {
            Look::Still => still().into_any_element(),
            Look::Moved {
                opacity,
                scale,
                blur,
                rise,
            } => with_effect(
                div().size(self.size).child(still()),
                Effect::new()
                    .opacity(opacity)
                    .scale(scale)
                    .blur(px(blur))
                    .translate(point(px(0.), px(rise))),
            )
            .into_any_element(),
            Look::Drawn(drawn) => {
                let color = self.color;
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        paint_strokes(&strokes(icon), &drawn, bounds, color, window);
                    },
                )
                .size(self.size)
                .into_any_element()
            }
        }
    }
}

impl RenderOnce for MorphIcon {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let icon = self.icon;
        let layers = window
            .use_keyed_state(self.id.clone(), cx, |_, _| {
                let first = Layer {
                    icon,
                    born: Instant::now() - Duration::from_secs(1),
                    after: None,
                    left: None,
                };
                Rc::new(RefCell::new(vec![first]))
            })
            .read(cx)
            .clone();
        let mut layers = layers.borrow_mut();
        let now = Instant::now();
        let length = self.style.length();
        let millis = |since: Instant| (now - since).as_secs_f32() * 1000.;

        let current = layers.last().map(|layer| layer.icon);
        if current != Some(icon) {
            if let Some(last) = layers.last_mut() {
                // Half arrived, it leaves from there.
                let seen = (millis(last.born) / length.as_secs_f32() / 1000.).min(1.);
                last.left = Some((now, seen, icon));
            }
            layers.push(Layer {
                icon,
                born: now,
                after: current,
                left: None,
            });
        }
        if cx.reduce_motion() {
            let past = layers.len() - 1;
            layers.drain(..past);
        }

        let mut shown = Vec::with_capacity(layers.len());
        layers.retain(|layer| {
            let look = match (layer.left, layer.after) {
                (Some((since, seen, next)), _) => leaving(
                    self.style,
                    &strokes(layer.icon),
                    &strokes(next),
                    seen,
                    millis(since),
                ),
                (None, Some(after)) if now - layer.born < length && !cx.reduce_motion() => {
                    Some(coming(
                        self.style,
                        &strokes(layer.icon),
                        &strokes(after),
                        millis(layer.born),
                    ))
                }
                (None, _) => Some(Look::Still),
            };
            let stays = look.is_some();
            shown.extend(look.map(|look| (layer.icon, look)));
            stays
        });
        if shown.iter().any(|(_, look)| *look != Look::Still) {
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

    #[test]
    fn repeating_one_only_draws_the_one() {
        let (all, one) = (strokes(IconName::Repeat), strokes(IconName::RepeatOne));
        let Look::Drawn(start) = coming(MorphStyle::Replace, &one, &all, 0.) else {
            panic!("the arrows stay where they are");
        };
        assert_eq!(start, [1., 1., 1., 1., 0.]);
        assert_eq!(shared(&strokes(IconName::Shuffle), &one), None);
    }

    #[test]
    fn every_change_ends_with_the_new_icon_whole_and_the_old_one_gone() {
        for style in MorphStyle::ALL {
            let end = style.length().as_secs_f32() * 1000.;
            for pair in MODES.windows(2) {
                let (old, new) = (strokes(pair[0]), strokes(pair[1]));
                assert_eq!(leaving(style, &old, &new, 1., end), None);
                match coming(style, &new, &old, end) {
                    Look::Drawn(drawn) => assert!(drawn.iter().all(|&drawn| drawn > 0.999)),
                    Look::Moved {
                        opacity,
                        scale,
                        blur,
                        rise,
                    } => {
                        assert_eq!((opacity, blur, rise.abs()), (1., 0., 0.));
                        assert!((scale - 1.).abs() < 1e-5, "{scale}");
                    }
                    Look::Still => {}
                }
            }
        }
    }
}
