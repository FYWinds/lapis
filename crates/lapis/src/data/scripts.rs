//! In which script the names of songs and what belongs to them are. The rule is
//! [`Script`]'s; here is what the client knows for it, and what came of it: a
//! list asks in every frame.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use gpui::{App, Context, Entity};
use lapis_model::{AlbumSummary, ArtistRef, Song};
use lapis_store::CacheKey;
use lapis_text::{Company, Script};

use crate::lyrics::CurrentLyrics;
use crate::services::services;

/// So many are kept before all are decided anew.
const MOST: usize = 4096;

/// The scripts of what is said about a song or an album.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Names {
    pub title: Script,
    pub alias: Script,
    /// Of the line with all of them.
    pub artists: Script,
    pub album: Script,
}

/// What a text is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Role {
    Song,
    /// With its artists in one text.
    Pair,
    Album,
    Name,
    Sentence,
}

/// What was looked at, and what came of it. As long as the texts are held here,
/// nothing else can be where they are.
struct Decided {
    texts: Box<[Arc<str>]>,
    names: Names,
}

/// The title and the first artist, which files have as well.
type Work = (Arc<str>, Arc<str>);

#[derive(Default)]
pub struct Scripts {
    decided: RefCell<HashMap<(usize, Role), Decided>>,
    /// What songs are sung in whose names alone say something else.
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
        // It is a translation as often as not.
        alias: alias.map_or(Script::Usual, Script::of_name),
        artists: title.of_beside(artists()),
        album: title.of_beside([&*song.album.name]),
    }
}

impl Scripts {
    /// Remembers from one frame to the next, by where the texts are: they are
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

    /// Takes note of what the current song is sung in.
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

    /// Follows what is sung, beginning with what was heard in other runs.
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
                    // Something was noted, and written down, without these.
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

/// Of an album about which not more is known than these.
pub fn titled(title: &Arc<str>, artists: &[ArtistRef], cx: &App) -> Names {
    scripts(cx).of_album(title, artists)
}

/// Of a song or an album whose artists are one text, as in charts.
pub fn pair(title: &Arc<str>, by: &Arc<str>, cx: &App) -> Names {
    scripts(cx).of_pair(title, by)
}

/// Of an artist.
pub fn name(name: &Arc<str>, cx: &App) -> Script {
    scripts(cx).of_text(name, Role::Name, Script::of_name)
}

/// Of what a user has written.
pub fn sentence(text: &Arc<str>, cx: &App) -> Script {
    scripts(cx).of_text(text, Role::Sentence, Script::of_sentence)
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use futures_lite::future::block_on;
    use gpui::{AppContext as _, TestAppContext};
    use lapis_model::{Origin, PlaylistId, Scene, Track};
    use lapis_player::queue::{Candidate, Source};
    use lapis_text::Script::{Japanese, Usual};

    use super::*;
    use crate::made_up::{self, until};

    /// The made-up playlist with songs from abroad.
    const OVERSEAS: PlaylistId = PlaylistId(12);

    #[gpui::test]
    fn what_a_song_is_sung_in_is_known_from_then_on(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let answer = cx.read(|cx| services(cx).ask(|it| it.playlist(OVERSEAS)));
        let playlist = block_on(answer).expect("it is made up");
        let ids = playlist.entries.iter().map(|entry| entry.song).collect();
        let songs = cx.read(|cx| services(cx).ask(|it| it.songs(ids)));
        let songs = block_on(songs).expect("they are made up");
        let song_of = |title: &str| {
            let song = songs.iter().find(|song| &*song.title == title);
            song.expect("it is in there").clone()
        };
        let (unclear, chinese) = (song_of("誰何"), song_of("海角今夜"));
        let title = |of: &Song, cx: &App| song(of, cx).title;
        cx.read(|cx| {
            assert_eq!(title(&song_of("直線道路"), cx), Japanese);
            assert_eq!(title(&unclear, cx), Usual);
            assert_eq!(title(&chinese, cx), Usual);
        });

        let list = [&unclear, &chinese].map(Candidate::from).to_vec();
        let source = Source {
            origin: Origin::Other,
            name: "list".into(),
            scene: Scene::Elsewhere,
        };
        let playback = cx.read(|cx| services(cx).playback.clone());
        playback.update(cx, |playback, cx| {
            playback.play_list(list, Some(0), source, cx);
        });
        until(cx, "its lyrics", |cx| title(&unclear, cx) == Japanese);
        assert_eq!(cx.read(|cx| song(&unclear, cx).artists), Japanese);

        cx.read(|cx| services(cx).engine.player().next());
        until(cx, "those of the next one", |cx| {
            let lyrics = services(cx).lyrics.read(cx);
            lyrics.is_of(Some(Track::Song(chinese.id))) && lyrics.sheet().is_some()
        });
        cx.read(|cx| {
            assert_eq!(title(&chinese, cx), Usual);
            assert_eq!(title(&unclear, cx), Japanese);
        });

        // Like the next start.
        let anew = cx.new(|_| Scripts::default());
        let lyrics = cx.read(|cx| services(cx).lyrics.clone());
        assert_eq!(
            anew.read_with(cx, |it, _| it.of_song(&unclear).title),
            Usual
        );
        anew.update(cx, |anew, cx| anew.follow(&lyrics, cx));
        until(cx, "what was written down", |cx| {
            anew.read(cx).of_song(&unclear).title == Japanese
        });
    }
}
