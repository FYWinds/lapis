//! Somebody's page, or one's own: playlists, what they play most, whom they
//! follow.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, FontWeight, Global, IntoElement,
    Render, SharedString, Window, div, prelude::*, px,
};
use gpui_base::Easing;
use gpui_base::input::InputState;
use lapis_model::{
    Error, ErrorKind, Origin, Person, PlaylistKind, PlaylistSummary, RankedSong, RankingSpan,
    Scene, UserId, UserProfile,
};
use lapis_player::queue::Source;
use lapis_store::CacheKey;
use lapis_ui::format::{Calendar, count, thousands};
use lapis_ui::{
    ActiveTheme, Badge, BadgeTone, Button, ButtonVariant, Card, CardGrid, CardShape, ComponentMeta,
    ComponentUse, CoverArt, FindField, Icon, IconButton, IconName, Message, PageFrame, PageHeader,
    PageScroll, Section, Segmented, Skeleton, Tabs, TrackColumn, TrackRow, TrackTable,
    component_meta, metrics, motion, tipped,
};

use super::common;
use crate::asked::{Answered, Asked};
use crate::navigator::{HEADLINE_COVER, Headline, Page};
use crate::playback::Turned;
use crate::route::Route;
use crate::services::services;
use crate::song_actions::copy_link;
use crate::song_list::{Entry, ListSpec, SongList};
use crate::things::Thing;
use crate::{account, artwork, cards, dialogs, people};

static META: ComponentMeta = component_meta!("PersonPage");

/// So many playlists of a kind at first; the others behind a button.
const FEW: usize = 12;
/// How long each of the others takes to appear, and how many of them do one
/// after another.
const APPEAR: Duration = Duration::from_millis(220);
const ONE_BY_ONE: usize = 10;
const PENDING: usize = 14;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Playlists,
    Ranking,
    Follows,
}

const TABS: [(Tab, &str); 3] = [
    (Tab::Playlists, "歌单"),
    (Tab::Ranking, "听歌排行"),
    (Tab::Follows, "关注"),
];

const SPANS: [(RankingSpan, &str); 2] = [
    (RankingSpan::Week, "最近一周"),
    (RankingSpan::AllTime, "所有时间"),
];

struct Ranking {
    /// The playing song is to be shown once it is there.
    shows_playing: bool,
    songs: Entity<Asked<Vec<RankedSong>>>,
    list: Option<Entity<SongList>>,
}

pub struct PersonPage {
    id: UserId,
    /// It was the page of who is signed in when it was opened.
    is_mine: bool,
    profile: Entity<Asked<UserProfile>>,
    playlists: Entity<Asked<Vec<PlaylistSummary>>>,
    follows: Option<Entity<Asked<Vec<Person>>>>,
    rankings: HashMap<RankingSpan, Ranking>,
    span: RankingSpan,
    tab: Tab,
    turned: Option<Instant>,
    /// When all playlists of one kind were asked for: those they made, and the
    /// others.
    unfolded: [Option<Instant>; 2],
    find: Entity<InputState>,
    scroll: PageScroll,
}

/// Who was signed in last, whose page is still their own after they left.
struct Me(UserId);

impl Global for Me {}

fn is_signed_in_as(id: UserId, cx: &App) -> bool {
    let library = services(cx).library.read(cx);
    library.user().is_some_and(|me| me.user.id == id)
}

fn is_own(id: UserId, cx: &mut App) -> bool {
    if is_signed_in_as(id, cx) {
        cx.set_global(Me(id));
        return true;
    }
    !account::is_signed_in(cx) && cx.try_global::<Me>().is_some_and(|me| me.0 == id)
}

