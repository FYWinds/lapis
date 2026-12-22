//! Private roaming: not a list but the one song that plays. There is no way
//! back to the ones before, and no telling what comes.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Context, Effect, Entity, FontWeight, IntoElement, Render, SharedString,
    Window, black, div, point, prelude::*, px, radians, relative, with_effect,
};
use lapis_model::{Artwork, DislikeReason, PlayState, Song, SongId, Track};
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, ComponentMeta, ComponentUse, ContextMenu, Cover, CoverArt,
    DropdownMenu, IconButton, IconName, LargeButton, ListHeader, Menu, Message, PageFrame,
    PageScroll, PlayButton, Select, SelectOption, Skeleton, Toast, component_meta, metrics, motion,
    page_width, refresh_menu, tipped, toast,
};

use crate::account::{self, Act};
use crate::asked::Asked;
use crate::navigator::{Headline, Page};
use crate::roaming::{self, Way};
use crate::route::Route;
use crate::services::services;
use crate::song_actions::{self, Pick};
use crate::{artwork, dialogs, login, navigator, pages, side_panel, song_marks};

static META: ComponentMeta = component_meta!("RoamPage");

/// How long one card gives way to the next.
const DEAL: Duration = Duration::from_millis(460);
const FADE: Duration = Duration::from_millis(240);
const COME: Duration = Duration::from_millis(360);
const POP: Duration = Duration::from_millis(320);

/// Where a card lies: moved aside by a part of its side and some pixels,
/// turned about its upper left corner, and how large it is.
#[derive(Clone, Copy)]
struct Lie {
    aside: (f32, f32),
    pixels: f32,
    turned: f32,
    scale: f32,
}

impl Lie {
    const TOP: Self = Self {
        aside: (0., 0.),
        pixels: 0.,
        turned: 0.,
        scale: 1.,
    };
    /// Of the blank ones behind.
    const SECOND: Self = Self {
        pixels: 18.,
        scale: 0.93,
        ..Self::TOP
    };
    const THIRD: Self = Self {
        pixels: 34.,
        scale: 0.86,
        ..Self::TOP
    };

    fn gone(way: Way) -> Self {
        match way {
            Way::On => Self {
                aside: (-0.26, 0.),
                turned: -4.,
                ..Self::TOP
            },
            Way::Disliked => Self {
                aside: (0., 0.26),
                turned: 5.,
                ..Self::TOP
            },
            Way::Back => Self {
                aside: (0.12, 0.),
                scale: 0.92,
                ..Self::TOP
            },
        }
    }

    fn towards(self, other: Self, part: f32) -> Self {
        let mix = |a: f32, b: f32| a + (b - a) * part;
        Self {
            aside: (
                mix(self.aside.0, other.aside.0),
                mix(self.aside.1, other.aside.1),
            ),
            pixels: mix(self.pixels, other.pixels),
            turned: mix(self.turned, other.turned),
            scale: mix(self.scale, other.scale),
        }
    }

    /// `pivot` is the point it turns and shrinks about, in parts of its side.
    fn effect(self, side: f32, pivot: (f32, f32), opacity: f32) -> Effect {
        Effect::new()
            .opacity(opacity)
            .scale(self.scale)
            .rotate(radians(self.turned.to_radians()))
            .origin(relative(pivot.0), relative(pivot.1))
            .translate(point(
                px(self.aside.0 * side + self.pixels),
                px(self.aside.1 * side),
            ))
    }
}

/// A card on its way out.
struct Leaving {
    artwork: Artwork,
    seed: u64,
    way: Way,
    since: Instant,
}

type Reasons = Entity<Asked<Vec<DislikeReason>>>;

pub struct RoamPage {
    song: Option<Arc<Song>>,
    leaving: Vec<Leaving>,
    /// When the song on screen came, and how.
    came: Option<(Instant, Way)>,
    popped: Option<Instant>,
    reasons: Option<(SongId, Reasons)>,
    is_over: bool,
    scroll: PageScroll,
}

