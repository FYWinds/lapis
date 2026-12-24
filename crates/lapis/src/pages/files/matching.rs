//! A dialog that asks which catalog song a file is.

use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AppContext as _, Context, Entity, FontWeight, IntoElement, Render, SharedString, Task, Window,
    div, prelude::*, px,
};
use lapis_files::{LocalSong, MatchedBy, Online, OnlineSong};
use lapis_model::{Load, Phase, SearchQuery, Song};
use lapis_ui::format::clock;
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, Cover, Dialog, Ground, Grounded, Icon, IconName,
    InputState, Message, SearchField, Skeleton, Toast, Wording, toast,
};

use super::{name_of, shelf};
use crate::data::artwork;
use crate::services::services;
use crate::text::{common, files_matching};
use crate::things::song_marks;
use crate::words;

/// Delay between the last keystroke and the search request.
const PAUSE: Duration = Duration::from_millis(300);
/// Maximum number of results. More would only make the choice harder.
const MOST: usize = 7;
const ROW: f32 = 54.;
/// Songs whose lengths differ by less than this count as the same recording.
const SAME: Duration = Duration::from_secs(2);

pub struct Matching {
    file: Arc<LocalSong>,
    field: Entity<InputState>,
    asked: SharedString,
    songs: Load<Vec<Arc<Song>>>,
    chosen: usize,
    is_open: bool,
    asking: Task<()>,
}

/// Describes the difference between two lengths. `None` if it is negligible.
pub fn difference(one: Duration, other: Duration) -> Option<String> {
    let gap = one.abs_diff(other);
    if gap < SAME {
        return None;
    }
    let seconds = gap.as_secs();
    Some(match seconds {
        0..60 => files_matching::seconds_off(seconds),
        _ => files_matching::minutes_off((seconds + 30) / 60),
    })
}

impl Matching {
    pub fn new(file: Arc<LocalSong>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let artist = file.artist();
        let words = if artist.is_empty() {
            file.tags.title.to_string()
        } else {
            format!("{} {artist}", file.tags.title)
        };
        let field = cx.new(|cx| {
            let mut field = InputState::new(window, cx).placeholder(files_matching::field());
            field.set_value(words, window, cx);
            field
        });
        cx.observe(&field, |this, field, cx| {
            let words = field.read(cx).value();
            if words != this.asked {
                this.look_for(words, PAUSE, cx);
            }
        })
        .detach();
        let mut this = Self {
            file,
            asked: SharedString::default(),
            songs: Load::default(),
            chosen: 0,
            is_open: true,
            asking: Task::ready(()),
            field,
        };
        let words = this.field.read(cx).value();
        this.look_for(words, Duration::ZERO, cx);
        this
    }