impl PersonPage {
    pub fn new(id: UserId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (playback, collection, library) = {
            let services = services(cx);
            (
                services.playback.clone(),
                services.collection.clone(),
                services.library.clone(),
            )
        };
        cx.subscribe(&playback, |_, _, _: &Turned, cx| cx.notify())
            .detach();
        cx.observe(&collection, |_, _, cx| cx.notify()).detach();
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        let back = |this: &mut Self, cx: &mut Context<Self>| {
            // Whom one stopped following is gone from the list by then.
            if this.is_mine
                && let Some(follows) = &this.follows
            {
                follows.update(cx, |follows, cx| follows.again(cx));
            }
        };
        common::on_return(Route::Person(id), back, cx);
        let profile = cx.new(|cx| {
            Asked::new(
                move || CacheKey::other(&format!("user/{id}")),
                move |it| it.user(id),
                cx,
            )
        });
        cx.observe(&profile, |_, _, cx| cx.notify()).detach();
        let playlists = cx.new(|cx| {
            Asked::new(
                move || CacheKey::other(&format!("user_playlists/{id}")),
                move |it| it.user_playlists(id),
                cx,
            )
        });
        cx.observe(&playlists, |_, _, cx| cx.notify()).detach();
        let find = cx.new(|cx| InputState::new(window, cx).placeholder("在关注里找"));
        cx.observe(&find, |_, _, cx| cx.notify()).detach();
        Self {
            id,
            is_mine: is_own(id, cx),
            profile,
            playlists,
            follows: None,
            rankings: HashMap::new(),
            span: RankingSpan::Week,
            tab: Tab::Playlists,
            turned: None,
            unfolded: [None; 2],
            find,
            scroll: PageScroll::new(),
        }
    }

    fn turn_to(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.tab == tab {
            return;
        }
        self.tab = tab;
        self.turned = Some(Instant::now());
        for (span, ranking) in &self.rankings {
            if let Some(list) = &ranking.list {
                let is_shown = tab == Tab::Ranking && *span == self.span;
                list.update(cx, |list, cx| list.set_shown(is_shown, cx));
            }
        }
        cx.notify();
    }

    fn look_at(&mut self, span: RankingSpan, cx: &mut Context<Self>) {
        self.span = span;
        for (its, ranking) in &self.rankings {
            if let Some(list) = &ranking.list {
                list.update(cx, |list, cx| list.set_shown(*its == span, cx));
            }
        }
        cx.notify();
    }

    fn ask_for_follows(&mut self, cx: &mut Context<Self>) -> Entity<Asked<Vec<Person>>> {
        let id = self.id;
        let follows = self.follows.get_or_insert_with(|| {
            let follows = cx.new(|cx| Asked::fleeting(move |it| it.followed_users(id), cx));
            cx.observe(&follows, |_, _, cx| cx.notify()).detach();
            follows
        });
        follows.clone()
    }

    fn ask_for_ranking(&mut self, cx: &mut Context<Self>) {
        let (id, span) = (self.id, self.span);
        if self.rankings.contains_key(&span) {
            return;
        }
        let songs = cx.new(|cx| Asked::fleeting(move |it| it.listening_ranking(id, span), cx));
        cx.observe(&songs, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&songs, move |this, _, _: &Answered, cx| {
            this.list_ranking(span, cx);
        })
        .detach();
        self.rankings.insert(
            span,
            Ranking {
                shows_playing: false,
                songs,
                list: None,
            },
        );
    }

    fn list_ranking(&mut self, span: RankingSpan, cx: &mut Context<Self>) {
        let name = self.name(cx).unwrap_or_default();
        let Some(ranking) = self.rankings.get_mut(&span) else {
            return;
        };
        let Some(songs) = ranking.songs.read(cx).value() else {
            return;
        };
        let most = songs.iter().map(|it| it.play_count).max();
        let entries: Arc<[Entry]> = (songs.iter())
            .map(|ranked| Entry {
                plays: Some(ranked.play_count),
                ..Entry::from(Arc::new(ranked.song.clone()))
            })
            .collect();
        let songs = songs.iter().map(|ranked| ranked.song.clone()).collect();
        let shared = services(cx).songs.clone();
        shared.update(cx, |shared, cx| shared.add(songs, cx));
        let mut spec = ListSpec::new(Source {
            origin: Origin::Ranking(self.id, span),
            name: format!("{name}的听歌排行").into(),
            scene: Scene::Elsewhere,
        });
        spec.columns = Rc::new(|_, _| {
            use TrackColumn::*;
            vec![Index, Cover, Title, Album, Like, Times]
        });
        spec.most_plays = most;
        let list = cx.new(|cx| SongList::new(entries, spec, self.scroll.clone(), cx));
        cx.observe(&list, |_, _, cx| cx.notify()).detach();
        if std::mem::take(&mut ranking.shows_playing) {
            list.read(cx).show_playing(cx);
        }
        ranking.list = Some(list);
        cx.notify();
    }

