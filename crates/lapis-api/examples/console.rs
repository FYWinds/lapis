//! Signs in, starts again with the saved session, lists the account's
//! playlists, opens one, gets the address of one song and downloads it if asked
//! to, on the terminal.
//!
//! Sends nothing without `--live`, and logs every request with it.

mod common;

use std::{
    env,
    fs::File,
    io::Write,
    path::{Path, PathBuf},
    process::ExitCode,
    thread,
    time::{Duration, Instant},
};

use futures_util::StreamExt;
use lapis_api::Api;
use lapis_model::{
    Account, Accounts, AudioRequest, Catalog, Library, LoginCode, LoginStep, Media, MediaRequest,
    Playability, Playback, PlaylistKind, PlaylistSummary, Purpose, Quality, Scene, Song, Track,
};
use md5::{Digest, Md5};
use qrcode::{QrCode, render::unicode::Dense1x2};

use common::{Outcome, ask, check, confirm, finish, open, start, wait};

const HELP: &str = "\
cargo run -p lapis-api --example console -- [options]

  --live            talk to the service; without it nothing is sent
  --refresh         with --live: also exchange the saved session for a new one,
                    which happens some seconds after the start
  --data <dir>      where the session and the device identity are kept
                    (default: %LOCALAPPDATA%\\lapis-console)
  --playlist <n>    open the nth playlist (default: 1)
  --song <n>        get the address of its nth playable song (default: 1)
  --quality <name>  standard, higher, exhigh, lossless or hires (default: exhigh)
  --save <file>     also download that song and check it; the file must not exist
  --sign-out        forget the saved session and stop

Signed requests, when these are set:
  LAPIS_SIGN_LIBRARY                  absolute path of a sign library
  LAPIS_SIGN_URL, LAPIS_SIGN_TOKEN    a sign server";

struct Options {
    live: bool,
    refresh: bool,
    data: Option<PathBuf>,
    playlist: usize,
    song: usize,
    quality: Quality,
    save: Option<PathBuf>,
    sign_out: bool,
}

/// When the refresh of a saved session is over. Leaving in the middle of it
/// could lose the new one.
const REFRESHED_AFTER: Duration = Duration::from_secs(10);

fn main() -> ExitCode {
    finish(
        options()
            .map_err(Into::into)
            .and_then(|options| run(&options)),
    )
}

fn run(options: &Options) -> Outcome<()> {
    if !options.live {
        println!("{HELP}\n\nNothing was sent. Add --live to talk to the service.");
        return Ok(());
    }
    if let Some(path) = options.save.as_ref().filter(|path| path.exists()) {
        return Err(format!("{} exists already", path.display()).into());
    }
    let mut api = start(options.data.clone(), options.refresh, |_| {})?;
    if options.sign_out {
        ask(api.sign_out())?;
        println!("Signed out here. The service still counts this device as signed in.");
        return Ok(());
    }
    let account = match ask(api.account())? {
        Some(account) => {
            println!("There is a saved session.");
            account
        }
        None => {
            let account = sign_in(&api)?;
            println!("Signed in. Starting again with the saved session.");
            drop(api);
            api = open(options.data.clone(), options.refresh)?;
            if ask(api.account())?.as_ref() != Some(&account) {
                return Err("the session was not kept".into());
            }
            account
        }
    };
    let started = Instant::now();
    println!("{} ({:?})\n", account.user.name, account.membership);

    browse(&api, options)?;
    if options.refresh {
        println!("\nWaiting for the session to be refreshed.");
        thread::sleep(REFRESHED_AFTER.saturating_sub(started.elapsed()));
        check()?;
    }
    Ok(())
}

fn browse(api: &Api, options: &Options) -> Outcome<()> {
    // The first request that needs the account: it fails if the service does
    // not take the session.
    let lists = ask(api.my_playlists())?;
    for (at, list) in lists.iter().enumerate() {
        println!("{}", list_line(at + 1, list));
    }
    let Some(chosen) = nth(&lists, options.playlist) else {
        return Err("no such playlist".into());
    };

    let playlist = ask(api.playlist(chosen.id))?;
    let mut songs = playlist.songs;
    if songs.is_empty() {
        let first = playlist.entries.iter().take(30);
        songs = ask(api.songs(first.map(|entry| entry.song).collect()))?;
    }
    println!(
        "\n{}: {} entries, {} songs so far",
        playlist.summary.title,
        playlist.entries.len(),
        songs.len()
    );
    for (at, song) in songs.iter().take(30).enumerate() {
        println!("{}", song_line(at + 1, song));
    }

    let playable: Vec<&Song> = songs
        .iter()
        .filter(|song| song.access.play == Playability::Playable)
        .collect();
    let Some(song) = nth(&playable, options.song) else {
        return Err("no such song".into());
    };
    let media = ask(api.media(MediaRequest {
        track: Track::Song(song.id),
        quality: options.quality,
        scene: match chosen.kind {
            PlaylistKind::Liked => Scene::Liked,
            _ => Scene::Elsewhere,
        },
    }))?;
    println!("\n{}\n{}", song.title, media_line(&media));
    if let Some(path) = &options.save {
        save(api, media, song, path)?;
    }
    Ok(())
}

