//! What a private message contains: its text, and the cards of the items that
//! were sent with it.

use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, ClickEvent, Div, ElementId, FontWeight, HighlightStyle, InteractiveText,
    IntoElement, SharedString, Stateful, StyledText, UnderlineStyle, Window, div, prelude::*, px,
    relative,
};
use gpui_base::SelectableText;
use lapis_model::{Artwork, Attachment, Card, Episode, MessageBody, Song, Track};
use lapis_ui::{
    ActiveTheme, ContextMenu, Cover, CoverArt, Icon, IconName, Menu, Scripted as _, Wording,
};

use super::leave_for;
use crate::app::outside;
use crate::data::{artwork, scripts};
use crate::links::{self, Link, Target};
use crate::services::services;
use crate::shell::account;
use crate::shell::route::Route;
use crate::text::{common, messages as text};
use crate::things::song_actions::{self, Pick};
use crate::things::{self, Thing, cards, episodes, song_marks};

/// Width of the card of an item.
pub const CARD: f32 = 248.;
const COVER: f32 = 44.;

/// One line that describes a message, for the list of conversations.
pub fn preview(body: &MessageBody) -> SharedString {
    let line = match (&body.attachment, &body.text) {
        (None, None) | (Some(Attachment::Unknown), None) => return text::unknown().into(),
        (None | Some(Attachment::Unknown), Some(text)) => text.to_string(),
        (Some(Attachment::Card(card)), said) => said.as_ref().unwrap_or(&card.title).to_string(),
        (Some(Attachment::Song(song)), _) => text::song(&song.title),
        (Some(Attachment::Album(album)), _) => text::album(&album.title),
        (Some(Attachment::Artist(artist)), _) => text::artist(&artist.name),
        (Some(Attachment::Playlist(playlist)), _) => text::playlist(&playlist.title),
        (Some(Attachment::Podcast(podcast)), _) => text::podcast(&podcast.title),
        (Some(Attachment::Episode(episode)), _) => text::episode(&episode.title),
        (Some(Attachment::Person(person)), _) => text::person(&person.name),
        (Some(Attachment::Comment(comment)), _) => text::comment(&comment.text),
        (Some(Attachment::Picture(_)), _) => return text::picture().into(),
    };
    line.replace(['\n', '\r'], " ").into()
}

/// Opens an item of the service in lapis, and everything else in the browser.
pub fn follow(target: Target, cx: &mut App) {
    match target {
        Target::Item(Link::Song(id)) => links::play_song(id, cx),
        Target::Item(Link::Page(route)) => leave_for(route, cx),
        Target::Web(address) => outside::open_page(&address, cx),
    }
}

/// The web addresses in a text.
fn addresses(text: &str) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(at) = text[from..].find("http").map(|at| from + at) {
        let rest = &text[at..];
        // Emoticons are written in square brackets.
        let is_part = |it: char| it.is_ascii_graphic() && !"<>\"[]".contains(it);
        let end = rest.find(|it| !is_part(it)).unwrap_or(rest.len());
        let address = rest[..end].trim_end_matches(['.', ',', ';', ':', '!', '?', ')', '\'']);
        let host = (address.strip_prefix("https://")).or_else(|| address.strip_prefix("http://"));
        if host.is_some_and(|host| !host.is_empty()) {
            found.push(at..at + address.len());
            from = at + address.len();
        } else {
            from = at + "http".len();
        }
    }
    found
}

