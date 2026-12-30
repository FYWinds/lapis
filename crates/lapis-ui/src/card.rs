//! Cards that show a playlist, album or artist by its cover.

use std::rc::Rc;

use gpui::{
    AnyElement, App, ClickEvent, ElementId, FontWeight, IntoElement, Pixels, RenderOnce,
    SharedString, Window, black, div, prelude::*, px, relative, white,
};
use gpui_base::transition;

use crate::floating;
use crate::focus::{PRESSED, focus_of, is_reached};
use crate::measure::{at_most, text_width};
use crate::metrics::centering;
use crate::{
    ActiveTheme, CardShape, ComponentMeta, ComponentUse, ContextMenu, Cover, CoverArt, Ground,
    Grounded, Icon, IconName, ItemBuilder, LinkText, Menu, PlayButton, Skeleton, Wording,
    component_meta, focus_ring, motion, offering, tipped,
};

static META: ComponentMeta = component_meta!("Card");

type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
type MenuBuilder = Rc<dyn Fn(&mut Window, &mut App) -> Menu>;

/// Line height of the title, and of the details line under it.
pub(crate) const TITLE_LINE: f32 = 18.;
pub(crate) const DETAILS_LINE: f32 = 17.;

/// A cover with a title under it. Clicking the card opens the item, and the
/// button on the cover plays it.
#[derive(IntoElement)]
pub struct Card {
    id: ElementId,
    shape: CardShape,
    width: Pixels,
    cover: CoverArt,
    title: Wording,
    title_offers: Option<ItemBuilder>,
    details: Option<LinkText>,
    corner: Option<(Option<IconName>, SharedString)>,
    badge: Option<SharedString>,
    /// Whether the item has new content.
    fresh: bool,
    /// Set if the current track is from this item; `true` unless it is paused.
    playing: Option<bool>,
    loading: Option<usize>,
    /// Whether the cover of a row card is a circle.
    round: bool,
    /// Height of a row card, if it differs from the one its cover gives it.
    height: Option<Pixels>,
    on_open: Option<ClickHandler>,
    on_play: Option<ClickHandler>,
    menu: Option<MenuBuilder>,
    usage: ComponentUse,
}

impl Card {
    #[track_caller]
    pub fn new(
        id: impl Into<ElementId>,
        shape: CardShape,
        width: Pixels,
        title: impl Into<Wording>,
    ) -> Self {
        Self {
            id: id.into(),
            shape,
            width,
            cover: CoverArt::default(),
            title: title.into(),
            title_offers: None,
            details: None,
            corner: None,
            badge: None,
            fresh: false,
            playing: None,
            loading: None,
            round: false,
            height: None,
            on_open: None,
            on_play: None,
            menu: None,
            usage: ComponentUse::new(&META),
        }
    }

    /// A placeholder of the same size. `index` varies the lengths of its bars.
    #[track_caller]
    pub fn loading(shape: CardShape, width: Pixels, index: usize) -> Self {
        Self {
            loading: Some(index),
            ..Self::new(("loading", index), shape, width, "")
        }
    }

    /// Side length of the cover on a card of this width, for requesting an image
    /// of the right size.
    pub fn cover_size(shape: CardShape, width: Pixels) -> Pixels {
        match shape {
            CardShape::Row => px(60.),
            _ => width,
        }
    }

    /// Shows the cover of a row card as a circle, for artists.
    pub fn round(mut self) -> Self {
        self.round = true;
        self
    }

    /// Sets the height of a row card, for rows that share the available height.
    pub fn height(mut self, height: Pixels) -> Self {
        self.height = Some(height);
        self
    }

    pub fn cover(mut self, art: impl Into<CoverArt>) -> Self {
        self.cover = art.into();
        self
    }

    /// Adds `item` to the context menu when the title is pressed. See
    /// [`offering`](crate::offering).
    pub fn title_offering(mut self, item: ItemBuilder) -> Self {
        self.title_offers = Some(item);
        self
    }

    /// The secondary line under the title.
    pub fn details(mut self, details: impl Into<Wording>) -> Self {
        let details = details.into();
        if !details.is_empty() {
            self.details = Some(
                LinkText::new("details")
                    .script(details.script())
                    .text(details.text().clone()),
            );
        }
        self
    }

    /// Like [`Self::details`], but with links in the text.
    pub fn links(mut self, links: LinkText) -> Self {
        self.details = (!links.is_empty()).then_some(links);
        self
    }