impl RoamPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let (playback, songs, library, network) = {
            let services = services(cx);
            (
                services.playback.clone(),
                services.songs.clone(),
                services.library.clone(),
                services.network.clone(),
            )
        };
        cx.observe(&playback, |this, _, cx| this.look(cx)).detach();
        cx.observe(&songs, |this, _, cx| this.look(cx)).detach();
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        cx.observe(&network, |_, network, cx| {
            if !network.read(cx).is_offline() {
                roaming::prepare(cx);
            }
            cx.notify();
        })
        .detach();
        roaming::prepare(cx);
        let mut this = Self {
            song: None,
            leaving: Vec::new(),
            came: None,
            popped: None,
            reasons: None,
            is_over: false,
            scroll: PageScroll::new(),
        };
        this.look(cx);
        // What was there before one came is not news.
        this.came = None;
        this
    }

    fn is_on(cx: &App) -> bool {
        roaming::is_on(services(cx).playback.read(cx))
    }

    fn look(&mut self, cx: &mut Context<Self>) {
        roaming::know(cx);
        let song = roaming::song(cx).and_then(|id| services(cx).songs.read(cx).song(id));
        let song = song.cloned();
        let now = song.as_ref().map(|song| song.id);
        if now.is_some() && self.song.as_ref().map(|song| song.id) != now {
            if let Some(before) = self.song.take() {
                let way = roaming::way(before.id, cx);
                self.leaving.push(Leaving {
                    artwork: before.album.artwork.clone(),
                    seed: before.album.id.0,
                    way,
                    since: Instant::now(),
                });
                self.came = Some((Instant::now(), way));
            }
            self.popped = None;
        }
        if song.is_some() {
            self.song = song;
        }
        let song = now.filter(|_| Self::is_on(cx));
        if self.reasons.as_ref().map(|(song, _)| *song) != song {
            self.reasons = song.map(|song| {
                let reasons = roaming::dislike_reasons(song, cx);
                cx.observe(&reasons, |_, _, cx| {
                    cx.defer(|cx| navigator::in_window(cx, refresh_menu));
                })
                .detach();
                (song, reasons)
            });
        }
        cx.notify();
    }

    fn give(&mut self, song: SongId, cx: &mut Context<Self>) {
        let liked = !services(cx).library.read(cx).is_liked(song);
        self.popped = Some(Instant::now());
        song_actions::like(song, liked, cx);
        cx.notify();
    }

    fn header(&self, has_song: bool, cx: &App) -> ListHeader {
        let header = ListHeader::new("title", &self.scroll, "私人漫游");
        if !has_song {
            return header;
        }
        let mood = Select::new("mood", usize::from(roaming::is_familiar(cx)))
            .options(["什么都听", "和我喜欢的相近"].map(SelectOption::new))
            .quiet()
            .on_change(|index, _, cx| {
                if !roaming::set_familiar(index == 1, cx) {
                    return;
                }
                let said = if index == 1 {
                    "接下来放和你喜欢的相近的歌"
                } else {
                    "接下来什么都可能放"
                };
                toast(cx, Toast::new(said).icon(IconName::Radio));
            });
        header.beside(mood)
    }

    fn card(&self, art: CoverArt, side: f32, cx: &App) -> gpui::Div {
        let theme = cx.theme();
        let shadow = |y: f32, blur: f32, spread: f32, strength: f32| gpui::BoxShadow {
            color: black().opacity(strength),
            offset: point(px(0.), px(y)),
            blur_radius: px(blur),
            spread_radius: px(spread),
            inset: false,
        };
        div()
            .relative()
            .size(px(side))
            .rounded(theme.radius_lg)
            // Nothing shows through a picture that is missing or on its way.
            .bg(theme.over_window(0.06))
            .shadow(vec![shadow(26., 50., -20., 0.55), shadow(2., 8., 0., 0.18)])
            .child(Cover::new(art, px(side)).radius(theme.radius_lg))
    }

    fn deck(
        &mut self,
        song: &Arc<Song>,
        side: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (dealt, way) = match self.came {
            Some((since, way)) => (
                motion::since(since, DEAL, motion::EMPHASIZED_OUT, window, cx),
                way,
            ),
            None => (1., Way::On),
        };
        let size = px(side);
        let art = artwork::cover(&song.album.artwork, song.album.id.0, size, window, cx);
        self.leaving
            .retain(|card| motion::passed(card.since) < DEAL.as_secs_f32() && !cx.reduce_motion());
        let leaving: Vec<_> = (self.leaving.iter())
            .map(|card| {
                let gone = motion::since(card.since, DEAL, motion::EMPHASIZED_OUT, window, cx);
                let art = artwork::cover(&card.artwork, card.seed, size, window, cx);
                let lie = Lie::TOP.towards(Lie::gone(card.way), gone);
                div().absolute().inset_0().child(with_effect(
                    self.card(art, side, cx),
                    lie.effect(side, (0., 0.), 1. - gone),
                ))
            })
            .collect();

        let is_on = Self::is_on(cx);
        let is_playing = is_on && services(cx).playback.read(cx).is_playing();
        let theme = cx.theme();
        let radius = theme.radius_lg;
        let sheet = |shade: f32, lie: Lie, opacity: f32| {
            let ground = div()
                .size(size)
                .rounded(radius)
                .bg(theme.over_window(shade))
                .border_1()
                .border_color(theme.ink(0.05));
            div()
                .absolute()
                .inset_0()
                .child(with_effect(ground, lie.effect(side, (1., 0.5), opacity)))
        };
        let (second, third, top, seen) = if way == Way::Back {
            let from = Lie {
                aside: (-0.2, 0.),
                turned: -3.,
                ..Lie::TOP
            };
            (Lie::SECOND, 1., from.towards(Lie::TOP, dealt), dealt)
        } else {
            (
                Lie::THIRD.towards(Lie::SECOND, dealt),
                dealt,
                Lie::SECOND.towards(Lie::TOP, dealt),
                1.,
            )
        };
        // The blank card shows its picture on the way.
        let shown = match self.came {
            Some((since, Way::On | Way::Disliked)) => motion::faded(since, FADE, window),
            _ => 1.,
        };
        let blank = (shown < 1.).then(|| {
            div()
                .absolute()
                .inset_0()
                .rounded(radius)
                .bg(theme.over_window(0.17))
                .opacity(1. - shown)
        });
        let shows_play = self.is_over || !is_playing;
        let veil = shows_play.then(|| {
            div()
                .absolute()
                .inset_0()
                .rounded(radius)
                .bg(black().opacity(0.22))
        });
        let play = div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .child(
                PlayButton::new("cover-play", 64., |_, _, cx| roaming::toggle(cx))
                    .still()
                    .shown(shows_play)
                    .playing(is_playing),
            );
        let card = self.card(art, side, cx).children(blank).children(veil);
        let card = with_effect(card.child(play), top.effect(side, (1., 0.5), seen));
        let known = song.clone();
        let menu = move |_: &mut Window, cx: &mut App| {
            let track = Track::Song(known.id);
            let pick = Pick {
                podcast: None,
                track,
                song: known.clone(),
            };
            song_actions::about(Menu::new(), &[pick], cx)
        };
        let top = div()
            .id("card")
            .absolute()
            .inset_0()
            .cursor_pointer()
            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                this.is_over = *over;
                cx.notify();
            }))
            .on_click(|_, _, cx| roaming::toggle(cx))
            .child(card);
        // One that comes back lies down on the others, all else goes off the top.
        let (under, leaving) = if way == Way::Back {
            (leaving, Vec::new())
        } else {
            (Vec::new(), leaving)
        };
        div()
            .relative()
            .flex_none()
            .size(size)
            .child(sheet(0.09, Lie::THIRD, third))
            .child(sheet(0.17, second, 1.))
            .children(under)
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .child(ContextMenu::new("card-menu", top, menu)),
            )
            .children(leaving)
            .into_any_element()
    }

    fn words(
        &self,
        song: &Song,
        small: bool,
        window: &mut Window,
        cx: &App,
    ) -> impl IntoElement + use<> {
        let come = self.came.map_or(1., |(since, _)| {
            motion::since(since, COME, motion::EMPHASIZED_OUT, window, cx)
        });
        let theme = cx.theme();
        let album = song.album.id;
        let marks = song_marks::marks(song, false).enumerate();
        let marks = marks.map(|(at, (mark, tip))| match tip {
            Some(tip) => tipped(("mark", at), tip, mark).into_any_element(),
            None => mark.into_any_element(),
        });
        let from = lapis_ui::LinkText::new("album").link(song.album.name.clone(), move |_, cx| {
            navigator::go(Route::Album(album), cx);
        });
        div()
            .relative()
            .top(px(6. * (1. - come)))
            .opacity(come)
            .min_w_0()
            .child(
                div()
                    .text_size(px(if small { 24. } else { 30. }))
                    .line_height(relative(1.25))
                    .font_weight(FontWeight::BOLD)
                    .line_clamp(if small { 2 } else { 3 })
                    .text_ellipsis()
                    .child(SharedString::from(song.title.clone())),
            )
            .child(
                div()
                    .mt(px(8.))
                    .text_size(theme.text_emphasis)
                    .line_height(relative(1.4))
                    .text_color(theme.text_secondary)
                    .child(song_marks::artists(&song.artists)),
            )
            .child(
                div()
                    .mt(px(6.))
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(theme.text_small)
                    .line_height(relative(1.4))
                    .text_color(theme.text_tertiary)
                    .children(marks)
                    .child(div().min_w_0().truncate().child(from)),
            )
    }

    /// They keep their place from song to song: whoever skips again and again
    /// does not have to look for them.
    fn actions(
        &self,
        song: &Arc<Song>,
        narrow: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let row = div()
            .flex_none()
            .min_h(px(52.))
            .mt(px(if narrow { 18. } else { 28. }))
            .flex()
            .items_center()
            .gap(px(if narrow { 8. } else { 10. }));
        let playback = services(cx).playback.read(cx);
        let roam = roaming::roam(playback);
        let has_failed = matches!(playback.snapshot().state, PlayState::Failed(_));
        let (begun, waits) = (roam.has_begun(), roam.is_waiting() && !has_failed);
        if !Self::is_on(cx) {
            let label = if begun {
                "继续漫游"
            } else {
                "开始漫游"
            };
            let start = Button::new("start", label)
                .icon(IconName::PlayFilled)
                .variant(ButtonVariant::Primary)
                .on_click(|_, _, cx| roaming::toggle(cx));
            return row.child(start).into_any_element();
        }
        let id = song.id;
        let liked = services(cx).library.read(cx).is_liked(id);
        let grown = self.popped.map_or(1., |since| {
            let done = motion::since(since, POP, gpui_base::Easing::Linear, window, cx);
            let ease = |part: f32| gpui_base::Easing::EaseOut.sample(part);
            if done < 0.5 {
                0.82 + 0.34 * ease(done * 2.)
            } else {
                1.16 - 0.16 * ease(done * 2. - 1.)
            }
        });
        let reasons = self.reasons.as_ref().map(|(_, reasons)| reasons.clone());
        let dislike = DropdownMenu::new(
            "dislike",
            LargeButton::new("dislike-button", IconName::ThumbsDown).tooltip("不喜欢"),
            move |_, cx| match &reasons {
                Some(reasons) => roaming::reasons_menu(reasons, roaming::dislike, cx),
                None => Menu::new(),
            },
        );
        let (heart, tip) = if liked {
            (IconName::HeartFilled, "取消喜欢")
        } else {
            (IconName::Heart, "喜欢")
        };
        let like = LargeButton::new("like", heart)
            .lit(liked)
            .grown(grown)
            .tooltip(tip)
            .on_click(cx.listener(move |this, _, _, cx| this.give(id, cx)));
        let next = LargeButton::new("next", IconName::SkipForwardFilled)
            .label("下一首")
            .narrow(narrow)
            .waits(waits)
            .on_click(move |_, _, cx| {
                let player = services(cx).engine.player();
                if has_failed {
                    player.resume();
                } else {
                    player.next();
                }
            });
        let keep = IconButton::new("keep", IconName::ListPlus)
            .tooltip("收藏到歌单")
            .locked(account::locked(Act::Keep, cx))
            .on_click(move |_, _, cx| dialogs::collect(vec![id], cx));
        let comments = IconButton::new("comments", IconName::MessageCircle)
            .tooltip("评论")
            .on_click(|_, _, cx| side_panel::show_comments(cx));
        let more = DropdownMenu::new(
            "more",
            IconButton::new("more-button", IconName::Ellipsis).tooltip("更多"),
            crate::track_menu::current,
        );
        row.child(dislike)
            .child(like)
            .child(next)
            .child(
                div()
                    .ml(px(4.))
                    .flex()
                    .when(!narrow, |small| small.child(keep).child(comments))
                    .child(more),
            )
            .into_any_element()
    }

    /// In place of a song, if there is a reason why there is none.
    fn message(&self, cx: &App) -> Option<Message> {
        if !account::is_signed_in(cx) {
            return Some(
                Message::new(IconName::CircleUser, "登录后才能看到")
                    .text("漫游从你听过、喜欢过的歌开始")
                    .page()
                    .action(
                        Button::new("sign-in", "登录")
                            .icon(IconName::User)
                            .variant(ButtonVariant::Primary)
                            .on_click(|_, _, cx| login::open(cx)),
                    ),
            );
        }
        if self.song.is_some() {
            return None;
        }
        let again = |_: &mut Window, cx: &mut App| roaming::prepare(cx);
        let offline = services(cx).network.read(cx).is_offline().then(|| {
            lapis_model::Error::new(lapis_model::ErrorKind::Offline, "there is no network")
        });
        let error = roaming::failure(cx).or(offline)?;
        if error.kind == lapis_model::ErrorKind::NotFound {
            return Some(
                Message::new(IconName::Radio, "暂时没有可以漫游的歌")
                    .text("多听几首，或者过一会儿再来")
                    .page()
                    .action(pages::retry(again)),
            );
        }
        Some(pages::failure(&error, again))
    }
}