/// The text of a message. It can be selected, or has links if there are web
/// addresses in it. `is_mine` is for the text on the accent color.
pub fn words(id: ElementId, words: &Arc<str>, is_mine: bool, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let script = scripts::sentence(words, cx);
    let frame = div().line_height(relative(1.5)).script(script);
    let ranges = addresses(words);
    if ranges.is_empty() {
        let selectable = SelectableText::new(id, words.clone());
        let selectable = if is_mine {
            selectable.selection_color(theme.on_accent.opacity(0.35))
        } else {
            selectable
        };
        return frame.child(selectable).into_any_element();
    }
    let link = HighlightStyle {
        color: (!is_mine).then_some(theme.accent),
        underline: Some(UnderlineStyle {
            thickness: px(1.),
            ..UnderlineStyle::default()
        }),
        ..HighlightStyle::default()
    };
    let styled = StyledText::new(words.clone());
    let styled = styled.with_highlights(ranges.iter().map(|range| (range.clone(), link)));
    let targets: Vec<_> = (ranges.iter())
        .map(|range| Arc::<str>::from(&words[range.clone()]))
        .collect();
    let linked = InteractiveText::new(id, styled).on_click(ranges, move |at, _, cx| {
        cx.stop_propagation();
        if let Some(target) = Target::of(&targets[at..=at]) {
            follow(target, cx);
        }
    });
    frame.child(linked).into_any_element()
}

type Click = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// A compact card: a cover with a title and a line below it.
pub struct Tile {
    id: ElementId,
    picture: Option<AnyElement>,
    title: Wording,
    line: Option<Wording>,
    note: Option<&'static str>,
    plays: bool,
    on_click: Option<Click>,
}

impl Tile {
    pub fn new(id: impl Into<ElementId>, title: impl Into<Wording>) -> Self {
        Self {
            id: id.into(),
            picture: None,
            title: title.into(),
            line: None,
            note: None,
            plays: false,
            on_click: None,
        }
    }

    pub fn art(self, art: CoverArt, is_round: bool, cx: &App) -> Self {
        let radius = if is_round {
            px(COVER / 2.)
        } else {
            cx.theme().radius_sm
        };
        self.picture(Cover::new(art, px(COVER)).radius(radius))
    }

    /// Shows something other than a cover, which is as large.
    pub fn picture(mut self, picture: impl IntoElement) -> Self {
        self.picture = Some(picture.into_any_element());
        self
    }

    /// Shows a play button over the cover while the pointer is on the card.
    pub fn plays(mut self) -> Self {
        self.plays = true;
        self
    }

    pub fn line(mut self, line: impl Into<Wording>) -> Self {
        self.line = Some(line.into()).filter(|line| !line.is_empty());
        self
    }

    pub fn on_click(mut self, click: impl Fn(&mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(move |_, _, cx| click(cx)));
        self
    }

    pub fn draw(self, cx: &App) -> Stateful<Div> {
        const GROUP: &str = "tile";
        let theme = cx.theme();
        let (hover, pressed) = (theme.ink(0.1), theme.ink(0.14));
        let play = self.plays.then(|| {
            div()
                .absolute()
                .inset_0()
                .rounded(theme.radius_sm)
                .bg(gpui::black().opacity(0.45))
                .flex()
                .items_center()
                .justify_center()
                .opacity(0.)
                .group_hover(GROUP, |style| style.opacity(1.))
                .child(
                    Icon::new(IconName::PlayFilled)
                        .size(px(15.))
                        .color(gpui::white()),
                )
        });
        let cover = self
            .picture
            .map(|picture| div().relative().flex_none().child(picture).children(play));
        let is_plain = self.line.is_none() && self.note.is_none();
        div()
            .id(self.id)
            .group(GROUP)
            .w_full()
            .p(px(8.))
            .flex()
            .items_center()
            .gap(px(10.))
            .rounded(theme.radius_lg)
            .bg(theme.ink(0.06))
            .when_some(self.on_click, |tile, on_click| {
                tile.cursor_pointer()
                    .hover(move |style| style.bg(hover))
                    .active(move |style| style.bg(pressed))
                    .on_click(on_click)
            })
            .children(cover)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .map(|title| {
                                if is_plain {
                                    title.line_clamp(2).text_ellipsis()
                                } else {
                                    title.truncate()
                                }
                            })
                            .child(self.title),
                    )
                    .children(self.line.map(|line| {
                        div()
                            .truncate()
                            .text_size(theme.text_small)
                            .text_color(theme.text_on_glass)
                            .child(line)
                    }))
                    .children(self.note.map(|note| {
                        div()
                            .text_size(theme.text_small)
                            .text_color(theme.text_tertiary)
                            .child(note)
                    })),
            )
    }
}