/// Downloads the whole file in one go.
fn save(api: &Api, media: Media, song: &Song, path: &Path) -> Outcome<()> {
    let mut file = File::create_new(path)
        .map_err(|error| format!("{} cannot be created: {error}", path.display()))?;
    let expected = media.md5.clone();
    let started = Instant::now();
    let mut stream = ask(api.audio(AudioRequest {
        range: 0..media.size,
        media,
        duration: song.duration,
        purpose: Purpose::Play,
    }))?;
    let mut digest = Md5::new();
    let mut size = 0;
    while let Some(piece) = wait(stream.next()) {
        let piece = piece.map_err(|error| format!("after {size} bytes: {error}"))?;
        digest.update(&piece);
        file.write_all(&piece)?;
        size += piece.len();
    }
    file.sync_all()?;

    let digest: String = digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if expected.as_deref() != Some(&*digest) {
        return Err("the file is complete, but its MD5 is not the one announced".into());
    }
    println!(
        "Saved {size} bytes in {} ms to {}; the MD5 is right.",
        started.elapsed().as_millis(),
        path.display()
    );
    Ok(())
}

fn options() -> Result<Options, String> {
    let mut options = Options {
        live: false,
        refresh: false,
        data: None,
        playlist: 1,
        song: 1,
        quality: Quality::ExHigh,
        save: None,
        sign_out: false,
    };
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("{arg} needs a value"));
        let number = |text: String| text.parse().map_err(|_| format!("{text} is no number"));
        match arg.as_str() {
            "--live" => options.live = true,
            "--refresh" => options.refresh = true,
            "--data" => options.data = Some(value()?.into()),
            "--playlist" => options.playlist = number(value()?)?,
            "--song" => options.song = number(value()?)?,
            "--quality" => {
                options.quality = match value()?.as_str() {
                    "standard" => Quality::Standard,
                    "higher" => Quality::Higher,
                    "exhigh" => Quality::ExHigh,
                    "lossless" => Quality::Lossless,
                    "hires" => Quality::HiRes,
                    other => return Err(format!("unknown quality {other}")),
                }
            }
            "--save" => options.save = Some(value()?.into()),
            "--sign-out" => options.sign_out = true,
            _ => return Err(format!("unknown option {arg}\n\n{HELP}")),
        }
    }
    Ok(options)
}

fn sign_in(api: &Api) -> Outcome<Account> {
    loop {
        let code = ask(api.login_code())?;
        show(&code)?;
        let mut last = None;
        loop {
            let step = ask(api.login_step(&code))?;
            if last.as_ref() == Some(&step) {
                continue;
            }
            match &step {
                LoginStep::Waiting => println!("Scan the code with the app."),
                LoginStep::Scanned { name, .. } => println!("Hello {name}. Confirm on the phone."),
                LoginStep::Done(account) => return Ok(account.clone()),
                LoginStep::Expired => break,
            }
            last = Some(step);
        }
        print!("The code expired or was turned down. Enter for a new one: ");
        confirm()?;
    }
}

fn show(code: &LoginCode) -> Result<(), String> {
    let picture = QrCode::new(code.content.as_bytes())
        .map_err(|error| error.to_string())?
        .render::<Dense1x2>()
        // Terminals are dark: what is printed is the light part.
        .dark_color(Dense1x2::Light)
        .light_color(Dense1x2::Dark)
        .build();
    println!("{picture}");
    Ok(())
}

fn nth<T>(items: &[T], number: usize) -> Option<&T> {
    items.get(number.checked_sub(1)?)
}

fn list_line(number: usize, list: &PlaylistSummary) -> String {
    let private = if list.private { ", private" } else { "" };
    let count = list
        .song_count
        .map_or("?".to_owned(), |count| count.to_string());
    format!(
        "{number:3}  {} ({:?}, {count} songs{private})",
        list.title, list.kind
    )
}

fn song_line(number: usize, song: &Song) -> String {
    let artists: Vec<&str> = song.artists.iter().map(|artist| &*artist.name).collect();
    let seconds = song.duration.as_secs();
    let mut line = format!(
        "{number:3}  {} - {}  {}:{:02}",
        song.title,
        artists.join(" / "),
        seconds / 60,
        seconds % 60
    );
    if let Some(tag) = song.access.tag {
        line.push_str(&format!("  [{tag:?}]"));
    }
    if let Playability::Blocked(why) = song.access.play {
        line.push_str(&format!("  ({why:?})"));
    }
    line
}

/// The address itself works for anybody who has it, so only its host is shown.
fn media_line(media: &Media) -> String {
    let host = media.url.split('/').nth(2).unwrap_or_default();
    let mut line = format!(
        "{host}  {:?} {:?}  {} kbps  {} bytes",
        media.quality,
        media.container,
        media.bitrate / 1000,
        media.size
    );
    if let Some(trial) = media.trial {
        line.push_str(&format!("  excerpt {:?} to {:?}", trial.start, trial.end));
    }
    line
}
