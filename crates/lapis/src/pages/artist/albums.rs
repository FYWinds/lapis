//! All albums, filtered by kind and year, in the selected order.

use std::{rc::Rc, time::Duration, time::Instant};

use gpui::{App, Context, IntoElement, SharedString, Window, div, prelude::*, px};
use lapis_model::AlbumSummary;
use lapis_ui::{
    Button, Card, CardGrid, CardShape, Chip, IconName, Message, Select, SelectOption,
    format::Calendar, format::thousands, metrics, motion,
};

use super::super::pieces::{self};
use super::{ArtistPage, failed};
use crate::text;
use crate::things::cards;
use crate::words;

/// Distance in pixels from the end of the list at which more albums are
/// requested.
const NEAR_END: f32 = 300.;
const FADE: Duration = Duration::from_millis(200);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AlbumOrder {
    New,
    Old,
    Name,
}

impl AlbumOrder {
    const ALL: [Self; 3] = [Self::New, Self::Old, Self::Name];

    fn label(self) -> &'static str {
        match self {
            Self::New => text::common::latest(),
            Self::Old => text::artist::oldest_first(),
            Self::Name => text::common::name(),
        }
    }
}

/// The filter and the order of the albums.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Choice {
    /// The display name, because the service has kinds this client does not
    /// know.
    pub kind: Option<SharedString>,
    pub year: Option<i16>,
    pub order: AlbumOrder,
}

impl Choice {
    pub const ALL: Self = Self {
        kind: None,
        year: None,
        order: AlbumOrder::New,
    };
}

pub(super) struct Shown {
    pub albums: Rc<[AlbumSummary]>,
    /// The list revision and the choice that `albums` was computed from.
    pub of: (usize, Choice),
}

/// The year filter is only shown for more than this many years.
const YEARS: usize = 3;

impl ArtistPage {
    pub(super) fn choose(&mut self, change: impl FnOnce(&mut Choice), cx: &mut Context<Self>) {
        let mut choice = self.choice.clone();
        change(&mut choice);
        if choice == self.choice {
            return;
        }
        if choice != Choice::ALL {
            self.albums.update(cx, |albums, cx| albums.all(cx));
        }
        self.choice = choice;
        self.changed = Some(Instant::now());
        self.rest_at_tabs();
        cx.notify();
    }

    pub(super) fn album_tools(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let calendar = Calendar::now();
        let albums = self.albums.read(cx);
        let is_whole = albums.is_whole();
        let mut years: Vec<(i16, usize)> = Vec::new();
        for at in albums.items.iter().filter_map(|album| album.released_at) {
            let year = calendar.day(at).year();
            match years.iter_mut().find(|(other, _)| *other == year) {
                Some((_, count)) => *count += 1,
                None => years.push((year, 1)),
            }
        }
        years.sort_by_key(|(year, _)| std::cmp::Reverse(*year));
        let by_year = (years.len() > YEARS).then(|| {
            let selected = years
                .iter()
                .position(|(year, _)| Some(*year) == self.choice.year);
            let all = SelectOption::new(text::artist::all_years());
            let options = years.iter().map(|(year, count)| {
                let option = SelectOption::new(text::artist::year(year));
                if is_whole {
                    option.detail(count.to_string())
                } else {
                    option
                }
            });
            let this = cx.entity();
            let options: Vec<_> = [all].into_iter().chain(options).collect();
            Select::new("album-year", selected.map_or(0, |at| at + 1))
                .quiet()
                .options(options)
                .on_change(move |index, _, cx| {
                    let year = index.checked_sub(1).map(|at| years[at].0);
                    this.update(cx, |this, cx| this.choose(|choice| choice.year = year, cx));
                })
        });
        let selected = (AlbumOrder::ALL.iter()).position(|order| *order == self.choice.order);
        let this = cx.entity();
        div()
            .flex()
            .items_center()
            .gap(px(4.))
            .children(by_year)
            .child(
                Select::new("album-order", selected.unwrap_or(0))
                    .quiet()
                    .options(AlbumOrder::ALL.map(|order| SelectOption::new(order.label())))
                    .on_change(move |index, _, cx| {
                        let order = AlbumOrder::ALL[index];
                        this.update(cx, |this, cx| {
                            this.choose(|choice| choice.order = order, cx);
                        });
                    }),
            )
    }

