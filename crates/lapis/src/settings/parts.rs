//! The controls of the settings. What is changed with them counts at once.

use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Corners, Div, Effect, Entity, FontWeight,
    IntoElement, SharedString, Stateful, Subscription, Window, div, prelude::*, px, with_effect,
};
use lapis_store::Settings;
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, IconName, Segmented, Select, SelectOption, Slider,
    SliderEvent, SliderState, Spinner, Toggle, focus,
};

use super::item::{Field, Item};
use crate::services::services;

/// Changes the settings. Who goes by them hears of it.
pub fn change(cx: &mut App, change: impl FnOnce(&mut Settings)) {
    let preferences = services(cx).engine.preferences();
    preferences.update(|settings| {
        let curve = settings.sound.volume_curve;
        change(settings);
        // Going back to the defaults changes the curve as well.
        settings.keep_loudness(curve);
    });
    let now = preferences.get();
    // Not once somebody is told that they are others: until then whatever is
    // drawn would show what was before.
    services(cx).settings.clone().update(cx, |settings, cx| {
        if *settings != now {
            *settings = now;
            cx.notify();
        }
    });
}

pub fn now(cx: &App) -> Arc<Settings> {
    services(cx).settings.read(cx).clone()
}

fn set<T>(cx: &mut App, field: Field<T>, value: T) {
    change(cx, |settings| (field.set)(settings, value));
}

pub fn switch(id: &'static str, field: Field<bool>, cx: &App) -> Toggle {
    let is_on = *(field.get)(&now(cx));
    Toggle::new(id, is_on).on_change(move |on, _, cx| set(cx, field, on))
}

/// One of a few.
pub fn segments<T: Copy + PartialEq + 'static>(
    id: &'static str,
    choices: &[(T, &'static str)],
    field: Field<T>,
    cx: &App,
) -> Segmented {
    let now = *(field.get)(&now(cx));
    let values: Vec<T> = choices.iter().map(|it| it.0).collect();
    let chosen = values.iter().position(|it| *it == now);
    Segmented::new(id, chosen.unwrap_or(usize::MAX))
        .snug()
        .items(choices.iter().map(|it| it.1))
        .on_change(move |index, _, cx| set(cx, field, values[index]))
}

/// One of many.
pub fn pick<T: Clone + PartialEq + 'static>(
    id: &'static str,
    width: f32,
    choices: impl IntoIterator<Item = (T, SelectOption)>,
    field: Field<T>,
    cx: &App,
) -> Select {
    let (values, options): (Vec<T>, Vec<_>) = choices.into_iter().unzip();
    let now = now(cx);
    let chosen = values.iter().position(|it| it == (field.get)(&now));
    Select::new(id, chosen.unwrap_or(usize::MAX))
        .width(px(width))
        .options(options)
        .on_change(move |index, _, cx| set(cx, field, values[index].clone()))
}

/// A number between two others. The owner keeps it.
pub struct Slide {
    state: Entity<SliderState>,
    field: Field<u8>,
    marks: &'static [f32],
    _following: Subscription,
}

impl Slide {
    pub fn new<T: 'static>(
        (min, max, step): (f32, f32, f32),
        marks: &'static [f32],
        field: Field<u8>,
        cx: &mut Context<T>,
    ) -> Self {
        let value = f32::from(*(field.get)(&now(cx)));
        let state = cx.new(|_| {
            SliderState::new()
                .min(min)
                .max(max)
                .step(step)
                .default_value(value)
        });
        let following = cx.subscribe(&state, move |_, _, event: &SliderEvent, cx| {
            let (SliderEvent::Change(value) | SliderEvent::Release(value)) = event;
            let value = value.end() as u8;
            if *(field.get)(&now(cx)) != value {
                set(cx, field, value);
            }
            cx.notify();
        });
        Self {
            state,
            field,
            marks,
            _following: following,
        }
    }

    /// `said` is the value in words.
    pub fn item(&self, id: &'static str, label: &'static str, said: String) -> Item {
        let (state, field, marks) = (self.state.clone(), self.field, self.marks);
        let draw = move |window: &mut Window, cx: &mut App| {
            // It may have been changed somewhere else.
            let value = f32::from(*(field.get)(&now(cx)));
            if state.read(cx).value().end() != value {
                state.update(cx, |state, cx| state.set_value(value, window, cx));
            }
            let theme = cx.theme();
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(12.))
                .child(
                    div()
                        .w(px(160.))
                        .px(px(7.))
                        .child(Slider::new(&state).large().marks(marks.iter().copied())),
                )
                .child(
                    div()
                        .min_w(px(40.))
                        .text_right()
                        .text_size(theme.text_small)
                        .text_color(theme.text_secondary)
                        .child(said),
                )
        };
        Item::row(id, label, draw).of(field)
    }
}