    fn name(&self, cx: &App) -> Option<Arc<str>> {
        let profile = self.profile.read(cx).value()?;
        Some(profile.person.user.name.clone())
    }

    /// Whom they follow by now, the user of this application also in this
    /// minute.
    fn follow_count(&self, profile: &UserProfile, cx: &App) -> u64 {
        let follows = self.follows.as_ref().and_then(|it| it.read(cx).value());
        match follows {
            Some(all) if self.is_mine => {
                let followed = all.iter().filter(|it| people::is_followed(it, cx));
                followed.count() as u64
            }
            _ => profile.follow_count,
        }
    }

    // Drawing.

    fn header(
        &self,
        profile: &UserProfile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PageHeader {
        let person = &profile.person;
        let size = PageHeader::portrait_size(window, cx);
        let mut header = PageHeader::new("header", &self.scroll, person.user.name.clone())
            .portrait(account::avatar(&person.user, size, window, cx))
            .introduction(person.signature.clone())
            .mark(tipped(
                "level",
                "等级",
                Badge::new(format!("Lv.{}", profile.level)),
            ));
        if self.is_mine {
            let library = services(cx).library.read(cx);
            let level = library.user().map(|me| me.membership);
            if let Some(badge) = level.and_then(account::membership) {
                header = header.mark(badge);
            }
        } else if profile.is_member {
            header = header.mark(Badge::new("会员").tone(BadgeTone::Accent));
        }
        if let Some(words) = &profile.verified_as {
            let badge = Badge::new(words.clone()).tone(BadgeTone::Gold).gives_way();
            header = header.mark(div().min_w(px(0.)).max_w_full().child(tipped(
                "verified",
                words.clone(),
                badge,
            )));
        }
        let is_followed = people::is_followed(person, cx);
        if !self.is_mine && person.follows_back && !is_followed {
            header = header.mark(Badge::new("关注了你").tone(BadgeTone::Line));
        }
        if let Some(at) = profile.joined_at {
            header = header.fact(format!("{} 年加入", Calendar::now().day(at).year()));
        }
        let (id, name) = (self.id, person.user.name.clone());
        let share = move |cx: &mut App| copy_link("user/home", id.0, &name, cx);
        header = if self.is_mine {
            header.action(
                Button::new("share", "复制主页链接")
                    .icon(IconName::Link)
                    .on_click(move |_, _, cx| share(cx)),
            )
        } else {
            header
                .action(people::follow_button(person, None, cx))
                .action(
                    IconButton::new("share", IconName::Link)
                        .tooltip("复制链接")
                        .on_click(move |_, _, cx| share(cx)),
                )
        };
        // The user themselves is one of them, or was.
        let fans = person.fan_count.unwrap_or(0) + u64::from(is_followed && !person.followed);
        let fans = fans.saturating_sub(u64::from(!is_followed && person.followed));
        let narrow = lapis_ui::page_width(window, cx) < px(700.);
        let theme = cx.theme();
        let hover = theme.hover;
        let number = |value: u64, name: &'static str| {
            div()
                .min_w(px(72.))
                .px(px(12.))
                .py(px(6.))
                .rounded(theme.radius_md)
                .when(!narrow, |it| it.text_center())
                .child(
                    div()
                        .text_size(px(20.))
                        .line_height(px(26.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(count(value)),
                )
                .child(
                    div()
                        .text_size(theme.text_small)
                        .text_color(theme.text_tertiary)
                        .child(name),
                )
        };
        let follows = number(self.follow_count(profile, cx), "关注")
            .id("follows")
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .on_click(cx.listener(|this, _, _, cx| this.turn_to(Tab::Follows, cx)));
        let numbers = div()
            .flex()
            .gap(px(4.))
            .when(narrow, |it| it.ml(px(-12.)))
            .child(follows)
            .children(person.fan_count.map(|_| number(fans, "粉丝")))
            .child(number(profile.listened_count, "听过的歌"));
        header.aside(numbers)
    }

    fn tabs(&self, follows: Option<u64>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let selected = TABS.iter().position(|(tab, _)| *tab == self.tab);
        let this = cx.entity();
        let mut row = Tabs::new("tabs", selected.unwrap_or(0))
            .items(TABS.map(|(_, label)| label))
            .divider(true)
            .on_change(move |index, _, cx| {
                this.update(cx, |this, cx| this.turn_to(TABS[index].0, cx));
            });
        if let Some(follows) = follows.filter(|count| *count > 0) {
            row = row.count(2, thousands(follows as usize));
        }
        let has_people = (self.follows.as_ref())
            .and_then(|it| it.read(cx).value())
            .is_some_and(|all| !all.is_empty());
        if self.tab == Tab::Follows && has_people {
            row = row.tools(FindField::new("find", &self.find));
        }
        common::section().child(row)
    }

    /// What stands in a tab that could not be filled.
    fn failed<T: Clone + Send + 'static>(records: &Entity<Asked<T>>, error: &Error) -> AnyElement {
        let records = records.clone();
        let retry = move |_: &mut Window, cx: &mut App| {
            records.update(cx, |records, cx| records.again(cx));
        };
        let gone = Message::new(IconName::CircleAlert, "没能加载出来");
        let trouble = common::trouble(error, gone, retry).below(px(HEADER));
        trouble.into_any_element()
    }

    fn playlists(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        // Those of the user are the ones of the sidebar, as they are now.
        let library = services(cx).library.read(cx);
        let mine = library.playlists().value().filter(|_| self.is_mine);
        let Some(all) = mine.or_else(|| self.playlists.read(cx).value()).cloned() else {
            if let Some(error) = self.playlists.read(cx).load().error() {
                return div().child(Self::failed(&self.playlists, error));
            }
            return div().child(Section::new("made", "创建的歌单").child(CardGrid::new(
                CardShape::Square,
                6,
                |at, width, _, _| Card::loading(CardShape::Square, width, at).into_any_element(),
            )));
        };
        let is_own = |it: &PlaylistSummary| {
            matches!(it.kind, PlaylistKind::Own | PlaylistKind::Liked)
                || it.owner.as_ref().is_some_and(|owner| owner.id == self.id)
        };
        let (made, kept): (Vec<_>, Vec<_>) = all.into_iter().partition(is_own);
        if made.is_empty() && kept.is_empty() {
            return div().child(if self.is_mine {
                let create = Button::new("create", "新建歌单").icon(IconName::Plus);
                Message::new(IconName::ListMusic, "还没有歌单")
                    .action(create.on_click(|_, _, cx| dialogs::new_playlist(cx)))
            } else {
                let name = self.name(cx).unwrap_or_default();
                Message::new(IconName::ListMusic, format!("{name} 还没有公开的歌单"))
            });
        }
        let create = self.is_mine.then(|| {
            Button::new("create", "新建")
                .icon(IconName::Plus)
                .variant(ButtonVariant::Ghost)
                .small()
                .on_click(|_, _, cx| dialogs::new_playlist(cx))
        });
        div()
            .children(self.group(0, made, create, window, cx))
            .children(self.group(1, kept, None, window, cx))
    }

    /// The playlists they made, or those they collected.
    fn group(
        &self,
        which: usize,
        all: Vec<PlaylistSummary>,
        tool: Option<Button>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        if all.is_empty() {
            return None;
        }
        let total = all.len();
        let unfolded = self.unfolded[which];
        let count = if unfolded.is_some() {
            total
        } else {
            total.min(FEW)
        };
        let all: Rc<[PlaylistSummary]> = all.into();
        let names = all.clone();
        let is_mine = self.is_mine;
        // Asks for the next frame here: cards out of view are not drawn.
        let last = motion::stagger(ONE_BY_ONE - 1, ONE_BY_ONE);
        let runs = unfolded
            .filter(|at| motion::since(*at, last + APPEAR, Easing::Linear, window, cx) < 1.);
        let grid = CardGrid::new(CardShape::Square, count, move |at, width, window, cx| {
            let it = &all[at];
            let songs = it
                .song_count
                .map(|songs| format!("{} 首", thousands(songs as usize)));
            let line = if which == 0 {
                songs
            } else {
                it.owner.as_ref().map(|owner| owner.name.to_string())
            };
            let mut card = cards::of(Thing::from(it), CardShape::Square, width, window, cx);
            if let Some(line) = line {
                card = card.details(line);
            }
            if is_mine && it.private {
                card = card.corner(Some(IconName::Lock), "");
            } else if !is_mine || which == 1 {
                card = card.corner(
                    Some(IconName::PlayFilled),
                    lapis_ui::format::count(it.play_count),
                );
            }
            let Some(since) = runs.filter(|_| at >= FEW) else {
                return card.into_any_element();
            };
            let delay = motion::stagger((at - FEW).min(ONE_BY_ONE - 1), ONE_BY_ONE);
            let past = since.elapsed().saturating_sub(motion::paced(delay));
            let part = (past.as_secs_f32() / motion::paced(APPEAR).as_secs_f32()).min(1.);
            let part = Easing::EaseOut.sample(part);
            div().opacity(part).child(card).into_any_element()
        })
        .titles(move |at| names[at].title.clone().into());
        let (id, title) = [("made", "创建的歌单"), ("kept", "收藏的歌单")][which];
        let mut section = Section::new(id, title).note(thousands(total)).child(grid);
        if let Some(tool) = tool {
            section = section.tool(tool);
        }
        if count < total {
            let this = cx.entity();
            let more = Button::new("all", format!("显示全部 {total} 个"))
                .variant(ButtonVariant::Ghost)
                .on_click(move |_, _, cx| {
                    this.update(cx, |this, cx| {
                        this.unfolded[which] = Some(Instant::now());
                        cx.notify();
                    });
                });
            let more = div().pt(px(14.)).flex().justify_center().child(more);
            section = section.child(more);
        }
        Some(div().id(id).child(section))
    }

    fn ranking(&mut self, profile: &UserProfile, cx: &mut Context<Self>) -> Div {
        let name = &profile.person.user.name;
        let hidden = || {
            let hidden = Message::new(IconName::Lock, "听歌排行没有公开");
            div().child(hidden.text(format!("{name} 设成了只有自己能看到")))
        };
        if !self.is_mine && !profile.shows_ranking {
            return hidden();
        }
        self.ask_for_ranking(cx);
        let Some(ranking) = self.rankings.get(&self.span) else {
            return div();
        };
        let state = ranking.songs.read(cx);
        let error = state.load().error().filter(|_| state.value().is_none());
        if !self.is_mine && error.is_some_and(|error| error.kind == ErrorKind::Denied) {
            return hidden();
        }
        let is_empty = state.value().is_none_or(Vec::is_empty);
        let selected = SPANS.iter().position(|(span, _)| *span == self.span);
        let this = cx.entity();
        let theme = cx.theme();
        let seen = self.is_mine.then(|| {
            let (icon, words) = if profile.shows_ranking {
                (IconName::Eye, "别人也能看到")
            } else {
                (IconName::EyeOff, "只有你能看到")
            };
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(theme.text_small)
                .text_color(theme.text_tertiary)
                .child(Icon::new(icon).size(px(14.)))
                .child(words)
        });
        let list = ranking.list.clone();
        let play = Button::new("play-ranking", "播放")
            .icon(IconName::PlayFilled)
            .small()
            .disabled(is_empty)
            .on_click(move |_, _, cx| {
                if let Some(list) = &list {
                    list.update(cx, |list, cx| list.play_anew(cx));
                }
            });
        let bar = div()
            .px(px(metrics::GUTTER))
            .pb(px(10.))
            .flex()
            .items_center()
            .gap(px(14.))
            .child(
                Segmented::new("span", selected.unwrap_or(0))
                    .items(SPANS.map(|(_, name)| name))
                    .on_change(move |index, _, cx| {
                        this.update(cx, |this, cx| this.look_at(SPANS[index].0, cx));
                    }),
            )
            .children(seen)
            .child(div().flex_1())
            .child(play);
        let content = match (&ranking.list, error) {
            (_, Some(error)) => Self::failed(&ranking.songs, error),
            (Some(_), None) if is_empty => {
                let none = if self.span == RankingSpan::Week {
                    "最近一周没有听歌"
                } else {
                    "还没有听歌记录"
                };
                Message::new(IconName::Chart, none).into_any_element()
            }
            (Some(list), None) => list.clone().into_any_element(),
            (None, None) => TrackTable::new("pending", PENDING, &self.scroll, |index, _, _| {
                TrackRow::loading(index, index)
            })
            .columns(|_| {
                use TrackColumn::*;
                vec![Index, Cover, Title, Album, Times]
            })
            .into_any_element(),
        };
        div().pt(px(6.)).child(bar).child(content)
    }

    fn follows(&mut self, cx: &mut Context<Self>) -> Div {
        let follows = self.ask_for_follows(cx);
        let state = follows.read(cx);
        let Some(all) = state.value() else {
            if let Some(error) = state.load().error() {
                return div().child(Self::failed(&follows, error));
            }
            let pending = CardGrid::new(people::SHAPE, PENDING, |at, width, _, _| {
                people::pending(people::Among::Friends, width, at).into_any_element()
            });
            return div().pt(px(6.)).child(pending.rows_of(people::ROW, 2.));
        };
        if all.is_empty() {
            let title = if self.is_mine {
                "你还没有关注任何人".to_owned()
            } else {
                format!("{} 没有关注任何人", self.name(cx).unwrap_or_default())
            };
            return div().child(Message::new(IconName::Users, title));
        }
        let words = self.find.read(cx).value().trim().to_lowercase();
        let found: Rc<[Person]> = (all.iter())
            .filter(|it| words.is_empty() || it.user.name.to_lowercase().contains(&words))
            .cloned()
            .collect();
        if found.is_empty() {
            return div().child(Message::new(IconName::Search, "没有找到").text("换个词试试"));
        }
        let names = found.clone();
        let count = found.len();
        let grid = CardGrid::new(people::SHAPE, count, move |at, width, window, cx| {
            people::row(&found[at], people::Among::Friends, width, window, cx).into_any_element()
        })
        .rows_of(people::ROW, 2.)
        .titles(move |at| names[at].user.name.clone().into());
        div().pt(px(6.)).pb(px(20.)).child(grid)
    }
}

/// The room of the header and the tabs, for what stands in the middle of the
/// rest.
const HEADER: f32 = 250.;

fn numbers_pending() -> impl IntoElement {
    let bar = |width: f32, height: f32| Skeleton::new().w(px(width)).h(px(height)).rounded_full();
    let number = move || {
        div()
            .w(px(72.))
            .h(px(55.))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.))
            .child(bar(34., 14.))
            .child(bar(26., 9.))
    };
    div()
        .flex()
        .gap(px(4.))
        .children((0..3).map(move |_| number()))
}

