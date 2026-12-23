//! The list of songs on a page, and what every page with one puts around it.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{App, AppContext as _, ClickEvent, Context, Entity, SharedString, Window, px};
use lapis_ui::{
    Button, ButtonVariant, CoverArt, FindField, IconButton, IconName, InputState, PageFrame,
    PageScroll, Wording,
};

use crate::shell::navigator::{Action, Headline};
use crate::song_list::{Entry, ListSpec, SongList};
use crate::text;

/// There is no list before there are songs for it.
pub struct Listing {
    songs: Option<Entity<SongList>>,
    find: Option<Entity<InputState>>,
    /// The row that plays is to be shown once the songs are there.
    shows_playing: bool,
    /// The page has it on screen, and not another of its tabs.
    is_shown: bool,
    scroll: PageScroll,
}

impl Listing {
    pub fn new(scroll: &PageScroll) -> Self {
        Self {
            songs: None,
            find: None,
            shows_playing: false,
            is_shown: true,
            scroll: scroll.clone(),
        }
    }

    /// With a field to look for songs in it.
    pub fn searched(self, hint: &'static str, window: &mut Window, cx: &mut App) -> Self {
        let find = cx.new(|cx| InputState::new(window, cx).placeholder(hint));
        Self {
            find: Some(find),
            ..self
        }
    }

    pub fn songs(&self) -> Option<&Entity<SongList>> {
        self.songs.as_ref()
    }

    pub fn len(&self, cx: &App) -> usize {
        self.songs.as_ref().map_or(0, |songs| songs.read(cx).len())
    }

    /// Puts other songs into the list, which is made with the first of them.
    pub fn show<P: 'static>(
        &mut self,
        entries: Arc<[Entry]>,
        spec: impl FnOnce(&mut Context<P>) -> ListSpec,
        cx: &mut Context<P>,
    ) {
        match &self.songs {
            Some(songs) => songs.update(cx, |songs, cx| songs.replace(entries, cx)),
            None => {
                let spec = spec(cx);
                let songs = cx.new(|cx| {
                    let mut songs = SongList::new(entries, spec, self.scroll.clone(), cx);
                    songs.set_shown(self.is_shown, cx);
                    if let Some(find) = &self.find {
                        songs.follow(find, cx);
                    }
                    songs
                });
                // The page says how many there are, and whether they play.
                cx.observe(&songs, |_, _, cx| cx.notify()).detach();
                self.songs = Some(songs);
            }
        }
        if std::mem::take(&mut self.shows_playing) {
            self.show_playing(cx);
        }
    }

    /// The next songs get a list of their own.
    pub fn clear(&mut self) {
        self.songs = None;
    }

    /// Goes to the row that plays, which may have to come first.
    pub fn show_playing(&mut self, cx: &App) {
        match &self.songs {
            Some(songs) => songs.read(cx).show_playing(cx),
            None => self.shows_playing = true,
        }
    }

    pub fn set_shown(&mut self, shown: bool, cx: &mut App) {
        self.is_shown = shown;
        if let Some(songs) = &self.songs {
            songs.update(cx, |songs, cx| songs.set_shown(shown, cx));
        }
    }

    pub fn toggle_picking(&self, cx: &mut App) {
        if let Some(songs) = &self.songs {
            songs.update(cx, |songs, cx| songs.toggle_picking(cx));
        }
    }

    /// The field to look for songs in, while the list is on screen.
    pub fn find_field(&self) -> Option<FindField> {
        let find = self.find.as_ref().filter(|_| self.is_shown)?;
        Some(FindField::new("find", find))
    }

    /// What is looked for.
    pub fn words(&self, cx: &App) -> SharedString {
        let find = self.find.as_ref();
        find.map_or_else(SharedString::default, |find| find.read(cx).value())
    }

    /// Puts what belongs to the list over the page, and helps with getting about
    /// in it.
    pub fn frame(&self, frame: PageFrame, window: &mut Window, cx: &mut App) -> PageFrame {
        let frame = match self.songs.as_ref().filter(|_| self.is_shown) {
            Some(songs) => frame.guide(songs.read(cx).guide(cx)),
            None => frame,
        };
        self.over(frame, window, cx)
    }

    /// The first of that alone, for a list that is not what the page is about.
    pub fn over(&self, frame: PageFrame, window: &mut Window, cx: &mut App) -> PageFrame {
        let songs = self.songs.iter();
        let above = songs.flat_map(|songs| SongList::above(songs, window, cx));
        above.fold(frame, PageFrame::above)
    }

    // What the header of the page offers.

    pub fn play_button(&self, cx: &App) -> Button {
        play_button(self.songs.as_ref(), cx)
    }

    pub fn shuffle_button(&self, cx: &App) -> Button {
        shuffle_button(self.songs.as_ref(), cx)
    }
}

type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

fn acting(songs: Option<&Entity<SongList>>, act: fn(&SongList, &mut App)) -> OnClick {
    let songs = songs.cloned();
    Box::new(move |_, _, cx| {
        if let Some(songs) = &songs {
            songs.update(cx, |songs, cx| act(songs, cx));
        }
    })
}

/// Plays a list, which there may not be yet, or pauses it.
pub fn play_button(songs: Option<&Entity<SongList>>, cx: &App) -> Button {
    let list = songs.map(|songs| songs.read(cx));
    let (label, icon) = if list.is_some_and(|list| list.is_playing(cx)) {
        (text::common::pause(), IconName::PauseFilled)
    } else {
        (text::common::play_all(), IconName::PlayFilled)
    };
    Button::new("play-all", label)
        .icon(icon)
        .variant(ButtonVariant::Primary)
        // As wide as with the other label.
        .min_width(px(102.))
        .disabled(list.is_none_or(SongList::is_empty))
        .on_click(acting(songs, SongList::play_all))
}

pub fn shuffle_button(songs: Option<&Entity<SongList>>, cx: &App) -> Button {
    Button::new("shuffle-all", text::common::shuffle())
        .icon(IconName::Shuffle)
        .disabled(songs.is_none_or(|songs| songs.read(cx).is_empty()))
        .on_click(acting(songs, SongList::play_shuffled))
}

/// `pick` turns to the list first, if the page has other tabs.
pub fn pick_button(pick: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> IconButton {
    IconButton::new("pick", IconName::ListChecks)
        .tooltip(text::common::select_many())
        .on_click(pick)
}

/// For the top bar, once the header with the buttons is out of sight.
pub fn headline(
    title: impl Into<Wording>,
    cover: CoverArt,
    songs: Option<Entity<SongList>>,
    cx: &App,
) -> Headline {
    let playing = songs.as_ref().map(|songs| songs.read(cx).is_playing(cx));
    Headline {
        title: title.into(),
        cover,
        playing: playing.unwrap_or(false),
        play: songs.map(|songs| {
            let play: Action =
                Rc::new(move |_, cx| songs.update(cx, |songs, cx| songs.play_all(cx)));
            play
        }),
    }
}
