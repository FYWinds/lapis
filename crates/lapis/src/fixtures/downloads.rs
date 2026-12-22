//! What the made-up service gives for a file to keep.

use std::sync::Arc;

use lapis_model::{Answer, Download, Label, Lyrics, Media, SongId};

use super::{backend::after, verses::Verses};

pub fn download(media: Answer<Media>) -> Answer<Download> {
    Box::pin(async move {
        Ok(Download {
            media: media.await?,
            label: Label::default(),
            episode: None,
        })
    })
}

pub fn lyric_text(song: SongId) -> Answer<Option<Arc<str>>> {
    after(100, move || {
        let Some(Ok(Lyrics::Written(sheet))) = Verses::Usual.lyrics(song) else {
            return Ok(None);
        };
        let lines = sheet.lines.iter().map(|line| {
            let at = line.start.as_secs();
            format!("[{:02}:{:02}.00]{}\n", at / 60, at % 60, line.text)
        });
        Ok(Some(lines.collect::<String>().into()))
    })
}
