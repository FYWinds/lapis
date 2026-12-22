//! The music of this machine and the downloads: one page whose title leads
//! from one to the other.

use std::rc::Rc;
use std::time::Instant;

use gpui::{
    App, AppContext as _, Context, Entity, Global, IntoElement, Render, SharedString, WeakEntity,
    Window, prelude::*,
};
use lapis_ui::{
    ComponentMeta, ComponentUse, CoverArt, IconName, PageFrame, PageScroll, Toast, component_meta,
    toast,
};

use super::downloads::Downloads;
use super::drop::{DropZone, Offer};
use super::groups::{DOWNLOADS, LOCAL};
use super::local::Local;
use super::shelf::shelf;
use crate::navigator::{self, Headline, Page};
use crate::route::Route;

static META: ComponentMeta = component_meta!("FilesPage");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Half {
    Local,
    Downloads,
}

impl Half {
    fn of(route: Route) -> Option<Self> {
        match route {
            Route::Local => Some(Self::Local),
            Route::Downloads => Some(Self::Downloads),
            _ => None,
        }
    }
}

pub struct HalvesPage {
    half: Half,
    local: Entity<Local>,
    downloads: Entity<Downloads>,
    drop: Entity<DropZone>,
    moved: Option<Instant>,
    scroll: PageScroll,
}

/// Goes to the other half and looks for the same words there.
pub fn cross(route: Route, words: SharedString, cx: &mut App) {
    let last = cx.default_global::<LastPage>().0.clone();
    navigator::go(route, cx);
    navigator::in_window(cx, move |window, cx| {
        let Some(page) = last.and_then(|page| page.upgrade()) else {
            return;
        };
        let find = page.read(cx).find(route, cx);
        find.update(cx, |find, cx| find.set_value(words, window, cx));
    });
}

/// The page that was opened last, for words that are taken along.
#[derive(Default)]
struct LastPage(Option<WeakEntity<HalvesPage>>);

impl Global for LastPage {}

impl HalvesPage {
    pub fn new(half: Half, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let scroll = PageScroll::new();
        let local = cx.new(|cx| Local::new(scroll.clone(), window, cx));
        let downloads = cx.new(|cx| Downloads::new(scroll.clone(), window, cx));
        cx.observe(&local, |_, _, cx| cx.notify()).detach();
        cx.observe(&downloads, |_, _, cx| cx.notify()).detach();
        let drop = cx.new(|_| DropZone::new(offer, dropped));
        cx.observe(&drop, |_, _, cx| cx.notify()).detach();
        cx.default_global::<LastPage>().0 = Some(cx.entity().downgrade());
        let this = Self {
            half,
            local,
            downloads,
            drop,
            moved: None,
            scroll,
        };
        this.show_half(cx);
        this
    }

    fn show_half(&self, cx: &mut Context<Self>) {
        let is_local = self.half == Half::Local;
        self.local
            .update(cx, |local, cx| local.set_shown(is_local, cx));
        self.downloads
            .update(cx, |downloads, cx| downloads.set_shown(!is_local, cx));
    }

    fn find(&self, route: Route, cx: &App) -> Entity<lapis_ui::InputState> {
        match route {
            Route::Downloads => self.downloads.read(cx).find.clone(),
            _ => self.local.read(cx).find.clone(),
        }
    }
}

fn offer(dragged: &super::drop::Dragged) -> Offer {
    if dragged.iter().any(|(_, is_folder)| *is_folder) {
        let title = match dragged.len() {
            1 => "松手，添加这个文件夹",
            _ => "松手，添加这些文件夹",
        };
        Offer {
            icon: IconName::FolderPlus,
            title: title.into(),
            text: "文件留在原来的地方".into(),
        }
    } else {
        Offer {
            icon: IconName::Folder,
            title: "只能放文件夹".into(),
            text: "把放歌的文件夹拖进来，里面的歌会出现在这里".into(),
        }
    }
}

fn dropped(dragged: super::drop::Dragged, cx: &mut App) {
    let folders: Vec<_> = (dragged.into_iter())
        .filter_map(|(path, is_folder)| is_folder.then_some(path))
        .collect();
    if folders.is_empty() {
        return toast(cx, Toast::new("只能放文件夹").icon(IconName::Folder));
    }
    shelf(cx).update(cx, |shelf, cx| {
        for folder in folders {
            shelf.add_folder(folder, cx);
        }
    });
}

impl Page for HalvesPage {
    fn scroll(&self) -> &PageScroll {
        &self.scroll
    }

    fn headline(this: &Entity<Self>, _: &mut Window, cx: &mut App) -> Option<Headline> {
        let page = this.clone();
        let (half, local, downloads) = {
            let this = this.read(cx);
            (this.half, this.local.clone(), this.downloads.clone())
        };
        let playing = match half {
            Half::Local => local.read(cx).is_playing(cx),
            Half::Downloads => downloads.read(cx).is_playing(cx),
        };
        let title = match half {
            Half::Local => LOCAL,
            Half::Downloads => DOWNLOADS,
        };
        Some(Headline {
            title: title.into(),
            cover: CoverArt::Sign(match half {
                Half::Local => IconName::HardDrive,
                Half::Downloads => IconName::Download,
            }),
            playing,
            play: Some(Rc::new(move |_, cx| {
                page.update(cx, |page, cx| match page.half {
                    Half::Local => page.local.update(cx, |local, cx| local.play_all(cx)),
                    Half::Downloads => {
                        page.downloads.update(cx, |it, cx| it.play_all(cx));
                    }
                });
            })),
        })
    }

    fn show_playing(this: &Entity<Self>, cx: &mut App) {
        this.update(cx, |this, cx| match this.half {
            Half::Local => this.local.update(cx, |local, cx| local.show_playing(cx)),
            Half::Downloads => this.downloads.update(cx, |it, cx| it.show_playing(cx)),
        });
    }

    fn turn_to(this: &Entity<Self>, route: Route, cx: &mut App) -> bool {
        let Some(half) = Half::of(route) else {
            return false;
        };
        this.update(cx, |this, cx| {
            this.half = half;
            this.moved = Some(Instant::now());
            // The titles are what one clicked on, so they are in sight.
            this.show_half(cx);
            this.scroll.to_top();
            cx.notify();
        });
        true
    }
}

impl Render for HalvesPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let moved = self.moved;
        let half = match self.half {
            Half::Local => (self.local).update(cx, |local, cx| local.view(moved, window, cx)),
            Half::Downloads => {
                (self.downloads).update(cx, |downloads, cx| downloads.view(moved, window, cx))
            }
        };
        let mut frame = PageFrame::new("files", &self.scroll)
            .child(half.header)
            .child(half.body);
        if let Some(guide) = half.guide {
            frame = frame.guide(guide);
        }
        for floating in half.above {
            frame = frame.above(floating);
        }
        if self.half == Half::Local {
            frame = frame.above(DropZone::layer(&self.drop, window, cx));
        }
        ComponentUse::new(&META).tag(frame)
    }
}
