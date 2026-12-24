//! The page header: the photo, the name and the actions.

use gpui::{
    Context, FontWeight, IntoElement, Pixels, SharedString, Window, div, prelude::*, px, relative,
};
use lapis_model::{Artist, ArtistSummary, Artwork};
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, DropdownMenu, IconButton, IconName, PageRoom, Wording,
    metrics, offering, page_width, tipped,
};

use super::photo::Shape;
use super::{ArtistPage, TWO_COLUMNS, Tab, is_empty, photo};
use crate::data::collection;
use crate::data::scripts;
use crate::services::services;
use crate::shell::account;
use crate::shell::account::Act;
use crate::text;
use crate::things::Thing;
use crate::things::{self, song_actions::copying};

pub(super) fn hero_height(has_photo: bool, page: Pixels) -> Pixels {
    px(match (has_photo, page >= px(TWO_COLUMNS)) {
        (false, _) => 220.,
        (true, false) => 316.,
        (true, true) => 372.,
    })
}

impl ArtistPage {
    pub(super) fn hero(
        &mut self,
        artist: &Artist,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let page = page_width(window, cx);
        let summary = &artist.summary;
        let script = scripts::name(&summary.name, cx);
        let letters: usize = (summary.name.chars())
            .map(|letter| if letter > '\u{ff}' { 2 } else { 1 })
            .sum();
        let (is_wide, is_long) = (letters > 12, letters > 22);
        let height = hero_height(artist.photo != Artwork::None, page);
        let photo = self.photo.as_ref().map(|(_, photo)| photo.clone());
        let photo = photo.and_then(|photo| {
            let shape = Shape {
                width: photo::width(page),
                height: height + px(metrics::TOP_BAR),
                is_wide,
                is_cut: PageRoom::get(cx).right > px(0.),
                is_dark: cx.theme().is_dark(),
                ground: cx.theme().window,
            };
            photo.update(cx, |photo, cx| photo.draw(shape, window, cx))
        });
        let photo = photo.map(|photo| {
            div()
                .absolute()
                .top(px(-metrics::TOP_BAR))
                .right_0()
                .child(photo)
        });

        let is_empty = is_empty(artist);
        let kept = {
            let shelf = services(cx).collection.read(cx).shelf::<ArtistSummary>();
            account::is_signed_in(cx) && shelf.changed(self.id.0).unwrap_or(artist.followed)
        };
        let (label, icon) = if self.is_playing(cx) {
            (text::common::pause(), IconName::PauseFilled)
        } else {
            (text::artist::play_hot(), IconName::PlayFilled)
        };
        let play = Button::new("play-hot", label)
            .icon(icon)
            .variant(ButtonVariant::Primary)
            .min_width(px(102.))
            .disabled(is_empty)
            .on_click(cx.listener(|this, _, _, cx| this.play(cx)));
        let (label, icon) = if kept {
            (text::common::followed(), IconName::UserCheck)
        } else {
            (text::common::follow(), IconName::UserPlus)
        };
        let follow = {
            let artist = summary.clone();
            Button::new("follow", label)
                .icon(icon)
                .locked(account::locked(Act::Follow, cx))
                .on_click(move |_, _, cx| collection::keep(artist.clone(), !kept, cx))
        };
        let thing = Thing::from(summary);
        let more = DropdownMenu::new(
            "more",
            IconButton::new("more-button", IconName::Ellipsis).tooltip(text::common::more()),
            move |_, cx| things::menu(&thing, cx),
        );

        let theme = cx.theme();
        let aliases: Vec<&str> = artist.aliases.iter().map(|alias| &**alias).collect();
        let alias = (!aliases.is_empty()).then(|| {
            div()
                .mt(px(-2.))
                .truncate()
                .text_size(theme.text_emphasis)
                .text_color(theme.text_secondary)
                .child(aliases.join(" / "))
        });
        let text = theme.text;
        let introduction = artist.introduction.clone().map(|introduction| {
            // Join the paragraphs, so that both visible lines are filled.
            let words = introduction.split_whitespace().collect::<Vec<_>>();
            let words = div()
                .id("introduction")
                .max_w(px(460.))
                .line_height(relative(1.55))
                .text_color(theme.text_secondary)
                .text_ellipsis()
                .line_clamp(2)
                .cursor_pointer()
                .hover(move |style| style.text_color(text))
                .on_click(cx.listener(|this, _, _, cx| this.turn_to(Tab::About, cx)))
                .child(SharedString::from(words.join(" ")));
            tipped("introduction-tip", text::artist::read_introduction(), words)
        });
        let albums = self.albums.read(cx).count();
        let albums = albums.unwrap_or(summary.album_count as usize);
        let numbers = format!(
            "{}  ·  {}",
            text::artist::song_total(artist.song_count),
            text::artist::album_total(albums)
        );
        let title = div()
            .relative()
            .font_weight(FontWeight::BOLD)
            .line_height(relative(1.2))
            .text_ellipsis()
            .line_clamp(2)
            .child(self.scroll.title_marker())
            .map(|title| {
                if is_long {
                    title.max_w(px(620.)).text_size(px(28.))
                } else {
                    title.text_size(px(46.))
                }
            })
            .child(Wording::new(summary.name.clone(), script));
        let title = offering(title, copying(text::common::copy_artist(), &summary.name));
        div()
            .relative()
            .min_h(height)
            .px(px(metrics::GUTTER))
            .pt(px(18.))
            .pb(px(24.))
            .flex()
            .items_end()
            .children(photo)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_size(theme.text_small)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.accent)
                            .child(text::common::artist()),
                    )
                    .child(title)
                    .children(alias)
                    .children(introduction)
                    .child(
                        div()
                            .text_size(theme.text_small)
                            .text_color(theme.text_tertiary)
                            .child(numbers),
                    )
                    .child(
                        div()
                            .pt(px(8.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(play)
                            .child(follow)
                            .child(more),
                    ),
            )
    }
}