    /// The filtered and sorted albums. Only recomputed if the list or the
    /// choice has changed.
    pub(super) fn chosen(&mut self, cx: &App) -> Rc<[AlbumSummary]> {
        let albums = self.albums.read(cx);
        let all = &albums.items;
        let of = (albums.revision(), self.choice.clone());
        if let Some(shown) = self.shown.as_ref().filter(|shown| shown.of == of) {
            return shown.albums.clone();
        }
        let calendar = Calendar::now();
        let choice = &self.choice;
        let is_chosen = |album: &&AlbumSummary| {
            let year = || Some(calendar.day(album.released_at?).year());
            (choice.kind.as_ref()).is_none_or(|it| *it == words::album_kind(album.kind.as_ref()))
                && (choice.year).is_none_or(|wanted| year() == Some(wanted))
        };
        let mut albums: Vec<AlbumSummary> = all.iter().filter(is_chosen).cloned().collect();
        match choice.order {
            // The service has the same order, but it is not exact to the day.
            AlbumOrder::New => {
                albums.sort_by_key(|album| std::cmp::Reverse(album.released_at));
            }
            AlbumOrder::Old => {
                albums.sort_by_key(|album| (album.released_at.is_none(), album.released_at));
            }
            AlbumOrder::Name => crate::song_list::sort_by_name(&mut albums, |album| &album.title),
        }
        let albums: Rc<[AlbumSummary]> = albums.into();
        self.shown = Some(Shown {
            albums: albums.clone(),
            of,
        });
        albums
    }

    pub(super) fn all_albums(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let shown = self.chosen(cx);
        let albums = self.albums.read(cx);
        if albums.items.is_empty() {
            if albums.error().is_some() {
                return div().child(failed(text::common::album(), "albums", &self.albums));
            }
            if albums.is_whole() {
                return div().child(Message::new(IconName::Disc, text::artist::no_albums()));
            }
            return div().child(CardGrid::new(CardShape::Square, 12, |at, width, _, _| {
                Card::loading(CardShape::Square, width, at).into_any_element()
            }));
        }
        let kinds = self.kinds(cx);
        let body = if shown.is_empty() && self.albums.read(cx).is_whole() {
            let kind = self.choice.kind.as_deref();
            let kind = kind.unwrap_or(text::common::album());
            let none = match self.choice.year {
                Some(year) => text::artist::none_in_year(year, kind),
                None => text::artist::none_of_kind(kind),
            };
            let this = cx.entity();
            let reset = Button::new("all-albums", text::artist::see_all_albums());
            let reset = reset.on_click(move |_, _, cx| {
                this.update(cx, |this, cx| {
                    this.choose(|choice| (choice.kind, choice.year) = (None, None), cx);
                });
            });
            div().child(Message::new(IconName::Disc, none).action(reset))
        } else {
            let names = shown.clone();
            let grid = CardGrid::new(
                CardShape::Square,
                shown.len(),
                move |at, width, window, cx| {
                    let album = &shown[at];
                    cards::album(album, CardShape::Square, width, window, cx)
                        .details(words::year_and_kind(album, &Calendar::now()))
                        .into_any_element()
                },
            )
            .titles(move |at| names[at].title.clone().into());
            div()
                .child(grid)
                .children(pieces::at_end(&self.albums, px(NEAR_END), cx))
                .children(pieces::end_row(&self.albums, cx))
        };
        let part = self.changed.map_or(1., |at| {
            motion::since(at, FADE, gpui_base::Easing::EaseOut, window, cx)
        });
        div()
            .children(kinds)
            .child(body.when(part < 1., |body| body.opacity(part)))
    }

    /// The filter by kind, if there are several.
    pub(super) fn kinds(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let usual = [
            text::common::album(),
            text::words::ep(),
            text::words::single(),
        ];
        let albums = self.albums.read(cx);
        let is_whole = albums.is_whole();
        let mut kinds: Vec<(SharedString, usize)> = Vec::new();
        for album in &albums.items {
            let name = SharedString::from(words::album_kind(album.kind.as_ref()).to_owned());
            match kinds.iter_mut().find(|(other, _)| *other == name) {
                Some((_, count)) => *count += 1,
                None => kinds.push((name, 1)),
            }
        }
        if kinds.len() < 2 {
            return None;
        }
        let place = |name: &str| usual.iter().position(|usual| *usual == name);
        kinds.sort_by_key(|(name, _)| place(name).unwrap_or(usual.len()));
        let chosen = self.choice.kind.clone();
        let all = (None, text::common::all().into(), None);
        let kinds = kinds.into_iter().map(|(name, count)| {
            let count = is_whole.then(|| thousands(count));
            (Some(name.clone()), name, count)
        });
        let chips = [all].into_iter().chain(kinds).map(|(value, name, count)| {
            let this = cx.entity();
            let chip = Chip::new(name.clone(), name).chosen(chosen == value);
            let chip = match count {
                Some(count) => chip.count(count),
                None => chip,
            };
            chip.on_click(move |_, _, cx| {
                let value = value.clone();
                this.update(cx, |this, cx| this.choose(|choice| choice.kind = value, cx));
            })
        });
        Some(
            div()
                .px(px(metrics::GUTTER))
                .pt(px(6.))
                .pb(px(18.))
                .flex()
                .flex_wrap()
                .gap(px(8.))
                .children(chips.collect::<Vec<_>>()),
        )
    }
}
