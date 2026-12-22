//! A part of a page that asks for what is in it by itself: it can still be on
//! its way, or fail, while the rest is there.

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{AnyElement, App, Div, Entity, SharedString, Window, div, prelude::*, px};
use lapis_ui::{Button, IconName, Message, Section, metrics, motion};

use crate::data::asked::Asked;
use crate::text;

/// How long an answer somebody waited for takes to come up, and from how far
/// below.
const COME: Duration = Duration::from_millis(360);
const BELOW: f32 = 6.;

pub type Retry = Rc<dyn Fn(&mut App)>;

pub fn again<T: Clone + Send + 'static>(asked: Entity<Asked<T>>) -> Retry {
    Rc::new(move |cx| asked.update(cx, |asked, cx| asked.again(cx)))
}

/// How asking for something went.
pub enum Stand<T> {
    /// With the time it came at, if somebody waited for it.
    There(T, Option<Instant>),
    Coming,
    Failed(Retry),
}

impl<T: Clone + Send + 'static> Stand<T> {
    pub fn of(asked: &Entity<Asked<T>>, cx: &App) -> Self {
        let now = asked.read(cx);
        match (now.value(), now.load().error()) {
            (Some(value), _) => Self::There(value.clone(), now.came),
            (None, None) => Self::Coming,
            (None, Some(_)) => Self::Failed(again(asked.clone())),
        }
    }
}

impl<T> Stand<T> {
    pub fn map<U>(self, make: impl FnOnce(T) -> U) -> Stand<U> {
        match self {
            Self::There(value, came) => Stand::There(make(value), came),
            Self::Coming => Stand::Coming,
            Self::Failed(retry) => Stand::Failed(retry),
        }
    }

    pub fn is_coming(&self) -> bool {
        matches!(self, Self::Coming)
    }

    pub fn there(self) -> Option<T> {
        match self {
            Self::There(value, _) => Some(value),
            Self::Coming | Self::Failed(_) => None,
        }
    }
}

impl Stand<Option<AnyElement>> {
    /// The section it is, with what `loading` draws in its place meanwhile. None
    /// where there is nothing of it. `name` is what could not be had.
    pub fn draw(
        self,
        id: &'static str,
        title: impl Into<SharedString>,
        name: &str,
        loading: impl FnOnce(&mut Window, &mut App) -> AnyElement,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Section> {
        let section = Section::new(id, title);
        Some(match self {
            Self::There(body, came) => section.child(rise(div().child(body?), came, window, cx)),
            Self::Coming => section.child(loading(window, cx)),
            Self::Failed(retry) => {
                let failed = failed(name, id, move |cx| retry(cx));
                section.child(div().px(px(metrics::GUTTER)).child(failed))
            }
        })
    }
}

/// Comes up from a little below, `came` then.
pub fn rise(body: Div, came: Option<Instant>, window: &mut Window, cx: &App) -> Div {
    let come = came.map_or(1., |came| {
        motion::since(came, COME, motion::EMPHASIZED_OUT, window, cx)
    });
    body.relative().top(px(BELOW * (1. - come))).opacity(come)
}

/// One line in place of what could not be had.
pub fn failed(name: &str, id: &'static str, retry: impl Fn(&mut App) + 'static) -> Message {
    Message::new(IconName::CircleAlert, text::pages::part_not_loaded(name))
        .line()
        .action(
            Button::new((id, 0_usize), text::common::retry())
                .icon(IconName::RotateCw)
                .on_click(move |_, _, cx| retry(cx)),
        )
}
