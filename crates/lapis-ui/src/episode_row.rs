//! One episode of a podcast, or a podcast on a chart. Unlike a song in a row
//! it has a page of its own, which a click opens; its cover plays it.

use std::rc::Rc;

use gpui::{
    AnyElement, App, ClickEvent, ElementId, FontWeight, IntoElement, MouseButton, Pixels,
    RenderOnce, SharedString, Window, black, div, prelude::*, px, relative, white,
};

use crate::floating;
use crate::song_row::place;
use crate::{
    ActiveTheme, Badge, ComponentMeta, ComponentUse, ContextMenu, Cover, CoverArt, HeardMark, Icon,
    IconName, Levels, LinkText, Menu, Skeleton, component_meta, tipped,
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

    /// Before it is known which one it is. `index` tells the lengths of its
    /// bars.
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

    /// Between its edge and what is in it, at both sides.
    pub fn padding(mut self, padding: Pixels) -> Self {
        self.padding = padding.as_f32();
        self
    }

    /// Its place on a chart, from one.
    pub fn rank(mut self, rank: u32) -> Self {
        self.rank = Some(rank);
        self
    }

    /// Without one there is nothing to play it with.
    pub fn cover(mut self, art: impl Into<CoverArt>) -> Self {
        self.cover = Some(art.into());
        self
    }

    /// What stands under the title.
    pub fn line(mut self, line: LinkText) -> Self {
        self.line = line;
        self
    }

    /// A small drawing before that, which says what it is about.
    pub fn sign(mut self, sign: IconName) -> Self {
        self.sign = Some(sign);
        self
    }

    /// A short word before the line: what it costs.
    pub fn mark(mut self, mark: Option<Badge>) -> Self {
        self.mark = mark.map(Badge::small);
        self
    }

    pub fn heard(mut self, heard: Option<HeardMark>) -> Self {
        self.heard = heard;
        self
    }

    /// It cannot be heard, and why.
    pub fn blocked(mut self, why: Option<SharedString>) -> Self {
        self.blocked = why;
        self
    }

    /// It is what plays; `moving` while that is not paused.
    pub fn playing(mut self, playing: Option<bool>) -> Self {
        self.playing = playing;
        self
    }

    /// The page is about this one already.
    pub fn here(mut self, here: bool) -> Self {
        self.is_here = here;
        self
    }

    /// Stands at the right end.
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

    /// Plays it, or pauses it where it is the one playing.
    pub fn on_play(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_play = Some(Rc::new(handler));
        self
    }

    fn skeleton(row: gpui::Div, index: usize) -> gpui::Div {
        let part = |offset: usize| 0.36 + 0.09 * ((index * 2 + offset) % 5) as f32;
        let bar = |part: f32, height: f32| {
            Skeleton::new()
                .w(relative(part))
                .h(px(height))
                .rounded_full()
        };
        let words = div()
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(bar(part(0), 9.))
            .child(bar(part(3) * 0.7, 8.));
        row.child(Skeleton::new().flex_none().size(px(COVER)).rounded(px(6.)))
            .child(words)
    }

    /// With the play button and the moving bars over it.
    fn picture(&self, art: CoverArt, cx: &App) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let over = || {
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded(theme.radius_sm)
                .bg(black().opacity(0.45))
        };
        let (icon, tip) = match (&self.blocked, self.playing) {
            (Some(why), _) => (IconName::Ban, why.clone()),
            (None, Some(true)) => (IconName::PauseFilled, "暂停".into()),
            _ => (IconName::PlayFilled, "播放".into()),
        };
        let play = self.on_play.clone().map(|on_play| {
            let button = over()
                .id("play")
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |event, window, cx| {
                    cx.stop_propagation();
                    on_play(event, window, cx);
                })
                .child(Icon::new(icon).size(px(16.)).color(white()));
            div()
                .absolute()
                .inset_0()
                .invisible()
                .group_hover(GROUP, |style| style.visible())
                .child(tipped("play-tip", tip, div().size(px(COVER)).child(button)))
        });
        let levels = self.playing.map(|moving| {
            over()
                .group_hover(GROUP, |style| style.invisible())
                .child(Levels::new(px(14.), white(), moving))
        });
        div()
            .relative()
            .flex_none()
            .child(
                div()
                    .when(self.blocked.is_some(), |cover| cover.opacity(0.4))
                    .child(Cover::new(art, px(COVER))),
            )
            .children(levels)
            .children(play)
    }
}

impl RenderOnce for EpisodeRow {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let row = div()
            .relative()
            .w_full()
            .h(self.height)
            .px(px(self.padding))
            .flex()
            .items_center()
            .gap(px(12.));
        if let Some(index) = self.loading {
            let row = Self::skeleton(row, index);
            return self.usage.tag(row.into_any_element());
        }
        let menu_id = ElementId::from((self.id.clone(), "context"));
        let held = floating::is_open(&menu_id, window, cx);
        let rank = self.rank.map(|rank| place(rank, cx));
        let cover = self.cover.take().map(|art| self.picture(art, cx));
        let theme = cx.theme();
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
            .group(GROUP)
            .rounded(theme.radius_md)
            .map(|row| {
                if self.is_here {
                    return row.bg(theme.ink(0.06));
                }
                row.hover(move |style| style.bg(hover))
                    .when(held, |row| row.bg(hover))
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
