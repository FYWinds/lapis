//! The cloud drive: the user's own files, kept by the service.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement, Render, Task, Window, div,
    prelude::*, px,
};
use lapis_files::UploadFailureKind;
use lapis_model::{
    CloudFile, CloudFiles, CloudSpace, Cursor, ErrorKind, Load, Origin, Page as Piece, Phase,
    Scene, SongId, Track,
};
use lapis_player::queue::Source;
use lapis_store::{CacheKey, Profile};
use lapis_ui::format::{length, size, thousands};
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, ComponentMeta, ComponentUse, CoverArt, FindField, IconName,
    InputState, ListHeader, MenuTrigger as _, Message, PageFrame, PageScroll, Spinner, Tabs, Toast,
    ToastTone, TrackColumn, component_meta, metrics, toast,
};

use super::drop::{Dragged, DropZone, Offer};
use super::list::CLOUD;
use super::rows::{CloudKind, FindCloud, cloud_format, download_cloud};
use super::transfers::{Transfers, UploadCarrier, uploads};
use super::{Meter, PlaceButton, choose_paths, name_of};
use crate::app::network::Back;
use crate::app::outside::Wanted;
use crate::data::asked::or_kept;
use crate::dialogs::{self, Question};
use crate::pages::common::{come, failure};
use crate::pages::listing::{headline, pick_button, play_button, shuffle_button};
use crate::pages::pieces::{renewal_failed, rest_failed};
use crate::playing::playback::Turned;
use crate::services::services;
use crate::shell::account;
use crate::shell::navigator::{self, Headline, Page};
use crate::shell::route::Route;
use crate::song_list::{
    BatchAct, Entry, File, ListSpec, Moves, SongList, Sorting, TakingOut, TakingOutRun,
};
use crate::text::{common, files, files_cloud};
use crate::things::song_actions::Pick;
use crate::{login, words};

static META: ComponentMeta = component_meta!("CloudPage");

/// So many of the latest are kept for the next time: as many as come at once.
const KEPT: usize = 200;

/// Below this the drive counts as full, and as nearly full.
const NOTHING: u64 = 5 * 1024 * 1024;
const LITTLE: u64 = 2 * 1024 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    All,
    Unmatched,
}

type Known = Rc<RefCell<HashMap<SongId, Arc<CloudFile>>>>;

pub struct CloudPage {
    /// The latest first.
    files: Load<Vec<Arc<CloudFile>>>,
    /// They are the first ones from last time, and there may be others by now.
    is_old: bool,
    known: Known,
    space: Option<CloudSpace>,
    /// How many there are, before all of them were asked for.
    total: Option<usize>,
    next: Option<Cursor>,
    /// What was asked for last, the first of them or those after that.
    piece: Load<()>,
    asking: Task<()>,
    all: Entity<SongList>,
    unmatched: Entity<SongList>,
    transfers: Entity<Transfers>,
    /// The uploads that were heard of when they were done.
    finished: usize,
    /// The service said that there is no room.
    is_full: bool,
    following: Option<Task<()>>,
    tab: Tab,
    turned: Option<Instant>,
    find: Entity<InputState>,
    drop: Entity<DropZone>,
    shows_playing: bool,
    scroll: PageScroll,
}

pub fn source() -> Source {
    Source {
        origin: Origin::Cloud,
        name: common::cloud().into(),
        scene: Scene::Elsewhere,
    }
}

fn entry(file: &CloudFile) -> Entry {
    let format = cloud_format(&file.name);
    let rank = format
        .bytes()
        .take(3)
        .fold(0, |rank, byte| rank << 8 | u32::from(byte));
    Entry {
        song: Some(Arc::new(file.song.clone())),
        at: file.added_at,
        file: Some(File {
            size: file.size,
            format: format.into(),
            rank,
        }),
        ..Entry::new(Track::Song(file.song.id))
    }
}

