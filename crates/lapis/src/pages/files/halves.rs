//! The music of this machine and the downloads: one page whose title leads
//! from one to the other.

use std::sync::Arc;
use std::time::Instant;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, IntoElement, Render,
    SharedString, Task, Window, div, prelude::*, px,
};
use lapis_ui::format::thousands;
use lapis_ui::{
    ActiveTheme, ComponentMeta, ComponentUse, CoverArt, Icon, IconName, InputState, ListGuide,
    ListHeader, PageFrame, PageScroll, Toast, component_meta, metrics, toast,
};

use super::downloads::Downloads;
use super::drop::{DropZone, Offer};
use super::local::Local;
use super::shelf::shelf;
use crate::pages::listing::headline;
use crate::shell::navigator::{self, Headline, Page};
use crate::shell::route::Route;
use crate::song_list::{Entry, count_found};
use crate::text::{common, files, files_downloads, files_local};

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

/// One half as it is drawn, to be put together with what is around it.
pub struct View {
    pub header: ListHeader,
    pub body: AnyElement,
    pub guide: Option<ListGuide>,
    pub above: Vec<AnyElement>,
}

/// The words are to be looked for in the other half.
struct Cross(SharedString);

/// Says how many songs of the other half have the words that are looked for,
/// and leads to them.
pub struct Elsewhere {
    /// What the other half is called.
    name: &'static str,
    words: SharedString,
    count: usize,
    counting: Task<()>,
}

impl EventEmitter<Cross> for Elsewhere {}

impl Elsewhere {
    pub fn new(name: &'static str) -> Self {
        Self {
            name,
            words: SharedString::default(),
            count: 0,
            counting: Task::ready(()),
        }
    }

    pub fn look(&mut self, words: SharedString, songs: Arc<[Entry]>, cx: &mut Context<Self>) {
        self.count = 0;
        self.words = words.clone();
        cx.notify();
        if words.trim().is_empty() {
            self.counting = Task::ready(());
            return;
        }
        let work = cx.background_spawn(async move { count_found(&songs, &words) });
        self.counting = cx.spawn(async move |this, cx| {
            let found = work.await;
            let _ = this.update(cx, |this, cx| {
                this.count = found;
                cx.notify();
            });
        });
    }
}

impl Render for Elsewhere {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.count == 0 {
            return div();
        }
        let theme = cx.theme();
        let ink = theme.text_secondary;
        let (hover, pressed, text) = (theme.hover, theme.pressed, theme.text);
        let icon = |icon| Icon::new(icon).size(px(14.)).color(ink);
        let button = div()
            .id("found-elsewhere")
            .h(px(30.))
            .pl(px(12.))
            .pr(px(8.))
            .flex()
            .items_center()
            .gap(px(7.))
            .rounded(px(15.))
            .bg(hover)
            .text_size(theme.text_small)
            .text_color(ink)
            .cursor_pointer()
            .hover(move |style| style.bg(pressed).text_color(text))
            .on_click(cx.listener(|this, _, _, cx| cx.emit(Cross(this.words.clone()))))
            .child(icon(IconName::Search))
            .child(files::found_elsewhere(self.name, thousands(self.count)))
            .child(icon(IconName::ChevronRight));
        div()
            .px(px(metrics::GUTTER))
            .pb(px(6.))
            .flex()
            .child(button)
    }
}

impl HalvesPage {
    pub fn new(half: Half, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let scroll = PageScroll::new();
        let local = cx.new(|cx| Local::new(scroll.clone(), window, cx));
        let downloads = cx.new(|cx| Downloads::new(scroll.clone(), window, cx));
        cx.observe(&local, |_, _, cx| cx.notify()).detach();
        cx.observe(&downloads, |_, _, cx| cx.notify()).detach();
        let elsewhere = local.read(cx).elsewhere.clone();
        cx.subscribe_in(&elsewhere, window, |this, _, Cross(words), window, cx| {
            let find = this.downloads.read(cx).find.clone();
            cross(Route::Downloads, &find, words, window, cx);
        })
        .detach();
        let elsewhere = downloads.read(cx).elsewhere.clone();
        cx.subscribe_in(&elsewhere, window, |this, _, Cross(words), window, cx| {
            let find = this.local.read(cx).find.clone();
            cross(Route::Local, &find, words, window, cx);
        })
        .detach();
        let drop = cx.new(|_| DropZone::new(offer, dropped));
        cx.observe(&drop, |_, _, cx| cx.notify()).detach();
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
}

fn cross(
    route: Route,
    find: &Entity<InputState>,
    words: &SharedString,
    window: &mut Window,
    cx: &mut App,
) {
    find.update(cx, |find, cx| find.set_value(words.clone(), window, cx));
    navigator::go(route, cx);
}

fn offer(dragged: &super::drop::Dragged) -> Offer {
    if dragged.iter().any(|(_, is_folder)| *is_folder) {
        let title = match dragged.len() {
            1 => files_local::drop_folder(),
            _ => files_local::drop_folders(),
        };
        Offer {
            icon: IconName::FolderPlus,
            title: title.into(),
            text: files_local::drop_text().into(),
        }
    } else {
        Offer {
            icon: IconName::Folder,
            title: files_local::only_folders().into(),
            text: files_local::only_folders_text().into(),
        }
    }
}

fn dropped(dragged: super::drop::Dragged, cx: &mut App) {
    let folders: Vec<_> = (dragged.into_iter())
        .filter_map(|(path, is_folder)| is_folder.then_some(path))
        .collect();
    if folders.is_empty() {
        return toast(
            cx,
            Toast::new(files_local::only_folders()).icon(IconName::Folder),
        );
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
        let this = this.read(cx);
        let (title, sign, list) = match this.half {
            Half::Local => (
                common::local_music(),
                IconName::HardDrive,
                &this.local.read(cx).list,
            ),
            Half::Downloads => (
                files_downloads::title(),
                IconName::Download,
                this.downloads.read(cx).list(),
            ),
        };
        Some(headline(
            title,
            CoverArt::Sign(sign),
            Some(list.clone()),
            cx,
        ))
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

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use gpui::TestAppContext;
    use lapis_model::AlbumId;

    use super::*;
    use crate::made_up;

    fn shown(cx: &App) -> Entity<HalvesPage> {
        let page = navigator::installed(cx).map(|it| it.read(cx).current().view.clone());
        let page = page.and_then(|page| page.downcast().ok());
        page.expect("one of these is shown")
    }

    #[gpui::test]
    fn words_go_along_on_the_page_one_came_back_to(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let cx = cx.add_empty_window();
        let navigator = cx.update(|window, cx| navigator::install(Route::Local, window, cx));
        let first = cx.update(|_, cx| shown(cx));
        for route in [Route::Album(AlbumId(1)), Route::Local] {
            cx.update(|_, cx| navigator::go(route, cx));
        }
        let later = cx.update(|_, cx| shown(cx));
        assert_ne!(first, later);
        for _ in 0..2 {
            navigator.update(cx, |navigator, cx| navigator.go_back(cx));
        }
        let local = first.read_with(cx, |page, _| page.local.clone());
        let elsewhere = local.read_with(cx, |local, _| local.elsewhere.clone());
        elsewhere.update(cx, |_, cx| cx.emit(Cross("rain".into())));

        let words = |page: &Entity<HalvesPage>, cx: &App| {
            page.read(cx).downloads.read(cx).find.read(cx).value()
        };
        cx.update(|_, cx| {
            assert_eq!(shown(cx), first);
            assert_eq!((&*words(&first, cx), &*words(&later, cx)), ("rain", ""));
        });
    }
}
