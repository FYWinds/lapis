//! A user's profile page, or the signed-in user's own: playlists, most played
//! songs and followed users.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, FontWeight, IntoElement, Render,
    SharedString, Window, div, prelude::*, px,
};
use gpui_base::Easing;
use gpui_base::input::InputState;
use lapis_find::Query;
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
use super::listing::Listing;
use crate::data::artwork;
use crate::data::asked::{Answered, Asked};
use crate::dialogs;
use crate::messages;
use crate::playing::playback::Turned;
use crate::search;
use crate::services::services;
use crate::shell::account::{self, Act};
use crate::shell::navigator::{HEADLINE_COVER, Headline, Page};
use crate::song_list::{Entry, ListSpec};
use crate::text;
use crate::things::Thing;
use crate::things::song_actions::copy_link;
use crate::things::{cards, people};

static META: ComponentMeta = component_meta!("PersonPage");

/// Playlists shown per section until the user expands it.
const FEW: usize = 12;
/// Duration of the fade-in of each additional playlist, and how many of them
/// are staggered.
const APPEAR: Duration = Duration::from_millis(220);
const ONE_BY_ONE: usize = 10;
const PENDING: usize = 14;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Playlists,
    Ranking,
    Follows,
}

fn tabs() -> [(Tab, &'static str); 3] {
    [
        (Tab::Playlists, text::common::playlist()),
        (Tab::Ranking, text::person::ranking()),
        (Tab::Follows, text::person::follows()),
    ]
}

fn spans() -> [(RankingSpan, &'static str); 2] {
    [
        (RankingSpan::Week, text::person::ranking_week()),
        (RankingSpan::AllTime, text::person::ranking_all_time()),
    ]
}

struct Ranking {
    songs: Entity<Asked<Arc<Vec<RankedSong>>>>,
    /// The songs that `listing` was built from.
    listed: Option<Arc<Vec<RankedSong>>>,
    listing: Listing,
}

pub struct PersonPage {
    id: UserId,
    /// Whether this was the signed-in user's page when it was opened.
    is_mine: bool,
    profile: Entity<Asked<UserProfile>>,
    playlists: Entity<Asked<Vec<PlaylistSummary>>>,
    follows: Option<Entity<Asked<Vec<Person>>>>,
    rankings: HashMap<RankingSpan, Ranking>,
    span: RankingSpan,
    tab: Tab,
    turned: Option<Instant>,
    /// When the sections were expanded: created playlists, then saved ones.
    unfolded: [Option<Instant>; 2],
    find: Entity<InputState>,
    query: Query,
    scroll: PageScroll,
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
        let profile =
            cx.new(|cx| Asked::new(move || CacheKey::user(id), move |it| it.user(id), cx));
        cx.observe(&profile, |_, _, cx| cx.notify()).detach();
        let playlists = cx.new(|cx| {
            Asked::new(
                move || CacheKey::user_playlists(id),
                move |it| it.user_playlists(id),
                cx,
            )
        });
        cx.observe(&playlists, |_, _, cx| cx.notify()).detach();
        let find =
            cx.new(|cx| InputState::new(window, cx).placeholder(text::person::find_follows()));
        cx.observe(&find, |this: &mut Self, find, cx| {
            if let Some(words) = search::typed(find.read(cx)) {
                this.query = Query::new(&words);
                cx.notify();
            }
        })
        .detach();
        Self {
            id,
            is_mine: library.read(cx).is_own(id),
            profile,
            playlists,
            follows: None,
            rankings: HashMap::new(),
            span: RankingSpan::Week,
            tab: Tab::Playlists,
            turned: None,
            unfolded: [None; 2],
            find,
            query: Query::new(""),
            scroll: PageScroll::new(),
        }
    }

    fn turn_to(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.tab == tab {
            return;
        }
        self.tab = tab;
        self.turned = Some(Instant::now());
        self.lists_changed(cx);
    }

    fn look_at(&mut self, span: RankingSpan, cx: &mut Context<Self>) {
        self.span = span;
        self.lists_changed(cx);
    }

    /// Tells each list whether it is on screen.
    fn lists_changed(&mut self, cx: &mut Context<Self>) {
        let shown = (self.tab == Tab::Ranking).then_some(self.span);
        for (span, ranking) in &mut self.rankings {
            ranking.listing.set_shown(Some(*span) == shown, cx);
        }
        cx.notify();
    }

    fn ask_for_follows(&mut self, cx: &mut Context<Self>) -> Entity<Asked<Vec<Person>>> {
        let id = self.id;
        let follows = self.follows.get_or_insert_with(|| {
            let key = move || CacheKey::user_follows(id);
            let follows = cx.new(|cx| Asked::new(key, move |it| it.followed_users(id), cx));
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
        let key = move || CacheKey::listening_ranking(id, span);
        let songs = cx.new(|cx| Asked::shared(key, move |it| it.listening_ranking(id, span), cx));
        cx.observe(&songs, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&songs, move |this, _, _: &Answered, cx| {
            this.list_ranking(span, cx);
        })
        .detach();
        self.rankings.insert(
            span,
            Ranking {
                songs,
                listed: None,
                listing: Listing::new(&self.scroll),
            },
        );
    }

    fn list_ranking(&mut self, span: RankingSpan, cx: &mut Context<Self>) {
        let name = self.name(cx).unwrap_or_default();
        let Some(ranking) = self.rankings.get_mut(&span) else {
            return;
        };
        let Some(songs) = ranking.songs.read(cx).value().cloned() else {
            return;
        };
        if ranking.listed.replace(songs.clone()).as_ref() == Some(&songs) {
            return;
        }
        let most = songs.iter().map(|it| it.play_count).max();
        let known: Vec<_> = (songs.iter())
            .map(|ranked| Arc::new(ranked.song.clone()))
            .collect();
        let entries = songs.iter().zip(&known).map(|(ranked, song)| Entry {
            plays: Some(ranked.play_count),
            ..Entry::from(song.clone())
        });
        let entries = entries.collect();
        let shared = services(cx).songs.clone();
        shared.update(cx, |shared, cx| shared.add(known, cx));
        let origin = Origin::Ranking(self.id, span);
        let spec = |_: &mut Context<Self>| {
            let mut spec = ListSpec::new(Source {
                origin,
                name: text::person::ranking_of(name).into(),
                scene: Scene::Elsewhere,
            });
            spec.columns = Rc::new(|_, _| {
                use TrackColumn::*;
                vec![Index, Cover, Title, Album, Like, Times]
            });
            spec.most_plays = most;
            spec
        };
        // `most_plays` is part of the spec, so the list has to be recreated.
        ranking.listing.clear();
        ranking.listing.show(entries, spec, cx);
        cx.notify();
    }

    fn name(&self, cx: &App) -> Option<Arc<str>> {
        let profile = self.profile.read(cx).value()?;
        Some(profile.person.user.name.clone())
    }

    /// The number of followed users. On the signed-in user's own page, changes
    /// made in this application are counted immediately.
    fn follow_count(&self, profile: &UserProfile, cx: &App) -> u64 {
        let follows = self.follows.as_ref().map(|it| it.read(cx));
        // The cached list may be out of date compared to the profile.
        let follows = follows.filter(|it| !it.is_old()).and_then(Asked::value);
        match follows {
            Some(all) if self.is_mine => {
                let followed = all.iter().filter(|it| people::is_followed(it, cx));
                followed.count() as u64
            }
            _ => profile.follow_count,
        }
    }

    // Rendering.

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
                text::person::level(),
                Badge::new(text::person::level_badge(profile.level)),
            ));
        if self.is_mine {
            let library = services(cx).library.read(cx);
            let level = library.user().map(|me| me.membership);
            if let Some(badge) = level.and_then(account::membership) {
                header = header.mark(badge);
            }
        } else if profile.is_member {
            header = header.mark(account::member());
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
            header = header.mark(Badge::new(text::person::follows_you()).tone(BadgeTone::Line));
        }
        if let Some(at) = profile.joined_at {
            header = header.fact(text::person::joined(Calendar::now().day(at).year()));
        }
        let (id, name) = (self.id, person.user.name.clone());
        let user = person.user.clone();
        let share = move |cx: &mut App| copy_link("user/home", id.0, &name, cx);
        header = if self.is_mine {
            header.action(
                Button::new("share", text::person::copy_link())
                    .icon(IconName::Link)
                    .on_click(move |_, _, cx| share(cx)),
            )
        } else {
            header
                .action(people::follow_button(person, None, cx))
                .action(
                    Button::new("message", text::messages::private())
                        .icon(IconName::Mail)
                        .locked(account::locked(Act::Message, cx))
                        .on_click(move |_, _, cx| messages::talk_to(user.clone(), cx)),
                )
                .action(
                    IconButton::new("share", IconName::Link)
                        .tooltip(text::common::copy_link())
                        .on_click(move |_, _, cx| share(cx)),
                )
        };
        // Adjust the count if the user has followed or unfollowed this person
        // since it was loaded.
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
        let follows = number(self.follow_count(profile, cx), text::person::follows())
            .id("follows")
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .on_click(cx.listener(|this, _, _, cx| this.turn_to(Tab::Follows, cx)));
        let numbers = div()
            .flex()
            .gap(px(4.))
            .when(narrow, |it| it.ml(px(-12.)))
            .child(follows)
            .children(person.fan_count.map(|_| number(fans, text::person::fans())))
            .child(number(profile.listened_count, text::person::listened()));
        header.aside(numbers)
    }

    fn tabs(&self, follows: Option<u64>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let this = cx.entity();
        let mut row = Tabs::new("tabs", self.tab)
            .items(tabs())
            .divider(true)
            .on_change(move |tab, _, cx| {
                this.update(cx, |this, cx| this.turn_to(tab, cx));
            });
        if let Some(follows) = follows.filter(|count| *count > 0) {
            row = row.count(Tab::Follows, thousands(follows as usize));
        }
        let has_people = (self.follows.as_ref())
            .and_then(|it| it.read(cx).value())
            .is_some_and(|all| !all.is_empty());
        if self.tab == Tab::Follows && has_people {
            row = row.tools(FindField::new("find", &self.find));
        }
        common::section().child(row)
    }

    /// The error message of a tab that failed to load.
    fn failed<T: Clone + Send + 'static>(records: &Entity<Asked<T>>, error: &Error) -> AnyElement {
        let records = records.clone();
        let retry = move |_: &mut Window, cx: &mut App| {
            records.update(cx, |records, cx| records.again(cx));
        };
        let gone = Message::new(IconName::CircleAlert, text::common::not_loaded());
        let trouble = common::trouble(error, gone, retry).below(px(HEADER));
        trouble.into_any_element()
    }

    fn playlists(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        // For the signed-in user, use the up-to-date playlists of the sidebar.
        let library = services(cx).library.read(cx);
        let mine = library.playlists().value().filter(|_| self.is_mine);
        let Some(all) = mine.or_else(|| self.playlists.read(cx).value()).cloned() else {
            if let Some(error) = self.playlists.read(cx).load().error() {
                return div().child(Self::failed(&self.playlists, error));
            }
            return div().child(Section::new("made", text::common::own_playlists()).child(
                CardGrid::new(CardShape::Square, 6, |at, width, _, _| {
                    Card::loading(CardShape::Square, width, at).into_any_element()
                }),
            ));
        };
        let is_own = |it: &PlaylistSummary| {
            matches!(it.kind, PlaylistKind::Own | PlaylistKind::Liked)
                || it.owner.as_ref().is_some_and(|owner| owner.id == self.id)
        };
        let (made, kept): (Vec<_>, Vec<_>) = all.into_iter().partition(is_own);
        if made.is_empty() && kept.is_empty() {
            return div().child(if self.is_mine {
                let create =
                    Button::new("create", text::common::new_playlist()).icon(IconName::Plus);
                Message::new(IconName::ListMusic, text::person::no_playlists())
                    .action(create.on_click(|_, _, cx| dialogs::new_playlist(cx)))
            } else {
                let name = self.name(cx).unwrap_or_default();
                Message::new(IconName::ListMusic, text::person::no_playlists_other(name))
            });
        }
        let create = self.is_mine.then(|| {
            Button::new("create", text::person::create())
                .icon(IconName::Plus)
                .variant(ButtonVariant::Ghost)
                .small()
                .on_click(|_, _, cx| dialogs::new_playlist(cx))
        });
        div()
            .children(self.group(0, made, create, window, cx))
            .children(self.group(1, kept, None, window, cx))
    }

    /// A section with the created (0) or saved (1) playlists.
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
        // Request the next frame here: cards out of view are not rendered.
        let last = motion::stagger(ONE_BY_ONE - 1, ONE_BY_ONE);
        let runs = unfolded
            .filter(|at| motion::since(*at, last + APPEAR, Easing::Linear, window, cx) < 1.);
        let grid = CardGrid::new(CardShape::Square, count, move |at, width, window, cx| {
            let it = &all[at];
            let songs = it.song_count.map(text::common::songs);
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
        let (id, title) = [
            ("made", text::common::own_playlists()),
            ("kept", text::common::saved_playlists()),
        ][which];
        let mut section = Section::new(id, title).note(thousands(total)).child(grid);
        if let Some(tool) = tool {
            section = section.tool(tool);
        }
        if count < total {
            let this = cx.entity();
            let more = Button::new("all", text::person::show_all(total))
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
            let hidden = Message::new(IconName::Lock, text::person::ranking_hidden());
            div().child(hidden.text(text::person::ranking_hidden_hint(name)))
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
        let is_empty = state.value().is_none_or(|songs| songs.is_empty());
        let spans = spans();
        let selected = spans.iter().position(|(span, _)| *span == self.span);
        let this = cx.entity();
        let theme = cx.theme();
        let seen = self.is_mine.then(|| {
            let (icon, words) = if profile.shows_ranking {
                (IconName::Eye, text::person::ranking_public())
            } else {
                (IconName::EyeOff, text::person::ranking_private())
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
        let list = ranking.listing.songs().cloned();
        let play = Button::new("play-ranking", text::common::play())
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
                    .items(spans.map(|(_, name)| name))
                    .on_change(move |index, _, cx| {
                        this.update(cx, |this, cx| this.look_at(spans[index].0, cx));
                    }),
            )
            .children(seen)
            .child(div().flex_1())
            .child(play);
        let content = match (ranking.listing.songs(), error) {
            (_, Some(error)) => Self::failed(&ranking.songs, error),
            (Some(_), None) if is_empty => {
                let none = if self.span == RankingSpan::Week {
                    text::person::ranking_empty_week()
                } else {
                    text::person::ranking_empty()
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
            return div()
                .pt(px(6.))
                .child(pending.rows_of(people::Among::Friends.row(), 0.));
        };
        if all.is_empty() {
            let title = if self.is_mine {
                text::person::follows_nobody_you().to_owned()
            } else {
                text::person::follows_nobody(self.name(cx).unwrap_or_default())
            };
            return div().child(Message::new(IconName::Users, title));
        }
        let found: Rc<[Person]> = (all.iter())
            .filter(|it| self.query.is_in([&*it.user.name]))
            .cloned()
            .collect();
        if found.is_empty() {
            return div().child(
                Message::new(IconName::Search, text::common::nothing_found())
                    .text(text::common::try_other_words()),
            );
        }
        let names = found.clone();
        let count = found.len();
        let grid = CardGrid::new(people::SHAPE, count, move |at, width, window, cx| {
            people::row(&found[at], people::Among::Friends, width, window, cx).into_any_element()
        })
        .rows_of(people::Among::Friends.row(), 0.)
        .titles(move |at| names[at].user.name.clone().into());
        div().pt(px(6.)).pb(px(20.)).child(grid)
    }
}

/// Height of the header and the tabs, for centering messages in the space
/// below them.
const HEADER: f32 = 250.;

fn numbers_pending() -> impl IntoElement {
    let bar = |width: f32, height: f32| Skeleton::bar(px(width), px(height));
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

    fn returned(this: &Entity<Self>, cx: &mut App) {
        let this = this.read(cx);
        // Reload the list so that it no longer contains unfollowed users.
        if let Some(follows) = this.follows.clone().filter(|_| this.is_mine) {
            follows.update(cx, |follows, cx| follows.again(cx));
        }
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
                ranking.listing.show_playing(cx);
            }
        });
    }

    fn headline(this: &Entity<Self>, window: &mut Window, cx: &mut App) -> Option<Headline> {
        let user = this.read(cx).profile.read(cx).value()?.person.user.clone();
        let cover = artwork::cover(&user.avatar, user.id.0, px(HEADLINE_COVER), window, cx);
        let cover = match cover {
            CoverArt::Picture { .. } => cover,
            _ => CoverArt::Sign(IconName::User),
        };
        Some(Headline {
            title: SharedString::from(user.name).into(),
            cover,
            playing: false,
            play: None,
        })
    }
}

impl Render for PersonPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = PageFrame::new(("person", self.id.0), &self.scroll);
        if self.is_mine && !account::is_signed_in(cx) {
            let page = frame.child(common::signed_out(common::synced()));
            return ComponentUse::new(&META).tag(page);
        }
        let state = self.profile.read(cx).load();
        let error = state.error().cloned();
        let is_gone = error.as_ref().is_some_and(Error::is_gone);
        let page = match state.value().filter(|_| !is_gone).cloned() {
            Some(profile) => {
                let body = match self.tab {
                    Tab::Playlists => self.playlists(window, cx).pt(px(6.)),
                    Tab::Ranking => self.ranking(&profile, cx),
                    Tab::Follows => self.follows(cx),
                };
                let follows = self.follow_count(&profile, cx);
                let frame = frame
                    .child(self.header(&profile, window, cx))
                    .child(self.tabs(Some(follows), cx))
                    .child(common::come(body, self.turned, window, cx));
                match self.rankings.get(&self.span) {
                    Some(ranking) if self.tab == Tab::Ranking => {
                        ranking.listing.over(frame, window, cx)
                    }
                    _ => frame,
                }
            }
            None => match error {
                Some(_) if is_gone => {
                    let back = common::back(text::common::go_back());
                    let gone = Message::new(IconName::UserX, text::person::not_found())
                        .text(text::person::not_found_hint())
                        .action(back.icon(IconName::ArrowLeft));
                    frame.child(gone.page())
                }
                Some(error) => {
                    let profile = self.profile.clone();
                    let playlists = self.playlists.clone();
                    let retry = move |_: &mut Window, cx: &mut App| {
                        profile.update(cx, |it, cx| it.again(cx));
                        playlists.update(cx, |it, cx| it.again(cx));
                    };
                    let gone = Message::new(IconName::UserX, text::person::not_found());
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
                        .child(Section::new("made", text::common::own_playlists()).child(pending))
                }
            },
        };
        ComponentUse::new(&META).tag(page)
    }
}