fn spec(tab: Tab, known: &Known, page: gpui::WeakEntity<CloudPage>) -> ListSpec {
    let mut spec = ListSpec::new(source());
    let files = known.clone();
    let find: FindCloud = Rc::new(move |id, _| files.borrow().get(&id).cloned());
    spec.kind = Some(Rc::new(CloudKind {
        source: source(),
        find,
        unmatched: tab == Tab::Unmatched,
    }));
    spec.labels = vec![CLOUD.label()];
    spec.columns = match tab {
        Tab::All => CLOUD.columns(),
        Tab::Unmatched => Rc::new(|width, _| {
            use TrackColumn::*;
            let mut columns = vec![Index, Cover, Title];
            if width >= px(560.) {
                columns.push(Added);
            }
            columns.extend([Size, Format, Duration]);
            columns
        }),
    };
    spec.batch = vec![
        BatchAct::Play,
        BatchAct::Next,
        BatchAct::Keep,
        BatchAct::Own {
            id: "download",
            icon: IconName::Download,
            label: common::download(),
            run: {
                let known = known.clone();
                Rc::new(move |picks, cx| {
                    download_cloud(&files_of(&picks, &known), cx);
                })
            },
        },
    ];
    spec.near_end = Some({
        let page = page.clone();
        Rc::new(move |cx| {
            let _ = page.update(cx, |page, cx| page.go_on(cx));
        })
    });
    spec.taking_out = Some(TakingOut {
        icon: IconName::Trash,
        label: files_cloud::delete(),
        short: common::delete(),
        run: {
            let known = known.clone();
            TakingOutRun::Asks(Rc::new(move |picks: Vec<Pick>, cx| {
                ask_to_delete(files_of(&picks, &known), page.clone(), cx);
            }))
        },
    });
    spec
}

fn files_of(picks: &[Pick], known: &Known) -> Vec<Arc<CloudFile>> {
    let known = known.borrow();
    let ids = picks.iter().filter_map(|pick| match pick.track {
        Track::Song(id) => Some(id),
        _ => None,
    });
    ids.filter_map(|id| known.get(&id).cloned()).collect()
}

fn ask_to_delete(files: Vec<Arc<CloudFile>>, page: gpui::WeakEntity<CloudPage>, cx: &mut App) {
    let title = match &*files {
        [] => return,
        [one] => files_cloud::ask_delete_one(&one.song.title),
        many => files_cloud::ask_delete(thousands(many.len())),
    };
    let bytes = files.iter().map(|file| file.size).sum();
    let text = files_cloud::ask_delete_text(size(bytes));
    dialogs::ask(
        Question {
            title: title.into(),
            text: text.into(),
            yes: common::delete().into(),
            is_danger: true,
            then: Rc::new(move |cx| {
                let _ = page.update(cx, |page, cx| page.delete(&files, cx));
            }),
        },
        cx,
    );
}