/// `歌单 · 小林`, or only the first part.
fn kind_and(kind: &str, more: &str) -> String {
    if more.is_empty() {
        kind.to_owned()
    } else {
        format!("{kind} · {more}")
    }
}

fn of_song(song: &Song, window: &mut Window, cx: &mut App) -> AnyElement {
    let id = song.id;
    let album = &song.album;
    let art = artwork::cover(&album.artwork, artwork::seed(album), px(COVER), window, cx);
    let tile = Tile::new("item", song_marks::title(song, cx))
        .art(art, false, cx)
        .plays()
        .line(song_marks::by(song, cx))
        .on_click(move |cx| links::play_song(id, cx));
    let song = Arc::new(song.clone());
    let menu = move |_: &mut Window, cx: &mut App| -> Menu {
        // The service may know more about it by now than when it was sent.
        let known = services(cx).songs.read(cx).song(id).cloned();
        let pick = Pick {
            track: Track::Song(id),
            song: known.unwrap_or_else(|| song.clone()),
            podcast: None,
        };
        let play = move |cx: &mut App| links::play_song(id, cx);
        song_actions::menu(vec![pick], episodes::mixed(text::private()), play, cx)
    };
    ContextMenu::new("item-menu", tile.draw(cx), menu).into_any_element()
}

fn of_episode(episode: &Episode, window: &mut Window, cx: &mut App) -> AnyElement {
    let id = episode.id;
    let art = episodes::art(episodes::picture(episode), px(COVER), window, cx);
    let tile = Tile::new("item", episode.title.clone())
        .art(art, false, cx)
        .plays()
        .line(episodes::of_podcast(episode))
        .on_click(move |cx| links::play_episode_with(id, cx));
    let episode = Arc::new(episode.clone());
    let menu = move |_: &mut Window, cx: &mut App| {
        let play = Rc::new(move |cx: &mut App| links::play_episode_with(id, cx));
        let source = episodes::mixed(text::private());
        episodes::menu(vec![episode.clone()], source, play, cx)
    };
    ContextMenu::new("item-menu", tile.draw(cx), menu).into_any_element()
}

fn of_thing(
    thing: Thing,
    is_round: bool,
    line: String,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let route = thing.kind.route();
    let art = cards::art(&thing, px(COVER), window, cx);
    let tile = Tile::new("item", thing.name(cx))
        .art(art, is_round, cx)
        .line(line)
        .on_click(move |cx| leave_for(route, cx));
    let menu = move |_: &mut Window, cx: &mut App| things::menu(&thing, cx);
    ContextMenu::new("item-menu", tile.draw(cx), menu).into_any_element()
}

/// The cover of a card or of the item of a comment, if it has one.
pub fn cover_of(cover: &Artwork, side: f32, window: &mut Window, cx: &mut App) -> Option<CoverArt> {
    (*cover != Artwork::None).then(|| artwork::cover(cover, 0, px(side), window, cx))
}

fn of_card(card: &Card, window: &mut Window, cx: &mut App) -> AnyElement {
    let target = Target::of(&card.addresses);
    let tile = Tile::new("item", card.title.clone());
    let tile = match cover_of(&card.cover, COVER, window, cx) {
        Some(art) => tile.art(art, false, cx),
        None => tile,
    };
    let mut tile = tile.line(card.details.clone().unwrap_or_default());
    match target {
        Some(target) => tile = tile.on_click(move |cx| follow(target.clone(), cx)),
        None => tile.note = Some(text::only_official()),
    }
    tile.draw(cx).into_any_element()
}

/// A line in place of something that cannot be shown.
pub fn note(words: &'static str, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .py(px(7.))
        .px(px(11.))
        .rounded(theme.radius_lg)
        .bg(theme.ink(0.06))
        .text_size(theme.text_small)
        .text_color(theme.text_on_glass)
        .child(words)
}