/// A small button at the end of a line.
pub fn button(
    id: &'static str,
    label: impl Into<SharedString>,
    act: impl Fn(&mut Window, &mut App) + 'static,
) -> Button {
    Button::new(id, label)
        .small()
        .on_click(move |_, window, cx| act(window, cx))
}

/// The same, without a surface, for the line with a title.
pub fn quiet_button(
    id: &'static str,
    label: impl Into<SharedString>,
    icon: IconName,
    act: impl Fn(&mut Window, &mut App) + 'static,
) -> Button {
    button(id, label, act)
        .icon(icon)
        .variant(ButtonVariant::Ghost)
}

/// Says something where others have a control.
pub fn value(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .flex_none()
        .text_color(cx.theme().text_secondary)
        .child(text.into())
}

/// Something is being done.
pub fn busy(text: impl Into<SharedString>, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(6.))
        .text_size(theme.text_small)
        .text_color(theme.text_secondary)
        .child(Spinner::new(px(14.), theme.text_secondary))
        .child(text.into())
}

/// Several things to choose from by a picture of each. `art` draws the inside
/// of a picture; it is clipped to it.
pub struct Picture<T> {
    value: T,
    label: SharedString,
    hint: SharedString,
    art: AnyElement,
    on_enter: Option<Act>,
}

type Act = Box<dyn Fn(&mut Window, &mut App)>;

impl<T> Picture<T> {
    pub fn new(value: T, label: impl Into<SharedString>, art: impl IntoElement) -> Self {
        Self {
            value,
            label: label.into(),
            hint: SharedString::default(),
            art: art.into_any_element(),
            on_enter: None,
        }
    }

    /// A few words under the name.
    pub fn hint(mut self, hint: impl Into<SharedString>) -> Self {
        self.hint = hint.into();
        self
    }

    /// When the pointer comes.
    pub fn on_enter(mut self, act: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_enter = Some(Box::new(act));
        self
    }
}

/// How the pictures are laid out.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Framing {
    /// Each in a frame, three in a line.
    Framed,
    /// Small ones, four in a line, that stand on their card.
    Bare,
}

pub fn pictures<T: Copy + PartialEq + 'static>(
    id: &'static str,
    framing: Framing,
    choices: impl IntoIterator<Item = Picture<T>>,
    field: Field<T>,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    pictures_that(
        id,
        framing,
        choices,
        *(field.get)(&now(cx)),
        move |value, _, cx| set(cx, field, value),
        window,
        cx,
    )
}

