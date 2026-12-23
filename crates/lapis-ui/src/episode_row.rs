//! A row for a podcast episode, or for a podcast on a chart. Unlike a song row
//! it opens a page when clicked, and its cover is the play button.

use std::rc::Rc;

use gpui::{
    AnyElement, App, ClickEvent, ElementId, FontWeight, IntoElement, Pixels, RenderOnce,
    SharedString, Window, div, prelude::*, px,
};

use crate::floating;
use crate::play_cover::PlayCover;
use crate::song_row::{place, waiting};
use crate::{
    ActiveTheme, Badge, ComponentMeta, ComponentUse, ContextMenu, CoverArt, Ground, Grounded,
    HeardMark, Icon, IconName, LinkText, Menu, component_meta,
};

static META: ComponentMeta = component_meta!("EpisodeRow");

const GROUP: &str = "episode-row";
const COVER: f32 = 48.;

type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
type MenuBuilder = Rc<dyn Fn(&mut Window, &mut App) -> Menu>;

#[derive(IntoElement)]
pub struct EpisodeRow {
    id: ElementId,
    height: Pixels,
    padding: f32,
    loading: Option<usize>,
    rank: Option<u32>,
    cover: Option<CoverArt>,
    title: SharedString,
    sign: Option<IconName>,
    line: LinkText,
    mark: Option<Badge>,
    heard: Option<HeardMark>,
    blocked: Option<SharedString>,
    playing: Option<bool>,
    is_here: bool,
    end: Option<AnyElement>,
    menu: Option<MenuBuilder>,
    on_open: Option<ClickHandler>,
    on_play: Option<ClickHandler>,
    usage: ComponentUse,
}

impl EpisodeRow {
    pub const HEIGHT: f32 = 64.;

    #[track_caller]
    pub fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            height: px(Self::HEIGHT),
            padding: 8.,
            loading: None,
            rank: None,
            cover: None,
            title: title.into(),
            sign: None,
            line: LinkText::new("line"),
            mark: None,
            heard: None,
            blocked: None,
            playing: None,
            is_here: false,
            end: None,
            menu: None,
            on_open: None,
            on_play: None,
            usage: ComponentUse::new(&META),
        }
    }

    /// A placeholder row. `index` varies the lengths of its bars.
    #[track_caller]
    pub fn loading(index: usize) -> Self {
        Self {
            loading: Some(index),
            ..Self::new(("loading", index), "")
        }
    }

    pub fn cover_size() -> Pixels {
        px(COVER)
    }

    pub fn height(mut self, height: Pixels) -> Self {
        self.height = height;
        self
    }

    /// Horizontal padding.
    pub fn padding(mut self, padding: Pixels) -> Self {
        self.padding = padding.as_f32();
        self
    }

    /// Position on a chart, starting at one.
    pub fn rank(mut self, rank: u32) -> Self {
        self.rank = Some(rank);
        self
    }

    /// The cover is also the play button, so a row without one cannot be played.
    pub fn cover(mut self, art: impl Into<CoverArt>) -> Self {
        self.cover = Some(art.into());
        self
    }

    /// The line under the title.
    pub fn line(mut self, line: LinkText) -> Self {
        self.line = line;
        self
    }

    /// A small icon before the line that shows what the line is about.
    pub fn sign(mut self, sign: IconName) -> Self {
        self.sign = Some(sign);
        self
    }

    /// A short label before the line, such as the price.
    pub fn mark(mut self, mark: Option<Badge>) -> Self {
        self.mark = mark.map(Badge::small);
        self
    }

    pub fn heard(mut self, heard: Option<HeardMark>) -> Self {
        self.heard = heard;
        self
    }

    /// Marks the episode as not playable, with the reason.
    pub fn blocked(mut self, why: Option<SharedString>) -> Self {
        self.blocked = why;
        self
    }

    /// Set if this is the current episode; `true` unless it is paused.
    pub fn playing(mut self, playing: Option<bool>) -> Self {
        self.playing = playing;
        self
    }

    /// Set if the current page is already the page of this episode.
    pub fn here(mut self, here: bool) -> Self {
        self.is_here = here;
        self
    }

    /// An element at the right end of the row.
    pub fn end(mut self, end: impl IntoElement) -> Self {
        self.end = Some(end.into_any_element());
        self
    }

    pub fn menu(mut self, menu: impl Fn(&mut Window, &mut App) -> Menu + 'static) -> Self {
        self.menu = Some(Rc::new(menu));
        self
    }

    pub fn on_open(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_open = Some(Rc::new(handler));
        self
    }

    /// Plays the episode, or pauses it if it is playing.
    pub fn on_play(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_play = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for EpisodeRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let row = div()
            .w_full()
            .h(self.height)
            .px(px(self.padding))
            .flex()
            .items_center()
            .gap(px(12.));
        if let Some(index) = self.loading {
            let row = waiting(row, px(COVER), index);
            return self.usage.tag(row.into_any_element());
        }
        let menu_id = ElementId::from((self.id.clone(), "context"));
        let held = floating::is_open(&menu_id, window, cx);
        let rank = self.rank.map(|rank| place(rank, cx));
        let theme = cx.theme();
        let cover = self.cover.map(|art| {
            let blocked = self.blocked.as_ref();
            let radius = theme.radius_sm;
            PlayCover::new(art, px(COVER), radius, GROUP, blocked, self.playing)
                .signs(16., 14.)
                .on_play(self.on_play)
        });
        let ink = match self.playing {
            _ if self.blocked.is_some() => theme.text_tertiary,
            Some(_) => theme.accent,
            None => theme.text,
        };
        let line = div()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(4.))
            .text_size(theme.text_small)
            .text_color(theme.text_tertiary)
            .children(self.mark)
            .children(
                self.sign
                    .map(|sign| Icon::new(sign).size(px(11.)).color(theme.text_tertiary)),
            )
            .child(div().min_w_0().child(self.line));
        let words = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                div()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(ink)
                    .child(self.title.clone()),
            )
            .child(line);
        let hover = theme.hover;
        let row = row
            .id(self.id)
            .map(|row| {
                let ground = Ground::new(theme.radius_md).group(GROUP);
                if self.is_here {
                    return row.ground(ground.rest(theme.ink(0.06)));
                }
                row.ground(ground.rest(held.then_some(hover)).hover(hover))
                    .when_some(self.on_open, |row, on_open| {
                        row.cursor_pointer()
                            .on_click(move |event, window, cx| on_open(event, window, cx))
                    })
            })
            .children(rank)
            .children(cover)
            .child(words)
            .children(self.heard)
            .children(self.end);
        let row = match self.menu {
            Some(menu) => ContextMenu::new(menu_id, row, move |window, cx| menu(window, cx))
                .into_any_element(),
            None => row.into_any_element(),
        };
        let title = self.title;
        self.usage.text(|| title).tag(row)
    }
}