impl CloudPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let scroll = PageScroll::new();
        let known = Known::default();
        let this = cx.entity().downgrade();
        let mut list = |tab| {
            let spec = spec(tab, &known, this.clone());
            let list = cx.new(|cx| SongList::new(Arc::new([]), spec, scroll.clone(), cx));
            cx.observe(&list, |this: &mut Self, _, cx| {
                this.finish(cx);
                cx.notify();
            })
            .detach();
            list
        };
        let (all, unmatched) = (list(Tab::All), list(Tab::Unmatched));
        unmatched.update(cx, |list, cx| list.set_shown(false, cx));
        let make_room = {
            let this = this.clone();
            Rc::new(move |cx: &mut App| {
                let _ = this.update(cx, |this, cx| this.largest(cx));
            })
        };
        let transfers = cx.new(|cx| Transfers::new(UploadCarrier { make_room }, cx));
        cx.observe(&transfers, |_, _, cx| cx.notify()).detach();
        let (playback, network, library) = {
            let services = services(cx);
            (
                services.playback.clone(),
                services.network.clone(),
                services.library.clone(),
            )
        };
        cx.subscribe(&playback, |_, _, _: &Turned, cx| cx.notify())
            .detach();
        cx.observe(&library, |this, _, cx| {
            this.follow_uploads(cx);
            cx.notify();
        })
        .detach();
        cx.observe(&network, |this, _, cx| {
            this.transfers.update(cx, |it, cx| it.renew(cx));
            cx.notify();
        })
        .detach();
        cx.subscribe(&network, |this, _, _: &Back, cx| {
            let error = this.files.error();
            if error.is_some_and(|error| error.kind == ErrorKind::Offline) {
                this.load(cx);
            }
        })
        .detach();
        let find = cx.new(|cx| InputState::new(window, cx).placeholder(files_cloud::find()));
        cx.observe(&find, |this, find, cx| {
            let words = find.read(cx).value();
            for list in [&this.all, &this.unmatched] {
                list.update(cx, |list, cx| list.look_for(words.clone(), cx));
            }
            cx.notify();
        })
        .detach();
        let drop = {
            let this = this.clone();
            cx.new(|_| {
                DropZone::new(offer, move |dragged, cx| {
                    let _ = this.update(cx, |this, cx| this.dropped(dragged, cx));
                })
            })
        };
        cx.observe(&drop, |_, _, cx| cx.notify()).detach();
        let mut this = Self {
            files: Load::default(),
            is_old: false,
            known,
            space: None,
            total: None,
            next: None,
            piece: Load::default(),
            asking: Task::ready(()),
            all,
            unmatched,
            transfers,
            finished: uploads(cx).map_or(0, |state| state.finished.len()),
            is_full: false,
            following: None,
            tab: Tab::All,
            turned: None,
            find,
            drop,
            shows_playing: false,
            scroll,
        };
        this.follow_uploads(cx);
        if account::is_signed_in(cx) {
            this.load(cx);
        }
        this
    }

    // What is in the drive.

    fn load(&mut self, cx: &mut Context<Self>) {
        self.files.begin();
        self.next = None;
        self.ask(None, cx);
        cx.notify();
    }

    fn ask(&mut self, from: Option<Cursor>, cx: &mut Context<Self>) {
        self.piece.begin();
        let is_first = from.is_none();
        let answer = services(cx).ask(|it| it.cloud_files(from));
        // Somebody else may be signed in when the answer is there.
        let profile = services(cx).engine.profile();
        let kept = (is_first && self.files.value().is_none())
            .then(|| profile.cached(CacheKey::cloud_files()));
        self.asking = cx.spawn(async move |this, cx| {
            let answer = or_kept(kept, answer, |kept| {
                let _ = this.update(cx, |this, cx| this.show_kept(kept.value, cx));
            });
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                match answer {
                    Ok(answer) => {
                        this.piece = Load::ready(());
                        this.loaded(answer, is_first, cx);
                        if is_first {
                            this.keep(&profile);
                        }
                    }
                    Err(error) => {
                        if is_first {
                            this.files.finish(Err(error.clone()));
                        }
                        this.piece.finish(Err(error));
                    }
                }
                cx.notify();
            });
        });
    }

    fn show_kept(&mut self, kept: CloudFiles, cx: &mut Context<Self>) {
        if kept.page.items.is_empty() {
            // The page would say that the drive is empty.
            return;
        }
        self.is_old = true;
        self.space = Some(kept.space);
        self.total = kept.page.total.map(|total| total as usize);
        let files = kept.page.items.into_iter().map(Arc::new).collect();
        self.show(files, Moves::Jump, cx);
    }

    /// Writes down the first of them as they are by now.
    fn keep(&self, profile: &Profile) {
        let (Some(files), Some(space)) = (self.files.value(), self.space) else {
            return;
        };
        let items = files.iter().take(KEPT).map(|file| (**file).clone());
        let page = Piece {
            items: items.collect(),
            total: self.total.map(|total| total as u32),
            // It would lead nowhere the next time.
            next: None,
        };
        // It is written whether or not anybody waits.
        drop(profile.cache(CacheKey::cloud_files(), CloudFiles { page, space }));
    }

    fn loaded(&mut self, answer: CloudFiles, is_first: bool, cx: &mut Context<Self>) {
        self.is_old = false;
        let new = answer.page.items.into_iter().map(Arc::new);
        let mut files = match self.files.value_mut() {
            Some(files) if !is_first => std::mem::take(files),
            _ => Vec::new(),
        };
        // One that was uploaded meanwhile moved the rest along.
        let mut there: HashSet<SongId> = files.iter().map(|file| file.song.id).collect();
        files.extend(new.filter(|file| there.insert(file.song.id)));
        self.space = Some(answer.space);
        self.total = answer.page.total.map(|total| total as usize);
        self.next = answer.page.next;
        self.show(files, Moves::Jump, cx);
        if std::mem::take(&mut self.shows_playing) {
            self.all.read(cx).show_playing(cx);
        }
        self.finish(cx);
    }

    fn show(&mut self, files: Vec<Arc<CloudFile>>, moves: Moves, cx: &mut Context<Self>) {
        let songs = services(cx).songs.clone();
        songs.update(cx, |songs, cx| {
            songs.add(files.iter().map(|file| file.song.clone()), cx);
        });
        let ids = files.iter().map(|file| (file.song.id, file.clone()));
        *self.known.borrow_mut() = ids.collect();
        let all: Arc<[Entry]> = files.iter().map(|file| entry(file)).collect();
        let unmatched = files.iter().filter(|file| !file.matched);
        let unmatched: Arc<[Entry]> = unmatched.map(|file| entry(file)).collect();
        self.all.update(cx, |list, cx| list.renew(all, moves, cx));
        self.unmatched
            .update(cx, |list, cx| list.renew(unmatched, moves, cx));
        match self.files.value_mut() {
            // How asking for the others goes is still to be told.
            Some(there) if self.is_old => *there = files,
            _ if self.is_old => self.files = Load::kept(files),
            _ => self.files = Load::ready(files),
        }
        cx.notify();
    }

    /// Asks for the next piece. After one that could not be had somebody has to
    /// [say so](Self::retry).
    fn go_on(&mut self, cx: &mut Context<Self>) {
        if self.piece.is_loading() || self.piece.error().is_some() {
            return;
        }
        if let Some(next) = self.next.clone() {
            self.ask(Some(next), cx);
            cx.notify();
        }
    }

    fn retry(&mut self, cx: &mut Context<Self>) {
        if self.is_old {
            return self.load(cx);
        }
        self.piece = Load::ready(());
        self.go_on(cx);
    }

    /// Asks for all of them when the rows are to be in an order that depends on
    /// that.
    fn finish(&mut self, cx: &mut Context<Self>) {
        if self.next.is_some() && self.needs_all(cx) {
            self.go_on(cx);
        }
    }

    fn is_whole(&self) -> bool {
        !self.is_old && self.next.is_none() && !self.piece.is_loading()
    }

    fn needs_all(&self, cx: &App) -> bool {
        self.tab == Tab::Unmatched || self.list().read(cx).is_arranged()
    }

    fn delete(&mut self, files: &[Arc<CloudFile>], cx: &mut Context<Self>) {
        let ids: Vec<SongId> = files.iter().map(|file| file.song.id).collect();
        let title = files.first().map(|file| file.song.title.clone());
        let answer = services(cx).ask(|it| it.delete_cloud_files(ids.clone()));
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| match answer {
                Ok(stays) => this.deleted(ids, &stays, title.as_deref(), cx),
                Err(error) => toast(cx, words::failed(files_cloud::not_deleted(), &error)),
            });
        })
        .detach();
    }

    fn deleted(
        &mut self,
        ids: Vec<SongId>,
        stays: &[SongId],
        title: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let gone: HashSet<SongId> = (ids.into_iter()).filter(|id| !stays.contains(id)).collect();
        if let Some(files) = self.files.value() {
            let (gone_files, files): (Vec<_>, Vec<_>) =
                (files.iter().cloned()).partition(|file| gone.contains(&file.song.id));
            let bytes: u64 = gone_files.iter().map(|file| file.size).sum();
            if let Some(space) = &mut self.space {
                space.used = space.used.saturating_sub(bytes);
            }
            if let Some(total) = &mut self.total {
                *total = total.saturating_sub(gone_files.len());
            }
            self.show(files, Moves::Slide, cx);
            self.keep(&services(cx).engine.profile());
        }
        let said = match (gone.len(), title) {
            (0, _) => None,
            (1, Some(title)) => Some(files_cloud::deleted_one(title)),
            (count, _) => Some(files_cloud::deleted(thousands(count))),
        };
        let left = (!stays.is_empty()).then(|| files_cloud::some_stay(thousands(stays.len())));
        toast(
            cx,
            match (said, left) {
                (Some(said), Some(left)) => {
                    Toast::new(said).description(left).tone(ToastTone::Error)
                }
                (None, Some(left)) => Toast::new(left).tone(ToastTone::Error),
                (Some(said), None) => Toast::new(said).icon(IconName::Trash),
                (None, None) => return,
            },
        );
        // What waits for room can go on.
        services(cx)
            .engine
            .uploads(|uploads| uploads.drive_changed());
    }

    // Uploads.

    fn follow_uploads(&mut self, cx: &mut Context<Self>) {
        if self.following.is_some() {
            return;
        }
        let Some(mut watch) = services(cx).engine.watch_uploads() else {
            return;
        };
        self.following = Some(cx.spawn(async move |this, cx| {
            while watch.changed().await && this.update(cx, Self::uploads_changed).is_ok() {}
        }));
    }

    fn uploads_changed(&mut self, cx: &mut Context<Self>) {
        self.transfers.update(cx, |it, cx| it.renew(cx));
        let Some(state) = uploads(cx) else {
            return;
        };
        let stopped = state.stopped.as_ref().map(|failure| failure.kind);
        let is_full = stopped == Some(UploadFailureKind::DriveFull);
        if is_full && !self.is_full && self.room() > LITTLE {
            // Somebody else has put something in.
            self.load(cx);
        }
        self.is_full = is_full;
        let new = state.finished.get(self.finished..).unwrap_or_default();
        self.finished = state.finished.len();
        if new.is_empty() {
            return cx.notify();
        }
        let mut there: Vec<String> = Vec::new();
        let mut files = self.files.value().cloned().unwrap_or_default();
        for done in new {
            let id = done.file.song.id;
            let is_listed = files.iter().any(|file| file.song.id == id);
            if done.already {
                there.push(name_of(&done.path));
            } else if let Some(space) = &mut self.space {
                space.used += done.file.size;
            }
            if is_listed {
                continue;
            }
            files.insert(0, Arc::new(done.file.clone()));
            if let Some(total) = &mut self.total
                && !done.already
            {
                *total += 1;
            }
        }
        if self.files.value().is_some() {
            self.show(files, Moves::Slide, cx);
            self.keep(&services(cx).engine.profile());
        }
        match &*there {
            [] => {}
            [one] => toast(
                cx,
                Toast::new(files_cloud::already_there())
                    .description(one.clone())
                    .icon(IconName::Cloud),
            ),
            many => {
                let said = files_cloud::many_already_there(many.len());
                toast(cx, Toast::new(said).icon(IconName::Cloud));
            }
        }
    }

    fn room(&self) -> u64 {
        let left = |space: CloudSpace| space.capacity.saturating_sub(space.used);
        self.space.map_or(u64::MAX, left)
    }

    fn choose(&mut self, cx: &mut Context<Self>) {
        // Room may have been made elsewhere since last time.
        if !self.is_old && self.room() < NOTHING {
            let this = cx.entity().downgrade();
            let capacity = self.space.map_or(0, |space| space.capacity);
            return dialogs::ask(
                Question {
                    title: files_cloud::no_room().into(),
                    text: files_cloud::no_room_text(capacity_words(capacity)).into(),
                    yes: files::largest_first().into(),
                    is_danger: false,
                    then: Rc::new(move |cx| {
                        let _ = this.update(cx, |this, cx| this.largest(cx));
                    }),
                },
                cx,
            );
        }
        let this = cx.entity().downgrade();
        choose_paths(
            Wanted::Files,
            files_cloud::upload(),
            cx,
            move |paths, cx| {
                let _ = this.update(cx, |this, cx| this.send(paths, cx));
            },
        );
    }

    fn dropped(&mut self, dragged: Dragged, cx: &mut Context<Self>) {
        let files: Vec<PathBuf> = (dragged.into_iter())
            .filter_map(|(path, is_folder)| (!is_folder).then_some(path))
            .collect();
        if files.is_empty() {
            return toast(
                cx,
                Toast::new(files_cloud::no_folders()).icon(IconName::Folder),
            );
        }
        self.send(files, cx);
    }

    fn send(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let Some(answer) = services(cx).engine.uploads(|uploads| uploads.add(paths)) else {
            return login::open(cx);
        };
        cx.spawn(async move |_, cx| {
            let answer = answer.await;
            cx.update(|cx| match answer {
                Ok(added) if added.already > 0 => {
                    let said = files_cloud::already_uploading(added.already);
                    toast(cx, Toast::new(said).icon(IconName::CloudUpload));
                }
                Ok(_) => {}
                Err(error) => toast(cx, words::failed(files_cloud::not_uploaded(), &error)),
            });
        })
        .detach();
    }

    /// Everything from the largest on, to pick what can go.
    fn largest(&mut self, cx: &mut Context<Self>) {
        self.turn_to(Tab::All, cx);
        let largest = Sorting {
            by: TrackColumn::Size,
            from_end: true,
        };
        self.all.update(cx, |list, cx| {
            list.put_in_order(Some(largest), cx);
            list.start_picking(cx);
        });
        cx.notify();
    }

    // The page.

    fn list(&self) -> &Entity<SongList> {
        match self.tab {
            Tab::All => &self.all,
            Tab::Unmatched => &self.unmatched,
        }
    }

    fn turn_to(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.tab == tab {
            return;
        }
        self.tab = tab;
        self.turned = Some(Instant::now());
        for (list, its) in [(&self.all, Tab::All), (&self.unmatched, Tab::Unmatched)] {
            list.update(cx, |list, cx| list.set_shown(its == tab, cx));
        }
        self.finish(cx);
        cx.notify();
    }

    fn meter(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let space = self.space?;
        let left = self.room();
        let is_low = left < LITTLE;
        let big = match left {
            _ if left < NOTHING => files_cloud::full().to_owned(),
            _ if is_low => files_cloud::left(size(left)),
            _ if space.used == 0 => files_cloud::unused().to_owned(),
            _ => size(space.used),
        };
        let has_files = self.files.value().is_some_and(|files| !files.is_empty());
        let action = (is_low && has_files).then(|| {
            PlaceButton::new("largest", IconName::ArrowUpDown, files_cloud::make_room())
                .on_click(cx.listener(|this, _, _, cx| this.largest(cx)))
                .into_any_element()
        });
        let meter = Meter {
            big: big.into(),
            small: files_cloud::capacity(capacity_words(space.capacity)).into(),
            used: (space.used as f64 / space.capacity.max(1) as f64) as f32,
            other: 0.,
            low: is_low.then_some(true),
            action,
        };
        Some(meter.draw(window, cx).into_any_element())
    }

    fn header(&self, bare: bool, window: &Window, cx: &mut Context<Self>) -> ListHeader {
        let header = ListHeader::new("header", &self.scroll, common::cloud());
        if bare {
            return header;
        }
        let files = self.files.value();
        let mut header = match files {
            Some(files) => {
                let count = self.total.unwrap_or(files.len()).max(files.len());
                let header = header.fact(common::songs(thousands(count)));
                if files.is_empty() || !self.is_whole() {
                    header
                } else {
                    header.fact(length(self.all.read(cx).known().length))
                }
            }
            None => {
                let bar = lapis_ui::Skeleton::new().w(px(160.)).h(px(10.));
                header.line(bar.rounded_full())
            }
        };
        if let Some(meter) = self.meter(window, cx) {
            header = header.aside(meter);
        }
        let is_empty = files.is_none_or(Vec::is_empty);
        if files.is_some() && is_empty && self.transfers.read(cx).is_empty() {
            return header;
        }
        let list = Some(self.list());
        header
            .action(play_button(list, cx).disabled(is_empty))
            .action(shuffle_button(list, cx).disabled(is_empty))
            .action(
                Button::new("upload", files_cloud::upload())
                    .icon(IconName::CloudUpload)
                    .on_click(cx.listener(|this, _, _, cx| this.choose(cx))),
            )
            .action(
                pick_button(cx.listener(|this, _, _, cx| {
                    this.list().update(cx, SongList::toggle_picking);
                }))
                .disabled(is_empty),
            )
    }

    fn tabs(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let files = self.files.value().map_or(0, Vec::len);
        let count = self.total.unwrap_or(files).max(files);
        let unmatched = self.unmatched.read(cx).len();
        let mut row = Tabs::new("tabs", self.tab)
            .items([
                (Tab::All, common::all()),
                (Tab::Unmatched, files_cloud::unmatched()),
            ])
            .divider(true);
        if count > 0 {
            row = row.count(Tab::All, thousands(count));
        }
        // Before all of them are there nobody knows.
        if unmatched > 0 && self.is_whole() {
            row = row.count(Tab::Unmatched, thousands(unmatched));
        }
        let this = cx.entity();
        row.on_change(move |tab, _, cx| {
            this.update(cx, |this, cx| this.turn_to(tab, cx));
        })
        .tools(FindField::new("find", &self.find))
    }

    /// The rest is on its way, and the order may change with it.
    fn fetching(&self, cx: &App) -> Option<AnyElement> {
        if !self.piece.is_loading() || !self.needs_all(cx) {
            return None;
        }
        let there = self.files.value().map_or(0, Vec::len);
        let all = self.total.unwrap_or(there).max(there);
        let theme = cx.theme();
        Some(
            div()
                .px(px(metrics::GUTTER))
                .pb(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(theme.text_small)
                .text_color(theme.text_tertiary)
                .child(Spinner::new(px(13.), theme.text_tertiary))
                .child(files_cloud::fetching_rest(thousands(there), thousands(all)))
                .into_any_element(),
        )
    }

    fn content(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.files.value().is_none() {
            return CLOUD.pending(&self.scroll);
        }
        let failed = self.piece.error().map(|_| {
            let this = cx.entity();
            let retry = move |_: &mut Window, cx: &mut App| {
                this.update(cx, |this, cx| this.retry(cx));
            };
            if self.is_old {
                renewal_failed(retry)
            } else {
                rest_failed(retry)
            }
        });
        let list = self.list().clone();
        if !list.read(cx).is_empty() {
            return div()
                .children(self.fetching(cx))
                .child(list)
                .children(failed)
                .into_any_element();
        }
        if let Some(failed) = failed {
            return failed.into_any_element();
        }
        let message = match self.tab {
            Tab::Unmatched if !self.is_whole() => {
                return CLOUD.pending(&self.scroll);
            }
            Tab::Unmatched => Message::new(IconName::CircleCheck, files_cloud::unmatched_none())
                .text(files_cloud::unmatched_none_text()),
            Tab::All => Message::new(IconName::Cloud, files_cloud::uploads_come_here()),
        };
        message.into_any_element()
    }
}

