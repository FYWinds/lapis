//! The song list of a page, with its search field, buttons and overlays.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{App, AppContext as _, ClickEvent, Context, Entity, SharedString, Window, px};
use lapis_model::Track;
use lapis_ui::{
    Button, ButtonVariant, CoverArt, FindField, IconButton, IconName, InputState, PageFrame,
    PageScroll, Wording,
};

use crate::shell::navigator::{Action, Headline};
use crate::song_list::{Entry, ListSpec, SongList};
use crate::text;

/// A song list that is created when its first songs are available.
pub struct Listing {
    songs: Option<Entity<SongList>>,
    find: Option<Entity<InputState>>,
    /// Scroll to the current track once the songs are available.
    shows_playing: bool,
    /// Whether the tab with the list is selected.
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

    /// Adds a field to search the list.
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

    /// Replaces the songs. The first call creates the list from `spec`.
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
                // The page shows the song count and the playback state.
                cx.observe(&songs, |_, _, cx| cx.notify()).detach();
                self.songs = Some(songs);
            }
        }
        if std::mem::take(&mut self.shows_playing) {
            self.show_playing(cx);
        }
    }

    /// Removes the list. The next call to [`Self::show`] creates a new one.
    pub fn clear(&mut self) {
        self.songs = None;
    }

    /// Scrolls to the current track, or does so once the songs are available.
    pub fn show_playing(&mut self, cx: &App) {
        match &self.songs {
            Some(songs) => songs.read(cx).show_playing(cx),
            None => self.shows_playing = true,
        }
    }

    /// Scrolls to a track, and clears the search if it hides the track.
    pub fn show_track(&self, track: Track, window: &mut Window, cx: &mut App) {
        if let Some(find) = &self.find {
            find.update(cx, |find, cx| find.set_value("", window, cx));
        }
        if let Some(songs) = &self.songs {
            songs.update(cx, |songs, cx| songs.show_track(track, cx));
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

    /// The search field, if the list is on screen.
    pub fn find_field(&self) -> Option<FindField> {
        let find = self.find.as_ref().filter(|_| self.is_shown)?;
        Some(FindField::new("find", find))
    }

    /// The current search text.
    pub fn words(&self, cx: &App) -> SharedString {
        let find = self.find.as_ref();
        find.map_or_else(SharedString::default, |find| find.read(cx).value())
    }

    /// Adds the overlays of the list to the page, and the data for navigating
    /// it.
    pub fn frame(&self, frame: PageFrame, window: &mut Window, cx: &mut App) -> PageFrame {
        let frame = match self.songs.as_ref().filter(|_| self.is_shown) {
            Some(songs) => frame.guide(songs.read(cx).guide(cx)),
            None => frame,
        };
        self.over(frame, window, cx)
    }

    /// Adds only the overlays, for a list that is not the main content of the
    /// page.
    pub fn over(&self, frame: PageFrame, window: &mut Window, cx: &mut App) -> PageFrame {
        let songs = self.songs.iter();
        let above = songs.flat_map(|songs| SongList::above(songs, window, cx));
        above.fold(frame, PageFrame::above)
    }

    // Header buttons.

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

/// Plays or pauses a list. `songs` is `None` until the list exists.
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
        // Fits both labels, so that the width does not change.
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

/// If the page has tabs, `pick` has to switch to the one with the list.
pub fn pick_button(pick: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> IconButton {
    IconButton::new("pick", IconName::ListChecks)
        .tooltip(text::common::select_many())
        .on_click(pick)
}

/// The top bar content for when the page header is scrolled out of view.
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