/// The same, for what does more than change a setting.
pub fn pictures_that<T: Copy + PartialEq + 'static>(
    id: &'static str,
    framing: Framing,
    choices: impl IntoIterator<Item = Picture<T>>,
    now: T,
    act: impl Fn(T, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let act = std::rc::Rc::new(act);
    let framed = framing == Framing::Framed;
    let cards: Vec<_> = choices
        .into_iter()
        .enumerate()
        .map(|(index, picture)| {
            let handle =
                focus::focus_of(&gpui::ElementId::from((id, index)), window, cx).tab_stop(true);
            let chosen = picture.value == now;
            let theme = cx.theme();
            let ring = lapis_ui::focus_ring(&handle, theme.radius_md, window, cx);
            let theme = cx.theme();
            let (act, value) = (act.clone(), picture.value);
            let (hover, lit) = (theme.hover, theme.text);
            let (accent, border, strong) = (theme.accent, theme.border, theme.border_strong);
            let art = div()
                .w_full()
                .mb(px(if framed { 6. } else { 4. }))
                .when(framed, |art| {
                    // Outside of the picture, which keeps its size.
                    art.relative()
                        .child(
                            div()
                                .absolute()
                                .inset(px(if chosen { -2. } else { -1. }))
                                .rounded(theme.radius_md + px(if chosen { 2. } else { 1. }))
                                .border(px(if chosen { 2. } else { 1. }))
                                .border_color(if chosen { accent } else { border })
                                .when(!chosen, |frame| {
                                    frame.group_hover("picture", move |style| {
                                        style.border_color(strong)
                                    })
                                }),
                        )
                        .rounded(theme.radius_md)
                })
                .child(if framed {
                    // The corners of the picture are round as well.
                    let clip = Effect::new().clip(Corners::all(theme.radius_md));
                    with_effect(picture.art, clip).into_any_element()
                } else {
                    picture.art
                });
            div()
                .id(index)
                .group("picture")
                .relative()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(2.))
                .cursor_pointer()
                .track_focus(&handle)
                .key_context(focus::PRESSED)
                .text_color(if chosen { lit } else { theme.text_secondary })
                .hover(move |style| {
                    let style = style.text_color(lit);
                    if framed || chosen {
                        style
                    } else {
                        style.bg(hover)
                    }
                })
                .when(!framed, |card| {
                    card.px(px(4.))
                        .py(px(8.))
                        .line_height(gpui::relative(1.4))
                        .rounded(theme.radius_md)
                        .when(chosen, |card| card.bg(theme.ink(0.08)))
                })
                .on_click(move |_, window, cx| act(value, window, cx))
                .when_some(picture.on_enter, |card, enter| {
                    card.on_hover(move |hovered, window, cx| {
                        if *hovered {
                            enter(window, cx);
                        }
                    })
                })
                .child(art)
                .child(
                    div()
                        .max_w_full()
                        .truncate()
                        .when(chosen, |label| label.font_weight(FontWeight::MEDIUM))
                        .child(picture.label),
                )
                .when(!picture.hint.is_empty(), |card| {
                    card.child(
                        div()
                            .text_center()
                            .text_size(theme.text_caption)
                            .text_color(theme.text_tertiary)
                            .child(picture.hint),
                    )
                })
                .children(ring)
        })
        .collect();
    div()
        .id(id)
        .flex()
        .gap(px(if framed { 14. } else { 8. }))
        .children(cards)
}

/// Colours to choose from, each with its name.
pub fn dots<T: Copy + PartialEq + 'static>(
    id: &'static str,
    choices: impl IntoIterator<Item = (T, SharedString, gpui::Hsla)>,
    field: Field<T>,
    // The ring around the chosen one, where its own colour could not be seen.
    ring: Option<gpui::Hsla>,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let now = *(field.get)(&now(cx));
    let dots: Vec<_> = choices
        .into_iter()
        .enumerate()
        .map(|(index, (value, name, color))| {
            let handle =
                focus::focus_of(&gpui::ElementId::from((id, index)), window, cx).tab_stop(true);
            let focused = lapis_ui::focus_ring(&handle, px(14.), window, cx);
            let theme = cx.theme();
            let dot = div()
                .id(index)
                .group("dot")
                .relative()
                .size(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .cursor_pointer()
                .track_focus(&handle)
                .key_context(focus::PRESSED)
                .when(value == now, |dot| {
                    dot.border_2().border_color(ring.unwrap_or(color))
                })
                .on_click(move |_, _, cx| set(cx, field, value))
                .child(
                    div()
                        .size(px(18.))
                        .rounded_full()
                        .border_1()
                        .border_color(theme.ink(0.12))
                        .bg(color)
                        .group_hover("dot", |style| style.size(px(20.))),
                )
                .children(focused);
            lapis_ui::tipped((id, index), name, dot)
        })
        .collect();
    div().id(id).flex().gap(px(6.)).children(dots)
}

/// How far something has come, from 0 to 1.
pub fn bar(part: f32, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .h(px(4.))
        .rounded_full()
        .overflow_hidden()
        .bg(theme.track)
        .child(
            div()
                .h_full()
                .w(gpui::relative(part.clamp(0., 1.)))
                .rounded_full()
                .bg(theme.accent),
        )
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use gpui::TestAppContext;
    use lapis_store::settings::Theme;

    use super::*;
    use crate::made_up;

    #[gpui::test]
    fn what_is_drawn_right_after_a_choice_knows_of_it(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        cx.update(|cx| {
            change(cx, |settings| settings.appearance.theme = Theme::Dark);
            assert_eq!(now(cx).appearance.theme, Theme::Dark);
        });
    }
}