fn capacity_words(bytes: u64) -> String {
    const GB: u64 = 1024 * 1024 * 1024;
    if bytes >= GB && bytes.is_multiple_of(GB) {
        format!("{} GB", bytes / GB)
    } else {
        size(bytes)
    }
}

fn offer(dragged: &Dragged) -> Offer {
    if dragged.iter().any(|(_, is_folder)| !is_folder) {
        Offer {
            icon: IconName::CloudUpload,
            title: files_cloud::drop().into(),
            text: files_cloud::drop_formats().into(),
        }
    } else {
        Offer {
            icon: IconName::Folder,
            title: files_cloud::only_songs().into(),
            text: files_cloud::only_songs_text().into(),
        }
    }
}

impl Page for CloudPage {
    fn scroll(&self) -> &PageScroll {
        &self.scroll
    }

    fn headline(this: &Entity<Self>, _: &mut Window, cx: &mut App) -> Option<Headline> {
        let list = this.read(cx).all.clone();
        let list = (!list.read(cx).is_empty()).then_some(list);
        let cover = CoverArt::Sign(IconName::Cloud);
        Some(headline(common::cloud(), cover, list, cx))
    }

    fn show_playing(this: &Entity<Self>, cx: &mut App) {
        this.update(cx, |this, cx| {
            this.turn_to(Tab::All, cx);
            if this.files.value().is_some() {
                this.all.read(cx).show_playing(cx);
            } else {
                this.shows_playing = true;
            }
        });
    }
}