impl Page for PersonPage {
    fn scroll(&self) -> &PageScroll {
        &self.scroll
    }

    fn show_playing(this: &Entity<Self>, cx: &mut App) {
        let id = this.read(cx).id;
        let source = services(cx).playback.read(cx).snapshot().queue.source();
        let span = match source.map(|source| source.origin) {
            Some(Origin::Ranking(whose, span)) if whose == id => span,
            _ => return,
        };
        this.update(cx, |this, cx| {
            this.turn_to(Tab::Ranking, cx);
            this.look_at(span, cx);
            this.ask_for_ranking(cx);
            if let Some(ranking) = this.rankings.get_mut(&span) {
                match &ranking.list {
                    Some(list) => list.read(cx).show_playing(cx),
                    None => ranking.shows_playing = true,
                }
            }
        });
    }

    fn headline(this: &Entity<Self>, window: &mut Window, cx: &mut App) -> Option<Headline> {
        let user = this.read(cx).profile.read(cx).value()?.person.user.clone();
        let cover = artwork::cover(&user.avatar, user.id.0, px(HEADLINE_COVER), window, cx);
        let cover = match cover {
            CoverArt::Picture(_) => cover,
            _ => CoverArt::Sign(IconName::User),
        };
        Some(Headline {
            title: SharedString::from(user.name),
            cover,
            playing: false,
            play: None,
        })
    }
}

