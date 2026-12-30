//! The batch bar: actions for the selected rows, shown above the player bar.

use std::time::Duration;

use gpui::{
    AnyElement, App, ClickEvent, ElementId, Entity, FontWeight, IntoElement, SharedString, Window,
    div, prelude::*, px,
};
use gpui_base::{Transition, spring, transition};
use lapis_model::{Playability, Track};
use lapis_ui::{ActiveTheme, CapsuleButton, Glass, IconName, PageRoom, metrics, motion};

use super::{BatchAct, SongList};
use crate::dialogs;
use crate::shell::account::{self, Act};
use crate::text::{common, song_list as text};
use crate::things::song_actions::{self, Noun, Pick};

const UP: Duration = Duration::from_millis(300);
const DOWN: Duration = Duration::from_millis(200);
/// How far below its final position the bar starts.
const RISE: f32 = 16.;

pub(super) fn bar(
    list: &Entity<SongList>,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let is_out = list.read(cx).is_batching();
    let shown = transition(
        ElementId::from(("batch-bar", list.entity_id())),
        if is_out { 1. } else { 0. },
        Transition::new(if is_out { UP } else { DOWN }).easing(motion::EMPHASIZED_OUT),
        window,
        cx,
    );
    if shown <= 0. {
        return None;
    }
    let this = list.read(cx);
    let count = this.batched;
    // Stops at the first match, because thousands of songs can be selected.
    let has =
        |fits: &dyn Fn(&Pick) -> bool| this.picks_of(&this.picked, cx).any(|pick| fits(&pick));
    let is_idle = count == 0;
    let is_blocked = !has(&|pick| pick.is_playable(cx));
    let is_kept = has(&|pick| pick.id().is_some());
    let taking_out = this.spec.taking_out.clone();
    let (acts, noun) = (this.spec.batch.clone(), this.spec.noun);
    let room = PageRoom::get(cx);
    let is_wide = window.viewport_size().width >= px(metrics::NARROW);

    let button = |id: &'static str, icon: IconName, label: &'static str| {
        CapsuleButton::new(id, icon, label).short(!is_wide)
    };
    let own = |act: fn(&SongList, &mut App)| {
        let list = list.clone();
        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            // Not through `update`: the player and the dialogs read the list.
            let list = list.clone();
            cx.defer(move |cx| list.update(cx, |list, cx| act(list, cx)));
        }
    };
    let (icon, label) = song_actions::next_words(cx);
    let acts: Vec<_> = acts
        .into_iter()
        .map(|act| match act {
            BatchAct::Play => button("batch-play", IconName::Play, common::play())
                .disabled(is_blocked)
                .on_click(own(SongList::play_picks)),
            BatchAct::Next => button("batch-next", icon, label)
                .disabled(is_blocked)
                .on_click(own(|list, cx| {
                    let (picks, source) = (list.picks(cx), list.spec.source.clone());
                    song_actions::play_next(&picks, source, cx);
                })),
            BatchAct::Keep => {
                let is_idle = is_idle || !is_kept;
                button("batch-keep", IconName::ListPlus, common::save_to_playlist())
                    .disabled(is_idle)
                    .locked(account::locked(Act::Keep, cx).filter(|_| !is_idle))
                    .on_click(own(|list, cx| {
                        let ids = (list.picks(cx).iter()).filter_map(Pick::id).collect();
                        dialogs::collect(ids, cx);
                    }))
            }
            BatchAct::Download => button("batch-download", IconName::Download, common::download())
                .disabled(is_blocked)
                .on_click(own(|list, cx| {
                    let plays = |pick: &Pick| {
                        matches!(pick.track, Track::Song(_))
                            && pick.song.access.play == Playability::Playable
                    };
                    let picks = list.picks(cx).into_iter().filter(plays);
                    song_actions::download(picks.map(|pick| pick.song).collect(), cx);
                })),
            BatchAct::Own {
                id,
                icon,
                label,
                run,
            } => {
                let list = list.clone();
                button(id, icon, label)
                    .disabled(is_idle)
                    .on_click(move |_, _, cx| {
                        let picks = list.read(cx).picks(cx);
                        run(picks, cx);
                    })
            }
        })
        .collect();
    let take_out = taking_out.map(|taking_out| {
        let list = list.clone();
        let take = CapsuleButton::new("batch-take", taking_out.icon, taking_out.short);
        let take = if taking_out.is_harmless {
            take
        } else {
            take.danger()
        };
        take.disabled(is_idle)
            .on_click(move |_, _, cx| list.update(cx, |list, cx| list.take_picks(cx)))
    });
    let close = list.clone();
    let close = CapsuleButton::new("batch-close", IconName::X, text::stop_picking())
        .short(true)
        .on_click(move |_, _, cx| close.update(cx, |list, cx| list.drop_picks(cx)));
    let theme = cx.theme();
    let words: SharedString = match (noun, is_idle) {
        (Noun::Songs, true) => text::pick_songs().into(),
        (Noun::Songs, false) => text::picked_songs(count).into(),
        (Noun::Episodes, true) => text::pick_episodes().into(),
        (Noun::Episodes, false) => text::picked_episodes(count).into(),
    };
    let line = || {
        div()
            .flex_none()
            .w(px(1.))
            .h(px(18.))
            .mx(px(6.))
            .bg(theme.border_strong)
    };
    let bar = div()
        .relative()
        .top(px(RISE * (1. - shown)))
        .h(px(metrics::BATCH_BAR))
        .pl(px(16.))
        .pr(px(6.))
        .flex()
        .items_center()
        .gap(px(2.))
        .occlude()
        .child(Glass::small(px(22.)).backing(0.45).pane(cx))
        .child(
            div()
                .min_w(px(64.))
                .whitespace_nowrap()
                .text_size(theme.text_body)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text)
                .child(words),
        )
        .child(line())
        .children(acts)
        .children(take_out)
        .child(line())
        .child(close);
    let lift = spring(
        ElementId::from(("batch-lift", list.entity_id())),
        room.island.as_f32(),
        motion::quick(),
        window,
        cx,
    );
    let bar = div()
        .absolute()
        .left(px(metrics::PAGE_LEFT))
        .right(room.right)
        .bottom(px(metrics::BAR_ROOM + 16. + lift))
        .flex()
        .justify_center()
        .opacity(shown)
        .child(bar);
    Some(bar.into_any_element())
}