impl Render for CloudPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = PageFrame::new("cloud", &self.scroll);
        if !account::is_signed_in(cx) {
            let message = Message::new(IconName::Cloud, files_cloud::signed_out())
                .text(files_cloud::signed_out_text())
                .action(
                    Button::new("sign-in", common::sign_in())
                        .icon(IconName::User)
                        .variant(ButtonVariant::Primary)
                        .on_click(|_, _, cx| login::open(cx)),
                );
            return ComponentUse::new(&META).tag(frame.child(message.page()));
        }
        if let Phase::Failed(error) = self.files.phase()
            && self.files.value().is_none()
        {
            let error = error.clone();
            let this = cx.entity().downgrade();
            let retry = move |_: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |this, cx| this.load(cx));
            };
            let message = if error.kind == ErrorKind::Offline {
                Message::new(IconName::WifiOff, common::no_network())
                    .text(files_cloud::offline_text())
                    .action(
                        Button::new("local", files_cloud::to_local())
                            .on_click(|_, _, cx| navigator::go(Route::Local, cx)),
                    )
                    .action(
                        Button::new("retry", common::retry())
                            .icon(IconName::RotateCw)
                            .on_click(move |_, window, cx| retry(window, cx)),
                    )
            } else {
                failure(&error, retry)
            };
            let frame = frame
                .child(self.header(true, window, cx))
                .child(message.below(px(96.)));
            return ComponentUse::new(&META).tag(frame);
        }
        let header = self.header(false, window, cx);
        let is_empty =
            self.files.value().is_some_and(Vec::is_empty) && self.transfers.read(cx).is_empty();
        let mut frame = frame.child(header);
        if is_empty {
            let message = Message::new(IconName::CloudUpload, files_cloud::empty())
                .text(files_cloud::empty_text())
                .action(
                    Button::new("choose", files_cloud::empty_choose())
                        .icon(IconName::Plus)
                        .variant(ButtonVariant::Primary)
                        .on_click(cx.listener(|this, _, _, cx| this.choose(cx))),
                );
            frame = frame.child(message.below(px(130.)));
        } else {
            let content = come(div().child(self.content(cx)), self.turned, window, cx);
            frame = frame
                .child(self.transfers.clone())
                .child(
                    div()
                        .px(px(metrics::GUTTER))
                        .pb(px(8.))
                        .child(self.tabs(cx)),
                )
                .child(content);
            let list = self.list().clone();
            if !list.read(cx).is_empty() {
                frame = frame.guide(list.read(cx).guide(cx));
            }
            for floating in SongList::above(&list, window, cx) {
                frame = frame.above(floating);
            }
        }
        let frame = frame.above(DropZone::layer(&self.drop, window, cx));
        ComponentUse::new(&META).tag(frame)
    }
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};
    use lapis_fixtures::{Scene, Traffic};

    use super::*;
    use crate::made_up;

    #[gpui::test]
    fn the_rest_is_not_given_up_when_it_fails(cx: &mut TestAppContext) {
        let world = made_up::start(cx);
        world.backend.set_traffic(Traffic::LongDrive);
        let window = cx.add_empty_window();
        let page = window.update(|window, cx| cx.new(|cx| CloudPage::new(window, cx)));
        let count = |page: &CloudPage| page.files.value().map_or(0, Vec::len);
        made_up::until(cx, "the first files", |cx| count(page.read(cx)) > 0);
        let first = page.read_with(cx, |page, _| count(page));

        world.backend.set_scene(Scene::Error);
        page.update(cx, CloudPage::go_on);
        made_up::until(cx, "the failure", |cx| {
            page.read(cx).piece.error().is_some()
        });
        // The list asks whenever it is drawn.
        page.update(cx, CloudPage::go_on);
        page.read_with(cx, |page, _| {
            assert!(!page.is_whole() && !page.piece.is_loading());
        });

        world.backend.set_scene(Scene::Usual);
        page.update(cx, CloudPage::retry);
        made_up::until(cx, "more of them", |cx| count(page.read(cx)) > first);
    }

    #[gpui::test]
    fn the_first_files_are_there_without_the_network(cx: &mut TestAppContext) {
        let world = made_up::start(cx);
        world.backend.set_traffic(Traffic::LongDrive);
        let window = cx.add_empty_window();
        let open = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| cx.new(|cx| CloudPage::new(window, cx)))
        };
        let first = open(window);
        made_up::until(window, "the first files", |cx| {
            first.read(cx).files.value().is_some()
        });
        let names = |page: &CloudPage| -> Vec<Arc<str>> {
            let files = page.files.value().into_iter().flatten();
            files.map(|file| file.name.clone()).collect()
        };
        let seen = first.read_with(window, |page, _| names(page));

        world.backend.set_scene(Scene::Offline);
        let second = open(window);
        made_up::until(window, "the failure", |cx| {
            second.read(cx).files.error().is_some()
        });
        second.read_with(window, |page, _| {
            assert_eq!(names(page), seen);
            assert!(page.space.is_some() && page.total > Some(seen.len()));
            // There are more, and nobody knows whether these are still there.
            assert!(page.is_old && !page.is_whole());
        });

        // What is deleted is gone the next time as well.
        world.backend.set_scene(Scene::Usual);
        let gone = second.read_with(window, |page, _| page.files.value().unwrap()[0].clone());
        second.update(window, |page, cx| {
            page.delete(std::slice::from_ref(&gone), cx)
        });
        made_up::until(window, "one less", |cx| {
            names(second.read(cx)).len() < seen.len()
        });
        second.read_with(window, |page, _| assert!(page.is_old && !page.is_whole()));
        world.backend.set_scene(Scene::Offline);
        let third = open(window);
        made_up::until(window, "the files", |cx| {
            third.read(cx).files.error().is_some()
        });
        third.read_with(window, |page, _| assert_eq!(names(page), seen[1..]));

        world.backend.set_scene(Scene::Usual);
        third.update(window, CloudPage::retry);
        made_up::until(window, "an answer", |cx| !third.read(cx).is_old);
    }
}
