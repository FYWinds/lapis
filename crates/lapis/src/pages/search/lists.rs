//! Results shown as rows, and playback from the songs in the overview.

use std::{rc::Rc, sync::Arc};

use gpui::Context;
use lapis_find::Query;
use lapis_model::Song;
use lapis_player::queue::Candidate;
use lapis_text::Script;
use lapis_ui::{TrackColumn, Wording};

use super::{SONGS, SearchPage, source};
use crate::search::Term;
use crate::services::services;
use crate::song_list::Entry;
use crate::song_list::ListSpec;
use crate::text;
use crate::things::episodes as podcast_episodes;
use crate::things::song_actions::Noun;

impl SearchPage {
    pub(super) fn list_songs(&mut self, term: Term, cx: &mut Context<Self>) {
        let Some(found) = self.found.get_mut(&term) else {
            return;
        };
        let songs = &found.songs.read(cx).items;
        if songs.len() == found.song_list.len(cx) {
            return;
        }
        let songs: Vec<_> = songs.iter().cloned().map(Arc::new).collect();
        let entries = songs.iter().cloned().map(Entry::from).collect();
        let shared = services(cx).songs.clone();
        shared.update(cx, |shared, cx| shared.add(songs, cx));
        let spec = |_: &mut Context<Self>| {
            let mut spec = ListSpec::new(source(term));
            spec.columns = Rc::new(|_, _| {
                use TrackColumn::*;
                vec![Index, Cover, Title, Album, Like, Duration]
            });
            spec.sortable = false;
            spec
        };
        found.song_list.show(entries, spec, cx);
    }

    pub(super) fn list_lyrics(&mut self, term: Term, cx: &mut Context<Self>) {
        let Some(found) = self.found.get_mut(&term) else {
            return;
        };
        let lyrics = &found.lyrics.read(cx).items;
        if lyrics.len() == found.lyric_list.len(cx) {
            return;
        }
        let corrected = (found.overview.value()).and_then(|it| it.corrected.as_ref());
        let words = corrected.map_or_else(|| term.words(), |it| it.words.clone());
        let query = Query::new(&words);
        let songs: Vec<_> = (lyrics.iter())
            .map(|found| Arc::new(found.song.clone()))
            .collect();
        let entries = lyrics.iter().zip(&songs).map(|(found, song)| {
            let line = Wording::new(found.line.clone(), Script::of_name(&found.line));
            Entry {
                line: Some((line, query.hits(&found.line))),
                ..Entry::from(song.clone())
            }
        });
        let entries = entries.collect();
        let shared = services(cx).songs.clone();
        shared.update(cx, |shared, cx| shared.add(songs, cx));
        let spec = |_: &mut Context<Self>| {
            let mut spec = ListSpec::new(source(term));
            spec.columns = Rc::new(|_, _| {
                use TrackColumn::*;
                vec![Cover, Title, Artists, Like, Duration]
            });
            spec.sortable = false;
            spec
        };
        found.lyric_list.show(entries, spec, cx);
    }

    pub(super) fn list_episodes(&mut self, term: Term, cx: &mut Context<Self>) {
        let Some(found) = self.found.get_mut(&term) else {
            return;
        };
        let episodes = &found.episodes.read(cx).items;
        if episodes.len() == found.episode_list.len(cx) {
            return;
        }
        found.episode_kind.add(episodes);
        let entries = (episodes.iter())
            .map(|episode| podcast_episodes::entry(episode, cx))
            .collect();
        let kind = found.episode_kind.clone();
        let spec = |_: &mut Context<Self>| {
            let mut spec = ListSpec::new(source(term));
            spec.columns = Rc::new(|_, _| {
                use TrackColumn::*;
                vec![Cover, Title, Heard, Plays, Published, Duration]
            });
            spec.labels = vec![(TrackColumn::Title, text::common::episode().into())];
            spec.noun = Noun::Episodes;
            spec.kind = Some(Rc::new(kind));
            spec.sortable = false;
            spec
        };
        found.episode_list.show(entries, spec, cx);
    }

    /// Lists the first few songs in the overview.
    pub(super) fn list_first_songs(&mut self, term: Term, cx: &mut Context<Self>) {
        let Some(found) = self.found.get_mut(&term) else {
            return;
        };
        let Some(overview) = found.overview.value() else {
            return;
        };
        let songs = overview.songs.items.iter().take(SONGS);
        let songs: Vec<_> = songs.cloned().map(Arc::new).collect();
        if songs.is_empty() || found.first_songs.songs().is_some() {
            return;
        }
        let entries = songs.iter().cloned().map(Entry::from).collect();
        let shared = services(cx).songs.clone();
        shared.update(cx, |shared, cx| shared.add(songs, cx));
        let spec = |cx: &mut Context<Self>| {
            let page = cx.weak_entity();
            let mut spec = ListSpec::new(source(term));
            spec.columns = Rc::new(|_, _| {
                use TrackColumn::*;
                vec![Cover, Title, Album, Like, Duration]
            });
            spec.headless = true;
            spec.sortable = false;
            spec.play_from = Some(Rc::new(move |row, cx| {
                let _ = page.update(cx, |page, cx| page.start_from(term, row, cx));
            }));
            spec
        };
        found.first_songs.show(entries, spec, cx);
    }

    /// Plays from a song in the overview and continues with the other results.
    fn start_from(&mut self, term: Term, row: usize, cx: &mut Context<Self>) {
        let Some(found) = self.found.get_mut(&term) else {
            return;
        };
        found.starts = Some(row);
        let songs = found.songs.clone();
        if songs.read(cx).is_pending() {
            return songs.update(cx, |songs, cx| songs.more(cx));
        }
        self.start(term, cx);
    }

    pub(super) fn start(&mut self, term: Term, cx: &mut Context<Self>) {
        let Some(found) = self.found.get_mut(&term) else {
            return;
        };
        let songs = found.songs.read(cx);
        if songs.is_pending() {
            return;
        }
        let Some((row, overview)) = found.starts.take().zip(found.overview.value()) else {
            return;
        };
        let first: Vec<&Song> = overview.songs.items.iter().take(SONGS).collect();
        let others = songs.items.iter();
        let others = others.filter(|song| first.iter().all(|it| it.id != song.id));
        let list: Vec<Candidate> = (first.iter().copied().chain(others))
            .map(Candidate::from)
            .collect();
        let playback = services(cx).playback.clone();
        // Deferred because the player reads the page, which is still borrowed.
        cx.defer(move |cx| {
            playback.update(cx, |playback, cx| {
                playback.play_list(list, Some(row), source(term), cx);
            });
        });
    }
}
