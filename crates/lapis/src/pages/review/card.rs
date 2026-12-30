//! The current song with the buttons for it. Each button shows its key.

use std::time::Duration;

use gpui::{
    AnyElement, App, Context, Entity, FontWeight, IntoElement, SharedString, Window, div,
    prelude::*, px, relative,
};
use lapis_model::{PlaylistId, PlaylistSummary, Song, Track};
use lapis_player::{Position, PreviewState};
use lapis_store::Verdict;
use lapis_ui::format::Calendar;
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, Chip, Cover, DropdownMenu, IconName, LargeButton, Menu,
    MenuItem, PlayButton, Progress, SeekBar, SeekLine, Skeleton, metrics, motion, page_height,
    page_width, tipped,
};

use super::{ReviewPage, TARGETS};
use crate::data::artwork;
use crate::data::own_files::blocked;
use crate::data::stock::Known;
use crate::pages::common;
use crate::services::services;
use crate::settings::cap;
use crate::text::{common as shared, review as text, song_list};
use crate::things::song_marks;
use crate::words;

/// How long a new song takes to fade in.
const COME: Duration = Duration::from_millis(240);
/// Pages up to this width show the cover above the words.
const NARROW: f32 = 720.;

impl ReviewPage {
    pub(super) fn card(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let id = self.current;
        let song = id.and_then(|id| services(cx).songs.read(cx).shown(id));
        let width = page_width(window, cx).as_f32();
        let narrow = width <= NARROW;
        let room = page_height(window, cx).as_f32() - metrics::TOP_BAR - metrics::BAR_ROOM - 130.;
        let side = if narrow {
            (width - 80.).min(240.)
        } else {
            (width * 0.36).min(room).clamp(220., 400.)
        };
        let finish = Button::new("finish", text::finish())
            .on_click(cx.listener(|this, _, _, cx| this.finish(cx)));
        let finish = keyed("finish-key", finish, "Esc", cx);
        let header = (self.header(cx))
            .fact(text::left(self.review.read(cx).left()))
            .beside(finish);
        let come = self.came.map_or(1., |since| {
            motion::since(since, COME, motion::EMPHASIZED_OUT, window, cx)
        });
        let size = px(side);
        let cover = match &song {
            Some(song) => {
                let (art, seed) = (&song.album.artwork, artwork::seed(&song.album));
                let art = artwork::cover(art, seed, size, window, cx);
                let radius = cx.theme().radius_lg;
                Cover::new(art, size).radius(radius).into_any_element()
            }
            None => Skeleton::bar(size, size).into_any_element(),
        };
        let why = song.as_deref();
        let why = why.and_then(|song| blocked(Track::Song(song.id), song, cx));
        let why = why.map(words::blocked);
        let words = div()
            .min_w_0()
            .flex_1()
            .flex()
            .flex_col()
            .child(
                div()
                    .opacity(come)
                    .child(self.words(song.as_deref(), narrow, cx)),
            )
            .child(self.sound_row(song.as_deref(), why, cx))
            .child(self.decisions(why.is_some(), cx))
            .child(self.target_row(window, cx));
        let body = common::section()
            .mt(px(if narrow { 12. } else { 20. }))
            .flex()
            .gap(px(if narrow { 20. } else { 40. }))
            .map(|body| {
                if narrow {
                    body.flex_col()
                } else {
                    body.items_center()
                }
            })
            .child(div().flex_none().opacity(come).child(cover))
            .child(words);
        div().child(header).child(body).into_any_element()
    }

    fn words(&self, song: Option<&Song>, narrow: bool, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let review = self.review.read(cx);
        let entry = self.place(cx).map(|place| review.entries()[place]);
        let known = self
            .current
            .and_then(|id| services(cx).songs.read(cx).get(id));
        let why = match known {
            Some(Known::Gone) => Some(song_list::song_gone()),
            Some(Known::Failed) => Some(shared::not_loaded()),
            _ => None,
        };
        let title = div()
            .text_size(px(if narrow { 24. } else { 30. }))
            .line_height(relative(1.25))
            .font_weight(FontWeight::BOLD)
            .line_clamp(2)
            .text_ellipsis();
        let title = match (song, why) {
            (Some(song), _) => title.child(song_marks::title(song, cx)),
            (None, Some(why)) => title.child(why),
            (None, None) => title.child(Skeleton::bar(px(220.), px(30.))),
        };
        let line = || div().line_height(relative(1.4)).min_h(px(20.));
        let artists = song.map(|song| song_marks::artists(song, cx));
        let album = song.map(|song| {
            let album = lapis_ui::LinkText::new("album");
            song_marks::album(album, &song.album)
        });
        let added = entry.and_then(|entry| entry.added_at);
        let added = added.map(|at| text::added(Calendar::now().ago(at)));
        div()
            .child(title)
            .child(
                line()
                    .mt(px(8.))
                    .text_size(theme.text_emphasis)
                    .text_color(theme.text_secondary)
                    .children(artists),
            )
            .child(
                line()
                    .mt(px(6.))
                    .flex()
                    .gap(px(10.))
                    .text_size(theme.text_small)
                    .text_color(theme.text_tertiary)
                    .children(album.map(|album| div().min_w_0().truncate().child(album)))
                    .children(added.map(|added| div().flex_none().child(added))),
            )
            .into_any_element()
    }