    fn look_for(&mut self, words: SharedString, pause: Duration, cx: &mut Context<Self>) {
        self.asked = words.clone();
        let words = words.trim().to_owned();
        cx.notify();
        if words.is_empty() {
            self.songs = Load::ready(Vec::new());
            self.asking = Task::ready(());
            return;
        }
        self.songs.begin();
        self.asking = cx.spawn(async move |this, cx| {
            if !pause.is_zero() {
                cx.background_executor().timer(pause).await;
            }
            let Ok(answer) = this.update(cx, |_, cx| {
                let query = SearchQuery::new(words);
                services(cx).ask(|it| it.search_songs(query, None))
            }) else {
                return;
            };
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                this.chosen = 0;
                this.songs
                    .finish(answer.map(|page| this.ranked(page.items)));
                cx.notify();
            });
        });
    }

    /// Puts the currently matched song first.
    fn ranked(&self, found: Vec<Song>) -> Vec<Arc<Song>> {
        let now = self.file.online.song().map(|song| song.id);
        let (first, rest): (Vec<_>, Vec<_>) =
            found.into_iter().partition(|song| Some(song.id) == now);
        let songs = first.into_iter().chain(rest);
        songs.take(MOST).map(Arc::new).collect()
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.is_open = false;
        cx.notify();
    }

    fn decide(&mut self, online: Online, cx: &mut Context<Self>) {
        self.close(cx);
        let id = self.file.id;
        let before = shelf::shelf(cx)
            .read(cx)
            .song(id)
            .map(|it| it.online.clone());
        let said = match &online {
            Online::Song(song) => {
                Toast::new(files_matching::matched(&song.title)).icon(IconName::Check)
            }
            _ => Toast::new(files_matching::remembered()).icon(IconName::X),
        };
        if before.as_ref() == Some(&online) {
            return;
        }
        services(cx).engine.local().set_online(vec![(id, online)]);
        let said = said.action(common::undo(), move |_, cx| {
            let before = before.clone().unwrap_or_default();
            services(cx).engine.local().set_online(vec![(id, before)]);
        });
        toast(cx, said);
    }

    fn candidate(
        &self,
        at: usize,
        song: &Arc<Song>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let album = &song.album;
        let cover = artwork::cover(&album.artwork, artwork::seed(album), px(40.), window, cx);
        let theme = cx.theme();
        let is_chosen = at == self.chosen;
        let quiet = theme.text_tertiary;
        let is_current = self.file.online.song().is_some_and(|it| it.id == song.id);
        let gap = (self.file.duration).map(|it| difference(it, song.duration));
        let gap = gap.map(|gap| match gap {
            Some(gap) => div().child(gap),
            None => div()
                .flex()
                .items_center()
                .gap(px(3.))
                .text_color(theme.success)
                .child(
                    Icon::new(IconName::Check)
                        .size(px(12.))
                        .color(theme.success),
                )
                .child(files_matching::same_length()),
        });
        let dot = div()
            .flex_none()
            .size(px(17.))
            .rounded_full()
            .map(|dot| match is_chosen {
                true => dot.border(px(5.)).border_color(theme.accent),
                false => dot.border(px(1.5)).border_color(theme.track),
            });
        let mut under = song_marks::by(song, cx);
        if !album.name.is_empty() {
            // Both are on one line, which can only have one script.
            let script = under.script().of_beside([&*album.name]);
            under = Wording::new(format!("{} · {}", under.text(), album.name), script);
        }
        let ground = Ground::new(theme.radius_md);
        div()
            .id(("candidate", at))
            .h(px(ROW))
            .flex_none()
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(12.))
            .ground(match is_chosen {
                true => ground.rest(theme.pressed),
                false => ground.hover(theme.hover),
            })
            .cursor_pointer()
            .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                this.chosen = at;
                cx.notify();
                if event.click_count() == 2 {
                    this.take_chosen(cx);
                }
            }))
            .child(Cover::new(cover, px(40.)))
            .child(super::two_lines(
                song_marks::title(song, cx),
                under,
                theme.text_body,
                cx,
            ))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(theme.text_small)
                    .text_color(quiet)
                    .children(is_current.then(files_matching::current))
                    .children(gap),
            )
            .child(dot)
    }

    fn chosen(&self) -> Option<&Arc<Song>> {
        if self.songs.is_loading() {
            return None;
        }
        self.songs.value()?.get(self.chosen)
    }

    fn take_chosen(&mut self, cx: &mut Context<Self>) {
        if let Some(song) = self.chosen() {
            let song = OnlineSong::new(song, MatchedBy::User);
            self.decide(Online::Song(song), cx);
        }
    }

    fn found(&self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let list = div()
            .mx(px(-10.))
            .h(px(MOST as f32 * ROW))
            .flex()
            .flex_col();
        let songs = self.songs.value().map(Vec::as_slice).unwrap_or_default();
        match self.songs.phase() {
            Phase::Failed(error) => {
                let retry = cx.listener(|this, _, _, cx| {
                    let words = this.asked.clone();
                    this.look_for(words, Duration::ZERO, cx);
                });
                list.child(
                    Message::new(IconName::CircleAlert, files_matching::not_searched())
                        .text(words::trouble(error))
                        .action(Button::new("again", common::retry()).on_click(retry)),
                )
            }
            Phase::Ready if songs.is_empty() => {
                let message = Message::new(IconName::Search, common::nothing_found());
                list.child(message.text(common::try_other_words()))
            }
            Phase::Ready => {
                let rows: Vec<_> = (songs.iter().enumerate())
                    .map(|(at, song)| self.candidate(at, song, window, cx))
                    .collect();
                list.children(rows)
            }
            _ if !songs.is_empty() => {
                let rows: Vec<_> = (songs.iter().enumerate())
                    .map(|(at, song)| self.candidate(at, song, window, cx))
                    .collect();
                list.opacity(0.5).children(rows)
            }
            _ => {
                let radius = cx.theme().radius_sm;
                list.children((0..MOST).map(|at| {
                    let width = [180., 130., 210., 150.][at % 4];
                    div()
                        .h(px(ROW))
                        .px(px(10.))
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(Skeleton::new().size(px(40.)).rounded(radius))
                        .child(Skeleton::new().h(px(12.)).w(px(width)).rounded(px(6.)))
                }))
            }
        }
    }
}

impl Render for Matching {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let found = self.found(window, cx);
        let theme = cx.theme();
        let mut about = shelf::format_name(self.file.format).to_owned();
        if let Some(length) = self.file.duration {
            about = format!("{about} · {}", clock(length));
        }
        let file = div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                Icon::new(IconName::FileMusic)
                    .size(px(18.))
                    .color(theme.text_secondary),
            )
            .child(
                super::two_lines(name_of(&self.file.path), about, theme.text_body, cx)
                    .font_weight(FontWeight::MEDIUM),
            );
        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(file)
            .child(SearchField::new("song", &self.field))
            .child(found);
        Dialog::new("match-file", self.is_open)
            .title(files_matching::title())
            .width(px(520.))
            .child(body)
            .begin_with(&self.field, cx)
            .button(
                Button::new("none", files_matching::none())
                    .on_click(cx.listener(|this, _, _, cx| this.decide(Online::Nothing, cx))),
            )
            .button(
                Button::new("cancel", common::cancel())
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
            )
            .button(
                Button::new("take", files_matching::take())
                    .variant(ButtonVariant::Primary)
                    .disabled(self.chosen().is_none())
                    .on_click(cx.listener(|this, _, _, cx| this.take_chosen(cx))),
            )
            .on_close({
                let this = cx.entity();
                move |_, cx| this.update(cx, |this, cx| this.close(cx))
            })
    }
}
