//! The list of changes that have not been applied yet.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{AnyElement, App, Context, IntoElement, SharedString, Window, div, prelude::*, px};
use lapis_model::{SongId, Track};
use lapis_player::queue::Source;
use lapis_store::Verdict;
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, Icon, IconName, Message, PageFrame, ProgressBar, Toast,
    TrackColumn, toast,
};

use super::{ReviewPage, View};
use crate::data::reviews::{Progress, Review};
use crate::pages::common;
use crate::playing::playback;
use crate::services::services;
use crate::song_list::{Entry, ListSpec, Moves, TakingOut, TakingOutRun};
use crate::text::{common as shared, review as text};

impl ReviewPage {
    pub(super) fn list_changes(&mut self, cx: &mut Context<Self>) {
        self.turn_to(View::Changes, cx);
        self.review.update(cx, |review, _| review.forget_result());
        self.silence(cx);
        self.refresh(cx);
    }

    /// Updates the rows.
    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        let review = self.review.read(cx);
        let changes = review.changes();
        let Some(playlist) = review.playlist().filter(|_| !changes.is_empty()).cloned() else {
            self.listed.clear();
            return self.listing.clear();
        };
        if self.listed == changes {
            // Some may have failed.
            if let Some(songs) = self.listing.songs() {
                songs.update(cx, |_, cx| cx.notify());
            }
            return;
        }
        let rows = changes.iter();
        let rows: Arc<[_]> = rows
            .map(|(song, _)| Entry::new(Track::Song(*song)))
            .collect();
        match self.listing.songs() {
            Some(songs) => songs.update(cx, |songs, cx| songs.renew(rows, Moves::Slide, cx)),
            None => {
                let source = playback::source(&playlist.summary);
                self.listing.show(rows, |cx| self::spec(source, cx), cx);
            }
        }
        self.listed = changes;
    }

    fn cancel(&self, songs: &[SongId], cx: &mut App) {
        self.review
            .update(cx, |review, cx| review.decide(songs, Verdict::Keep, cx));
    }

    pub(super) fn changes_page(
        &self,
        frame: PageFrame,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PageFrame {
        let review = self.review.read(cx);
        let progress = review.progress();
        if self.listed.is_empty() && progress.is_none() {
            return frame.child(self.nothing_left(cx));
        }
        let is_removal = |(_, verdict): &&(SongId, Verdict)| *verdict == Verdict::Remove;
        let removed = self.listed.iter().filter(is_removal).count();
        let added = self.listed.len() - removed;
        let removing = if review.is_liked() {
            text::unliking(removed)
        } else {
            text::removing(removed)
        };
        let mut header = self.header(cx);
        if removed > 0 {
            header = header.fact(removing);
        }
        if added > 0 {
            header = header.fact(text::adding(added));
        }
        let body = match progress {
            Some(progress) => self.progress(&progress, cx),
            None => self.buttons(removed > 0, cx),
        };
        let songs = self.listing.songs().cloned();
        let frame = frame.child(header).child(body).children(songs);
        self.listing.frame(frame, window, cx)
    }

    fn back_button(&self, cx: &mut Context<Self>) -> Button {
        Button::new("previous", text::back())
            .icon(IconName::SkipBack)
            .variant(ButtonVariant::Ghost)
            .on_click(cx.listener(|this, _, _, cx| this.go_back(cx)))
    }

    fn buttons(&self, removes: bool, cx: &mut Context<Self>) -> AnyElement {
        let review = self.review.read(cx);
        let hint = if removes && review.is_liked() {
            text::changes_unlike()
        } else {
            text::changes_hint()
        };
        let failures = review.failures();
        let has_more = review.left() > 0;
        let theme = cx.theme();
        let line = || div().text_size(theme.text_small);
        let failed = (failures > 0).then(|| {
            line()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_color(theme.danger)
                .child(
                    Icon::new(IconName::CircleAlert)
                        .size(px(15.))
                        .color(theme.danger),
                )
                .child(text::failed(failures))
        });
        let hint = line().text_color(theme.text_secondary).child(hint);
        let apply = if failures == self.listed.len() {
            text::retry()
        } else {
            text::apply()
        };
        let apply = Button::new("apply", apply)
            .icon(IconName::Check)
            .variant(ButtonVariant::Primary)
            .on_click(cx.listener(|this, _, _, cx| this.review.update(cx, Review::apply)));
        let go_on = Button::new("go-on", text::go_on())
            .on_click(cx.listener(|this, _, _, cx| this.resume(cx)));
        let later = Button::new("later", text::later())
            .variant(ButtonVariant::Ghost)
            .on_click(cx.listener(|this, _, _, cx| {
                toast(cx, Toast::new(text::later_said()).icon(IconName::Check));
                this.leave(cx);
            }));
        let buttons = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(apply)
            .when(has_more, |buttons| buttons.child(go_on))
            .child(later)
            .when(self.previous(cx).is_some(), |buttons| {
                buttons.child(self.back_button(cx))
            });
        common::section()
            .pb(px(16.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .children(failed)
            .child(hint)
            .child(buttons)
            .into_any_element()
    }

    fn progress(&self, progress: &Progress, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (done, all) = (progress.done, progress.all);
        let stop = Button::new("stop", text::stop())
            .disabled(progress.is_stopping)
            .on_click(cx.listener(|this, _, _, cx| this.review.update(cx, Review::stop)));
        let bar = ProgressBar::new("progress", done as f32 / all.max(1) as f32);
        common::section()
            .pb(px(16.))
            .flex()
            .items_center()
            .gap(px(16.))
            .child(
                div()
                    .flex_none()
                    .text_size(theme.text_small)
                    .text_color(theme.text_secondary)
                    .child(text::applying(done, all)),
            )
            .child(div().w(px(240.)).child(bar))
            .child(stop)
            .into_any_element()
    }

    /// Shown when there are no changes to apply.
    fn nothing_left(&self, cx: &mut Context<Self>) -> Message {
        let review = self.review.read(cx);
        let (applied, left) = (review.applied(), review.left());
        let has_songs = !review.entries().is_empty();
        let rest: SharedString = if left > 0 {
            text::left(left).into()
        } else {
            text::done().into()
        };
        let message = if applied > 0 {
            Message::new(IconName::CircleCheck, text::applied(applied)).text(rest)
        } else {
            Message::new(IconName::ListChecks, rest)
        };
        let message = message.page();
        let message = if left > 0 {
            let go_on = Button::new("go-on", text::go_on())
                .variant(ButtonVariant::Primary)
                .on_click(cx.listener(|this, _, _, cx| this.resume(cx)));
            message.action(go_on)
        } else if has_songs {
            let again = Button::new("again", text::again())
                .on_click(cx.listener(|this, _, _, cx| this.restart(cx)));
            message.action(again)
        } else {
            message
        };
        let back = Button::new("back", text::to_playlist())
            .on_click(cx.listener(|this, _, _, cx| this.leave(cx)));
        let message = message.action(back);
        match self.previous(cx) {
            Some(_) => message.action(self.back_button(cx)),
            None => message,
        }
    }
}

fn spec(source: Source, cx: &mut Context<ReviewPage>) -> ListSpec {
    let mut spec = ListSpec::new(source);
    spec.columns = Rc::new(|_, _| {
        use TrackColumn::*;
        vec![Index, Cover, Title, Reason, Duration]
    });
    spec.labels = vec![(TrackColumn::Reason, text::change().into())];
    spec.sortable = false;
    spec.batch = Vec::new();
    let page = cx.entity().downgrade();
    let dressing = page.clone();
    spec.dress = Some(Rc::new(move |row, track, cx| {
        let (Track::Song(song), Some(page)) = (track, dressing.upgrade()) else {
            return row;
        };
        let review = page.read(cx).review.read(cx);
        let row = row.reason(words(review, song, cx));
        let row = match review.failure(song) {
            Some(why) => {
                let theme = cx.theme();
                let why = div().min_w_0().truncate().child(text::change_failed(why));
                row.under(why.text_size(theme.text_small).text_color(theme.danger))
            }
            None => row,
        };
        row.steady_act("cancel", IconName::Undo, shared::undo(), move |_, _, cx| {
            page.update(cx, |page, cx| page.cancel(&[song], cx));
        })
    }));
    spec.taking_out = Some(TakingOut {
        icon: IconName::Undo,
        label: text::cancel(),
        short: shared::undo(),
        is_harmless: true,
        run: TakingOutRun::Asks(Rc::new(move |picks, cx| {
            let songs: Vec<_> = picks.iter().map(|pick| pick.song.id).collect();
            let _ = page.update(cx, |page, cx| page.cancel(&songs, cx));
        })),
    });
    spec
}

/// What will be done with a song.
fn words(review: &Review, song: SongId, cx: &App) -> Option<SharedString> {
    Some(match review.verdict(song)? {
        Verdict::Keep => return None,
        Verdict::Remove if review.is_liked() => shared::unlike().into(),
        Verdict::Remove => text::remove().into(),
        Verdict::Add(target) => match services(cx).library.read(cx).playlist(target) {
            Some(target) => text::add_to(&*target.title).into(),
            None => text::add_to_deleted().into(),
        },
    })
}