    /// The play button and the position, or why the song does not play.
    fn sound_row(
        &self,
        song: Option<&Song>,
        why: Option<&'static str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let row = div()
            .mt(px(18.))
            .h(px(44.))
            .max_w(px(460.))
            .flex()
            .items_center()
            .gap(px(14.));
        if let Some(why) = why {
            let line = div().text_color(theme.text_secondary).child(why);
            return row.child(line).into_any_element();
        }
        let state = self.state();
        let is_loading = self.is_awaited || state == Some(PreviewState::Loading);
        let is_playing = is_loading || state == Some(PreviewState::Playing);
        let play = cx.listener(|this, _, _, cx| this.toggle(cx));
        let play = PlayButton::new("play", 40., play)
            .playing(is_playing)
            .shown(true);
        let play = tipped(
            "play-tip",
            if is_playing {
                shared::pause()
            } else {
                shared::play()
            },
            play,
        );
        let row = row
            .child(play)
            .child(cap(crate::text::app::key_space(), cx));
        if let Some(trouble) = &self.trouble {
            let line = div()
                .min_w_0()
                .truncate()
                .text_size(theme.text_small)
                .text_color(theme.text_secondary)
                .child(text::not_played(trouble));
            return row.child(line).into_any_element();
        }
        let position = self.sound.as_ref().map(|sound| sound.preview.position());
        let is_moving = state == Some(PreviewState::Playing);
        let progress = progress(position, song.map(|song| song.duration), is_moving);
        let length = progress.length;
        let seek = cx.listener(move |this, to: &f32, _, _| {
            if let Some(sound) = &this.sound {
                sound.preview.seek(length.mul_f32(*to));
            }
        });
        let bar = SeekBar::new("seek", progress, move |to, window, cx| {
            seek(&to, window, cx)
        });
        let line = SeekLine::new(bar).ink(cx.theme().text_tertiary);
        row.child(div().flex_1().min_w_0().child(line))
            .into_any_element()
    }