    /// A short label in the top right corner of the cover.
    pub fn corner(mut self, icon: Option<IconName>, text: impl Into<SharedString>) -> Self {
        self.corner = Some((icon, text.into()));
        self
    }

    /// A more prominent label in the top left corner, such as `新`.
    pub fn badge(mut self, text: impl Into<SharedString>) -> Self {
        self.badge = Some(text.into());
        self
    }

    /// Shows a dot before the title when the item has new content. For round
    /// covers, which have no corner for a badge.
    pub fn fresh(mut self, fresh: bool) -> Self {
        self.fresh = fresh;
        self
    }

    /// Set if the current track is from this item; `true` unless it is paused.
    pub fn playing(mut self, playing: Option<bool>) -> Self {
        self.playing = playing;
        self
    }

    pub fn on_open(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_open = Some(Rc::new(handler));
        self
    }

    pub fn on_play(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_play = Some(Rc::new(handler));
        self
    }

    pub fn menu(mut self, menu: impl Fn(&mut Window, &mut App) -> Menu + 'static) -> Self {
        self.menu = Some(Rc::new(menu));
        self
    }

    fn skeleton(self, index: usize) -> AnyElement {
        let side = Self::cover_size(self.shape, self.width);
        let radius = match self.shape {
            CardShape::Round => side / 2.,
            CardShape::Row => px(8.),
            _ => px(12.),
        };
        let bar = |part: f32, height: f32| Skeleton::bar(relative(part), px(height));
        let part = |offset: usize| 0.44 + 0.1 * ((index * 3 + offset) % 5) as f32;
        let words = div()
            .min_w_0()
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(8.))
            .when(self.shape == CardShape::Round, |words| words.items_center())
            .child(bar(part(0), 10.))
            .child(bar(part(2) * 0.7, 8.));
        let picture = Skeleton::new().flex_none().size(side).rounded(radius);
        let card = div().w(self.width);
        let card = if self.shape == CardShape::Row {
            let card = card.p(px(6.)).flex().items_center().gap(px(12.));
            card.when_some(self.height, |card, height| card.py_0().h(height))
        } else {
            // The bars are lower than the text lines they stand for, so the
            // difference is added as spacing.
            card.flex().flex_col().gap(px(13.)).pb(px(9.))
        };
        self.usage
            .tag(card.child(picture).child(words))
            .into_any_element()
    }
}

/// Keyed hover state of an element, to be updated by [`note_hover`].
pub(crate) fn hovered(id: &ElementId, window: &mut Window, cx: &mut App) -> gpui::Entity<bool> {
    window.use_keyed_state((id.clone(), "hovered"), cx, |_, _| false)
}

pub(crate) fn note_hover(
    state: gpui::Entity<bool>,
) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
    move |hovered, _, cx| {
        state.update(cx, |state, cx| {
            if *state != *hovered {
                *state = *hovered;
                cx.notify();
            }
        });
    }
}

