//! The scripts that the names of songs, albums and artists are written in. The
//! rules are in [`Script`]; this module supplies what the client knows and
//! caches the results, because lists ask on every frame.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use gpui::{App, Context, Entity};
use lapis_model::{AlbumSummary, ArtistRef, Song};
use lapis_store::CacheKey;
use lapis_text::{Company, Script};

use crate::lyrics::CurrentLyrics;
use crate::services::services;

/// The cache is cleared when it reaches this many entries.
const MOST: usize = 4096;

/// The scripts of the texts shown for a song or an album.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Names {
    pub title: Script,
    pub alias: Script,
    /// Of the line that lists all artists.
    pub artists: Script,
    pub album: Script,
}

/// What kind of text it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Role {
    Song,
    /// A title whose artists are a single text.
    Pair,
    Album,
    Name,
    Sentence,
}

/// The texts that were examined, and the result. Holding the texts here ensures
/// that nothing else can be allocated at their addresses.
struct Decided {
    texts: Box<[Arc<str>]>,
    names: Names,
}

/// The title and the first artist, which local files have as well.
type Work = (Arc<str>, Arc<str>);

#[derive(Default)]
pub struct Scripts {
    decided: RefCell<HashMap<(usize, Role), Decided>>,
    /// The scripts of the lyrics, for songs whose names suggest another one.
    sung: HashMap<Work, Script>,
}

fn work(song: &Song) -> Work {
    let artist = song.artists.first();
    let artist = artist.map_or_else(|| "".into(), |artist| artist.name.clone());
    (song.title.clone(), artist)
}

fn of_song(song: &Song, sung: Option<Script>) -> Names {
    let artists = || song.artists.iter().map(|artist| &*artist.name);
    let company = Company {
        album: &song.album.name,
        sung,
    };
    let title = Script::of_title(&song.title, artists(), company);
    let alias = song.subtitle.as_deref();
    Names {
        title,
        // The alias is often a translation.
        alias: alias.map_or(Script::Usual, Script::of_name),
        artists: title.of_beside(artists()),
        album: title.of_beside([&*song.album.name]),
    }
}

impl Scripts {
    /// Caches the result between frames by the addresses of the texts, which are
    /// shared and never change.
    fn remember<'a>(
        &self,
        role: Role,
        texts: impl Iterator<Item = &'a Arc<str>> + Clone,
        decide: impl FnOnce() -> Names,
    ) -> Names {
        let first = texts.clone().next();
        let at = first.map_or(0, |text| Arc::as_ptr(text).cast::<u8>() as usize);
        let mut all = self.decided.borrow_mut();
        if let Some(decided) = all.get(&(at, role)) {
            let mut known = decided.texts.iter();
            let same = |text| known.next().is_some_and(|known| Arc::ptr_eq(known, text));
            if texts.clone().all(same) && known.next().is_none() {
                return decided.names;
            }
        }
        if all.len() >= MOST {
            all.clear();
        }
        let names = decide();
        let texts = texts.cloned().collect();
        all.insert((at, role), Decided { texts, names });
        names
    }

    fn of_song(&self, song: &Song) -> Names {
        let texts = [&song.title, &song.album.name].into_iter();
        let texts = texts.chain(&song.subtitle);
        let texts = texts.chain(song.artists.iter().map(|artist| &artist.name));
        self.remember(Role::Song, texts, || {
            of_song(song, self.sung.get(&work(song)).copied())
        })
    }

    fn of_album(&self, title: &Arc<str>, artists: &[ArtistRef]) -> Names {
        let names = artists.iter().map(|artist| &artist.name);
        let texts = std::iter::once(title).chain(names.clone());
        self.remember(Role::Album, texts, || {
            let names = || names.clone().map(|name| &**name);
            let title = Script::of_title(title, names(), Company::default());
            Names {
                title,
                artists: title.of_beside(names()),
                ..Names::default()
            }
        })
    }

    fn of_pair(&self, title: &Arc<str>, by: &Arc<str>) -> Names {
        self.remember(Role::Pair, [title, by].into_iter(), || {
            let title = Script::of_title(title, [&**by], Company::default());
            Names {
                title,
                artists: title.of_beside([&**by]),
                ..Names::default()
            }
        })
    }

    fn of_text(&self, text: &Arc<str>, role: Role, rule: fn(&str) -> Script) -> Script {
        let names = self.remember(role, std::iter::once(text), || Names {
            title: rule(text),
            ..Names::default()
        });
        names.title
    }

    /// Records the script of the current song's lyrics.
    fn listen(&mut self, lyrics: &Entity<CurrentLyrics>, cx: &mut Context<Self>) {
        let lyrics = lyrics.read(cx);
        let playback = services(cx).playback.read(cx);
        let Some(song) = playback
            .own_song()
            .filter(|_| lyrics.is_of(playback.track()))
        else {
            return;
        };
        let Some(sung) = lyrics.sheet().and_then(|sheet| sheet.script()) else {
            return;
        };
        let work = work(song);
        let before = self.sung.get(&work).copied();
        let says_the_same = of_song(song, before) == of_song(song, Some(sung));
        if says_the_same {
            return;
        }
        self.sung.insert(work, sung);
        self.keep(cx);
        self.changed(cx);
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.decided.borrow_mut().clear();
        cx.refresh_windows();
    }

    fn keep(&self, cx: &App) {
        let sung = self.sung.iter().map(|((title, artist), script)| {
            let is_japanese = *script == Script::Japanese;
            (title.clone(), artist.clone(), is_japanese)
        });
        let profile = services(cx).engine.profile();
        drop(profile.cache(CacheKey::sung_scripts(), sung.collect()));
    }

    /// Observes the lyrics, and loads what was recorded in earlier runs.
    pub fn follow(&mut self, lyrics: &Entity<CurrentLyrics>, cx: &mut Context<Self>) {
        cx.observe(lyrics, |this, lyrics, cx| this.listen(&lyrics, cx))
            .detach();
        let kept = services(cx)
            .engine
            .profile()
            .cached(CacheKey::sung_scripts());
        cx.spawn(async move |this, cx| {
            let Ok(Some(kept)) = kept.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                let is_ahead = !this.sung.is_empty();
                for (title, artist, is_japanese) in kept.value {
                    let script = if is_japanese {
                        Script::Japanese
                    } else {
                        Script::Usual
                    };
                    this.sung.entry((title, artist)).or_insert(script);
                }
                if is_ahead {
                    // Something was recorded and saved without these entries.
                    this.keep(cx);
                }
                this.changed(cx);
            });
        })
        .detach();
    }
}

fn scripts(cx: &App) -> &Scripts {
    services(cx).scripts.read(cx)
}

pub fn song(song: &Song, cx: &App) -> Names {
    scripts(cx).of_song(song)
}

pub fn album(album: &AlbumSummary, cx: &App) -> Names {
    titled(&album.title, &album.artists, cx)
}

/// For an album of which only the title and the artists are known.
pub fn titled(title: &Arc<str>, artists: &[ArtistRef], cx: &App) -> Names {
    scripts(cx).of_album(title, artists)
}

/// For a song or an album whose artists are a single text, as in charts.
pub fn pair(title: &Arc<str>, by: &Arc<str>, cx: &App) -> Names {
    scripts(cx).of_pair(title, by)
}

/// For the name of an artist.
pub fn name(name: &Arc<str>, cx: &App) -> Script {
    scripts(cx).of_text(name, Role::Name, Script::of_name)
}

/// For text written by a user.
pub fn sentence(text: &Arc<str>, cx: &App) -> Script {
    scripts(cx).of_text(text, Role::Sentence, Script::of_sentence)
}