impl Render for PersonPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = PageFrame::new(("person", self.id.0), &self.scroll);
        if self.is_mine && !is_signed_in_as(self.id, cx) {
            let nobody = Error::new(ErrorKind::SignedOut, "nobody is signed in");
            let page = frame.child(super::failure(&nobody, |_, _| {}));
            return ComponentUse::new(&META).tag(page);
        }
        let state = self.profile.read(cx).load();
        let error = state.error().cloned();
        let is_gone = error.as_ref().is_some_and(common::is_gone);
        let page = match state.value().filter(|_| !is_gone).cloned() {
            Some(profile) => {
                let body = match self.tab {
                    Tab::Playlists => self.playlists(window, cx).pt(px(6.)),
                    Tab::Ranking => self.ranking(&profile, cx),
                    Tab::Follows => self.follows(cx),
                };
                let follows = self.follow_count(&profile, cx);
                let mut frame = frame
                    .child(self.header(&profile, window, cx))
                    .child(self.tabs(Some(follows), cx))
                    .child(common::come(body, self.turned, window, cx));
                let list = (self.rankings.get(&self.span))
                    .filter(|_| self.tab == Tab::Ranking)
                    .and_then(|ranking| ranking.list.clone());
                if let Some(list) = list {
                    for floating in SongList::above(&list, window, cx) {
                        frame = frame.above(floating);
                    }
                }
                frame
            }
            None => match error {
                Some(_) if is_gone => {
                    let gone = Message::new(IconName::UserX, "找不到这个用户")
                        .text("账号可能已经注销，或者链接不对")
                        .action(common::back("返回").icon(IconName::ArrowLeft));
                    frame.child(gone.page())
                }
                Some(error) => {
                    let profile = self.profile.clone();
                    let playlists = self.playlists.clone();
                    let retry = move |_: &mut Window, cx: &mut App| {
                        profile.update(cx, |it, cx| it.again(cx));
                        playlists.update(cx, |it, cx| it.again(cx));
                    };
                    let gone = Message::new(IconName::UserX, "找不到这个用户");
                    frame.child(common::trouble(&error, gone, retry))
                }
                None => {
                    let pending = CardGrid::new(CardShape::Square, 6, |at, width, _, _| {
                        Card::loading(CardShape::Square, width, at).into_any_element()
                    });
                    frame
                        .child(PageHeader::loading_portrait(
                            numbers_pending().into_any_element(),
                            window,
                            cx,
                        ))
                        .child(self.tabs(None, cx))
                        .child(Section::new("made", "创建的歌单").child(pending))
                }
            },
        };
        ComponentUse::new(&META).tag(page)
    }
}