/// The card of an attachment. Pictures and comments need the conversation, so
/// they are not drawn here.
pub fn card(attachment: &Attachment, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let card = match attachment {
        Attachment::Song(song) => of_song(song, window, cx),
        Attachment::Episode(episode) => of_episode(episode, window, cx),
        Attachment::Album(album) => {
            let line = kind_and(common::album(), &song_marks::names(&album.artists));
            of_thing(Thing::from(&**album), false, line, window, cx)
        }
        Attachment::Artist(artist) => {
            let line = common::artist().to_owned();
            of_thing(Thing::from(&**artist), true, line, window, cx)
        }
        Attachment::Playlist(playlist) => {
            let owner = playlist.owner.as_ref().map_or("", |owner| &*owner.name);
            let line = kind_and(common::playlist(), owner);
            of_thing(Thing::from(&**playlist), false, line, window, cx)
        }
        Attachment::Podcast(podcast) => {
            let about = podcast.category.as_deref().unwrap_or_default();
            let line = kind_and(common::podcast(), about);
            of_thing(Thing::from(&**podcast), false, line, window, cx)
        }
        Attachment::Person(person) => {
            let id = person.id;
            let tile = Tile::new("item", person.name.clone())
                .picture(account::avatar(person, COVER, window, cx))
                .line(text::person_card())
                .on_click(move |cx| leave_for(Route::Person(id), cx));
            let thing = Thing::from(person);
            let menu = move |_: &mut Window, cx: &mut App| things::menu(&thing, cx);
            ContextMenu::new("item-menu", tile.draw(cx), menu).into_any_element()
        }
        Attachment::Card(card) => of_card(card, window, cx),
        Attachment::Unknown => note(text::unknown(), cx).into_any_element(),
        Attachment::Comment(_) | Attachment::Picture(_) => return None,
    };
    Some(card)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_end_where_the_sentence_goes_on() {
        let found = |text: &'static str| -> Vec<&str> {
            let ranges = addresses(text).into_iter();
            ranges.map(|range| &text[range]).collect()
        };
        assert_eq!(
            found("看 https://example.com/a?b=1&c=2，还有http://example.org/x。"),
            ["https://example.com/a?b=1&c=2", "http://example.org/x"]
        );
        assert_eq!(found("(https://example.com/a)."), ["https://example.com/a"]);
        assert_eq!(
            found("https://example.com/a[大笑]"),
            ["https://example.com/a"]
        );
        assert_eq!(found("http https:// httpx"), [""; 0]);
    }
}

#[cfg(all(test, feature = "devtools"))]
mod copying {
    use gpui::{Context, FocusHandle, Modifiers, MouseButton, Render, TestAppContext, point, size};
    use gpui_base::{Root, TextSelectionLayer};
    use lapis_ui::clipboard;

    use super::*;
    use crate::made_up;

    struct Alone(FocusHandle);

    impl Render for Alone {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            clipboard::serve_selection(div(), cx)
                .size_full()
                .track_focus(&self.0)
                .child(words("words".into(), &"copied".into(), false, cx))
                .child(TextSelectionLayer)
        }
    }

    /// With mock data nothing may reach the clipboard of the system.
    #[gpui::test]
    fn a_selected_message_goes_to_the_clipboard_of_the_mock_data(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        cx.update(gpui_base::init);
        cx.update(clipboard::pretend);
        let (_, cx) = cx.add_window_view(|window, cx| {
            let focus = cx.focus_handle();
            focus.focus(window, cx);
            let alone = cx.new(|_| Alone(focus));
            Root::new(alone, window, cx)
        });
        cx.simulate_resize(size(px(400.), px(300.)));
        let (start, end) = (point(px(1.), px(8.)), point(px(300.), px(8.)));
        cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
        cx.simulate_keystrokes("ctrl-c");
        assert_eq!(cx.read(clipboard::read).as_deref(), Some("copied"));
        assert!(cx.read_from_clipboard().is_none());
    }
}