impl Page for RoamPage {
    fn scroll(&self) -> &PageScroll {
        &self.scroll
    }

    fn headline(_: &Entity<Self>, _: &mut Window, _: &mut App) -> Option<Headline> {
        None
    }
}

impl Render for RoamPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let usage = ComponentUse::new(&META);
        let message = self.message(cx);
        let song = self.song.clone().filter(|_| message.is_none());
        let frame = PageFrame::new("roam", &self.scroll).child(self.header(song.is_some(), cx));
        if let Some(message) = message {
            return usage.tag(div().size_full().child(frame.child(message)));
        }
        let width = page_width(window, cx).as_f32();
        let height = window.viewport_size().height.as_f32();
        let room = height - metrics::TOP_BAR - metrics::BAR_ROOM - 16.;
        let (small, narrow) = (width <= 800., width <= 640.);
        let side = if narrow {
            (0.38 * width).min(300.)
        } else {
            (0.4 * width).min(460.).min(room - 78. - 44.)
        };
        let side = side.max(120.).round();
        let stage = div()
            .w_full()
            // As high as the page, so that it never scrolls.
            .h(px((room - 76.).max(side + 40.)))
            .px(px(metrics::GUTTER))
            .pb(px(40.))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(if narrow {
                48.
            } else if small {
                56.
            } else {
                72.
            }));
        let beside = div()
            .w(px(400.))
            .flex_shrink(1.)
            .min_w_0()
            .min_h(px(side))
            .when(!narrow, |beside| beside.h(px(side)))
            .flex()
            .flex_col()
            .justify_end();
        let stage = match song {
            Some(song) => {
                let deck = self.deck(&song, side, window, cx);
                let words = self.words(&song, small, window, cx);
                let actions = self.actions(&song, narrow, window, cx);
                stage.child(deck).child(beside.child(words).child(actions))
            }
            None => {
                let theme = cx.theme();
                let radius = theme.radius_lg;
                let sheet = |shade: f32, lie: Lie| {
                    let ground = div().size(px(side)).rounded(radius);
                    div().absolute().inset_0().child(with_effect(
                        ground.bg(theme.over_window(shade)),
                        lie.effect(side, (1., 0.5), 1.),
                    ))
                };
                let bar = |part: f32, height: f32| {
                    Skeleton::new()
                        .w(relative(part))
                        .h(px(height))
                        .rounded_full()
                };
                let card = div()
                    .relative()
                    .flex_none()
                    .size(px(side))
                    .child(sheet(0.03, Lie::THIRD))
                    .child(sheet(0.05, Lie::SECOND))
                    .child(div().absolute().inset_0().rounded(radius).bg(theme.window))
                    .child(Skeleton::new().absolute().size_full().rounded(radius));
                stage.child(card).child(
                    beside
                        .gap(px(14.))
                        .child(bar(0.7, 20.))
                        .child(bar(0.4, 11.))
                        .child(bar(0.54, 9.))
                        .child(
                            div()
                                .mt(px(14.))
                                .h(px(52.))
                                .flex()
                                .items_center()
                                .child(Skeleton::new().w(px(116.)).h(px(32.)).rounded(px(8.))),
                        ),
                )
            }
        };
        usage.tag(div().size_full().child(frame.child(stage)))
    }
}