/// The dark overlay on a cover while the pointer is over it.
pub(crate) fn veil(
    id: &ElementId,
    shown: bool,
    radius: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> Option<gpui::Div> {
    let dark = transition(
        (id.clone(), "veil"),
        f32::from(shown),
        motion::fade(),
        window,
        cx,
    );
    (dark > 0.).then(|| {
        div()
            .absolute()
            .inset_0()
            .rounded(radius)
            .bg(black().opacity(0.22 * dark))
    })
}

impl RenderOnce for Card {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        if let Some(index) = self.loading {
            return self.skeleton(index);
        }
        let hover = hovered(&self.id, window, cx);
        let focus = focus_of(&self.id, window, cx).tab_stop(true);
        let menu_id = ElementId::from((self.id.clone(), "context"));
        let held = floating::is_open(&menu_id, window, cx);
        let is_hovered = *hover.read(cx) || held;
        let is_reached = is_reached(&focus, window);
        let side = Self::cover_size(self.shape, self.width);
        let radius = match self.shape {
            CardShape::Round => side / 2.,
            CardShape::Row if self.round => side / 2.,
            CardShape::Row => cx.theme().radius_md,
            _ => cx.theme().radius_lg,
        };

        let is_from = self.playing.is_some();
        let shown = is_hovered || is_reached || (is_from && self.shape != CardShape::Round);
        let play = self.on_play.clone().map(|on_play| {
            let size = if self.shape == CardShape::Row {
                32.
            } else {
                38.
            };
            let inset = match self.shape {
                CardShape::Row | CardShape::Round => centering(side, px(size), window),
                _ => px(8.),
            };
            let id = ElementId::from((self.id.clone(), "play"));
            let button = PlayButton::new(id, size, move |event, window, cx| {
                on_play(event, window, cx);
            });
            let button = button.shown(shown).playing(self.playing == Some(true));
            let button = if self.shape == CardShape::Row {
                button.still()
            } else {
                button
            };
            div().absolute().right(inset).bottom(inset).child(button)
        });
        let veil = veil(&self.id, is_hovered, radius, window, cx);
        let ring = focus_ring(&focus, radius, window, cx);
        let is_row = self.shape == CardShape::Row;

        let theme = cx.theme();
        let mark = || {
            div()
                .absolute()
                .top(px(6.))
                .h(px(18.))
                .px(px(7.))
                .flex()
                .items_center()
                .gap(px(4.))
                .rounded(px(9.))
                .text_size(px(10.))
                .whitespace_nowrap()
        };
        let corner = self.corner.filter(|_| !is_row).map(|(icon, text)| {
            mark()
                .right(px(6.))
                .bg(black().opacity(0.5))
                .text_color(white())
                .font_weight(FontWeight::MEDIUM)
                .children(icon.map(|icon| Icon::new(icon).size(px(9.)).color(white())))
                .child(text)
        });
        let badge = self.badge.map(|text| {
            mark()
                .left(px(6.))
                .bg(theme.accent)
                .text_color(theme.on_accent)
                .font_weight(FontWeight::SEMIBOLD)
                .child(text)
        });
        let picture = Cover::new(self.cover, side)
            .radius(radius)
            .children(veil)
            .children(corner)
            .children(badge)
            .children(play);

        let lines = if is_row { 1 } else { 2 };
        let room = if is_row {
            self.width - px(6. + 60. + 12. + 6.)
        } else {
            self.width
        };
        let full = text_width(
            self.title.clone(),
            theme.text_body,
            FontWeight::MEDIUM,
            window,
            cx,
        );
        let title = div()
            .w_full()
            .font_weight(FontWeight::MEDIUM)
            .line_height(px(TITLE_LINE))
            .map(|title| at_most(lines, title))
            .when(is_from, |title| title.text_color(theme.accent))
            .when_some(self.title_offers, offering)
            .child(self.title.clone());
        // Text can wrap before a line is full, so allow some tolerance.
        let is_cut = full > room * (lines as f32 - 0.15);
        let title = if is_cut {
            div()
                .w(room)
                .child(tipped("title", self.title.clone(), title.w(room)))
                .into_any_element()
        } else {
            title.into_any_element()
        };
        let title = if self.fresh {
            let dot = div()
                .flex_none()
                .size(px(6.))
                .rounded_full()
                .bg(theme.accent);
            div()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(6.))
                .child(dot)
                .child(div().min_w_0().child(title))
                .into_any_element()
        } else {
            title
        };
        let details = self.details.map(|details| {
            div()
                .w_full()
                .mt(px(2.))
                .line_height(px(DETAILS_LINE))
                .text_size(theme.text_small)
                .text_color(theme.text_tertiary)
                .when(self.shape == CardShape::Round, |line| {
                    line.flex().justify_center()
                })
                .child(details)
        });
        let words = div()
            .min_w_0()
            .when(is_row, |words| words.flex_1())
            .when(self.shape == CardShape::Round, |words| words.text_center())
            .child(title)
            .children(details);

        let hovered_ground = theme.hover;
        let card = div()
            .id(self.id.clone())
            .relative()
            .w(self.width)
            .track_focus(&focus)
            .key_context(PRESSED)
            .cursor_pointer()
            .map(|card| {
                if is_row {
                    let rest = is_hovered.then_some(hovered_ground);
                    card.p(px(6.))
                        .when_some(self.height, |card, height| card.py_0().h(height))
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .ground(Ground::new(theme.radius_lg).all_round().rest(rest))
                } else {
                    card.flex().flex_col().gap(px(9.))
                }
            })
            .on_hover(note_hover(hover))
            .when_some(self.on_open, |card, on_open| {
                card.on_click(move |event, window, cx| on_open(event, window, cx))
            })
            .child(div().relative().flex_none().child(picture).children(ring))
            .child(words);
        let card = match self.menu {
            Some(menu) => ContextMenu::new(menu_id, card, move |window, cx| menu(window, cx))
                .into_any_element(),
            None => card.into_any_element(),
        };
        let (shape, title) = (self.shape, self.title);
        self.usage
            .props(|| format!("shape={shape:?}"))
            .text(|| title.text().clone())
            .tag(card)
            .into_any_element()
    }
}