    fn decisions(&self, is_blocked: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let verdict = self
            .current
            .and_then(|song| self.review.read(cx).verdict(song));
        let (icon, label) = if self.review.read(cx).is_liked() {
            (IconName::HeartOff, shared::unlike())
        } else {
            (IconName::Trash, text::remove())
        };
        let keep = LargeButton::new("keep", IconName::Check)
            .label(text::keep())
            .narrow(true)
            .lit(verdict == Some(Verdict::Keep))
            .on_click(cx.listener(|this, _, _, cx| this.decide(Verdict::Keep, cx)));
        let remove = LargeButton::new("remove", icon)
            .label(label)
            .narrow(true)
            .lit(verdict == Some(Verdict::Remove))
            .on_click(cx.listener(|this, _, _, cx| this.decide(Verdict::Remove, cx)));
        let quiet = |id: &'static str, icon, label| {
            Button::new(id, label)
                .icon(icon)
                .variant(ButtonVariant::Ghost)
        };
        let back = quiet("back", IconName::SkipBack, text::back())
            .disabled(self.previous(cx).is_none())
            .on_click(cx.listener(|this, _, _, cx| this.go_back(cx)));
        let skip = quiet("skip", IconName::SkipForward, text::skip())
            .on_click(cx.listener(|this, _, _, cx| this.go_on(cx)));
        let start = quiet("start", IconName::RotateCcw, text::from_start())
            .disabled(is_blocked)
            .on_click(cx.listener(|this, _, _, cx| this.play_from_start(cx)));
        let row = || div().flex().flex_wrap().items_center();
        div()
            .child(
                row()
                    .mt(px(18.))
                    .gap(px(20.))
                    .child(keyed("keep-key", keep, "→", cx))
                    .child(keyed("remove-key", remove, "Del", cx)),
            )
            .child(
                row()
                    .mt(px(12.))
                    .ml(px(-10.))
                    .gap(px(14.))
                    .child(keyed("back-key", back, "←", cx))
                    .child(keyed("start-key", start, "↑", cx))
                    .child(keyed("skip-key", skip, "↓", cx)),
            )
    }

    /// The playlists for the digit keys, in the order of the keys.
    pub(super) fn targets(&self, cx: &App) -> Vec<PlaylistSummary> {
        let services = services(cx);
        let layout = services.arrangement.read(cx).layout();
        let library = services.library.read(cx);
        let others = library.own_playlists().filter(|it| it.id != self.id);
        let mut targets: Vec<_> = others.collect();
        let order = match &layout.targets {
            Some(chosen) => {
                targets.retain(|it| chosen.contains(&it.id));
                chosen
            }
            // The order of the sidebar.
            None => &layout.playlists,
        };
        targets.sort_by_key(|it| order.iter().position(|&id| id == it.id));
        targets.into_iter().take(TARGETS).cloned().collect()
    }

    /// Adds a playlist to the targets or removes it. The playlist of this page
    /// is not shown as a target, but it can be one for other playlists.
    pub(super) fn switch_target(&self, id: PlaylistId, cx: &mut App) {
        let arrangement = services(cx).arrangement.clone();
        let chosen = arrangement.read(cx).layout().targets.clone();
        let mut chosen = chosen.unwrap_or_else(|| {
            let mut shown: Vec<_> = self.targets(cx).iter().map(|it| it.id).collect();
            if shown.len() < TARGETS {
                shown.push(self.id);
            }
            shown
        });
        match chosen.iter().position(|chosen| *chosen == id) {
            Some(at) => drop(chosen.remove(at)),
            None => chosen.push(id),
        }
        arrangement.update(cx, |arrangement, cx| {
            arrangement.change(|layout| layout.targets = Some(chosen), cx);
        });
    }

    fn target_row(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let targets = self.targets(cx);
        let verdict = self
            .current
            .and_then(|song| self.review.read(cx).verdict(song));
        let theme = cx.theme();
        let (small, secondary, tertiary) =
            (theme.text_small, theme.text_secondary, theme.text_tertiary);
        let page = cx.entity();
        let choose = Button::new("choose", text::choose())
            .icon(IconName::Pencil)
            .variant(ButtonVariant::Ghost)
            .small();
        let choose =
            DropdownMenu::new("choose-menu", choose, move |_, cx| Self::choices(&page, cx));
        let heading = div()
            .mt(px(22.))
            .flex()
            .items_center()
            .gap(px(10.))
            .text_size(small)
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(secondary)
                    .child(text::target()),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(tertiary)
                    .child(text::target_hint()),
            )
            .child(choose);
        let chips: Vec<_> = (targets.into_iter().enumerate())
            .map(|(at, target)| {
                let art = artwork::cover(&target.artwork, target.id.0, px(20.), window, cx);
                let to = Verdict::Add(target.id);
                let chip = Chip::new(("target", at), SharedString::from(target.title))
                    .cover(art)
                    .chosen(verdict == Some(to))
                    .on_click(cx.listener(move |this, _, _, cx| this.decide(to, cx)));
                keyed(("target-key", at), chip, (at + 1).to_string(), cx)
            })
            .collect();
        let row = div()
            .mt(px(10.))
            .flex()
            .flex_wrap()
            .gap(px(14.))
            .children(chips);
        div().child(heading).child(row)
    }
}

/// The length of the file differs from that of the song if only an excerpt can be
/// played.
pub(super) fn progress(
    position: Option<Position>,
    song: Option<Duration>,
    is_moving: bool,
) -> Progress {
    let position = position.unwrap_or_default();
    Progress {
        at: position.at,
        length: position.length.or(song).unwrap_or_default(),
        speed: f32::from(u8::from(is_moving)),
    }
}

/// A button with its key next to it.
fn keyed(
    id: impl Into<gpui::ElementId>,
    button: impl IntoElement,
    key: impl Into<SharedString>,
    cx: &App,
) -> AnyElement {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(6.))
        .child(button)
        .child(cap(key, cx))
        .into_any_element()
}

impl ReviewPage {
    /// The menu with the playlists for the digit keys.
    fn choices(this: &Entity<Self>, cx: &App) -> Menu {
        let page = this.read(cx);
        let chosen: Vec<_> = page.targets(cx).iter().map(|it| it.id).collect();
        let library = services(cx).library.read(cx);
        let others = library.own_playlists().filter(|it| it.id != page.id);
        let mut others = others.peekable();
        if others.peek().is_none() {
            return Menu::new().item(MenuItem::new(text::no_targets()).disabled(true));
        }
        others.fold(Menu::new(), |menu, playlist| {
            let id = playlist.id;
            let is_chosen = chosen.contains(&id);
            let page = this.clone();
            let item = MenuItem::new(SharedString::from(playlist.title.clone()))
                .checked(is_chosen)
                .disabled(!is_chosen && chosen.len() == TARGETS)
                .stays()
                .on_select(move |_, cx| {
                    page.update(cx, |page, cx| page.switch_target(id, cx));
                });
            menu.item(item)
        })
    }
}
