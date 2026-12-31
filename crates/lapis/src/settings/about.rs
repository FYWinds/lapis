//! The app version, available updates, the licenses of third-party projects, and
//! starting over with the settings.

use std::ops::Range;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AvailableSpace, Context, Entity, FontWeight, Hsla, IntoElement, SharedString,
    Subscription, Task, WeakEntity, Window, canvas, div, point, prelude::*, px, size,
};
use gpui_base::{SelectableText, transition};
use lapis_find::Query;
use lapis_licenses::{Licenses, Part, Project};
use lapis_store::settings::{IS_PREVIEW, UpdateChannel};
use lapis_ui::format::{self, Calendar};
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, FindField, Ground, Grounded, Icon, IconName, InputState,
    Logo, focus, focus_ring, motion,
};

use super::item::{Field, Group, Item, setting};
use super::parts::{self, busy, button};
use super::{Shows, reset_all, turned};
use crate::app::outside;
use crate::app::updates::{Stage, updates};
use crate::engine::changes::Section;
use crate::engine::releases::{Package, Release, Trouble};
use crate::engine::setup::is_from_source;
use crate::onboarding;
use crate::seams;
use crate::search;
use crate::services::services;
use crate::text::{common, settings, settings_about as text};

/// The height of a project row.
const ROW: f32 = 44.;

/// The page that lists the third-party projects.
struct Page {
    licenses: Rc<Licenses>,
    /// Indices of the projects that match the search.
    shown: Rc<[usize]>,
    /// The expanded project and its license text.
    open: Option<(usize, SharedString)>,
}

pub struct Content {
    find: Entity<InputState>,
    is_on_page: bool,
    page: Option<Page>,
    reading: Task<()>,
    _watching: [Subscription; 2],
}

impl Content {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let find = cx.new(|cx| InputState::new(window, cx).placeholder(text::find_project()));
        Self {
            is_on_page: false,
            page: None,
            reading: Task::ready(()),
            _watching: [
                cx.observe(&updates(cx), |_, _, cx| cx.notify()),
                cx.observe(&find, |this, find, cx| {
                    if let Some(page) = &mut this.page
                        && let Some(query) = search::typed(find.read(cx))
                    {
                        page.search(&Query::new(&query));
                    }
                    cx.notify();
                }),
            ],
            find,
        }
    }

    fn open_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find
            .update(cx, |find, cx| find.set_value("", window, cx));
        self.is_on_page = true;
        self.page = None;
        turned(cx);
        let read = cx.background_spawn(async { lapis_licenses::read() });
        self.reading = cx.spawn(async move |this, cx| {
            let licenses = read.await;
            let _ = this.update(cx, |this, cx| {
                let shown = (0..licenses.projects.len()).collect();
                this.page = Some(Page {
                    licenses: Rc::new(licenses),
                    shown,
                    open: None,
                });
                cx.notify();
            });
        });
        cx.notify();
    }

    fn toggle(&mut self, project: usize, cx: &mut Context<Self>) {
        let Some(page) = &mut self.page else {
            return;
        };
        page.open = match &page.open {
            Some((open, _)) if *open == project => None,
            _ => Some((project, page.text(project))),
        };
        cx.notify();
    }

    fn licenses(&self, cx: &mut Context<Self>) -> Group {
        let head = div()
            .px(px(16.))
            .py(px(12.))
            .border_b_1()
            .border_color(cx.theme().divider)
            .child(FindField::new("license-find", &self.find));
        let query = self.find.read(cx).value();
        let this = cx.weak_entity();
        let list = self.page.as_ref().map(|page| List {
            licenses: page.licenses.clone(),
            shown: page.shown.clone(),
            open: page.open.clone(),
            this,
        });
        let item = Item::block("license-list", "", move |window, cx| {
            let theme = cx.theme();
            let said = |said: String| {
                div()
                    .py(px(40.))
                    .text_center()
                    .text_size(theme.text_small)
                    .text_color(theme.text_tertiary)
                    .child(said)
                    .into_any_element()
            };
            match list {
                None => div().h(px(120.)).into_any_element(),
                Some(list) if list.shown.is_empty() => said(settings::nothing_found(query.trim())),
                Some(list) => list.draw(window, cx),
            }
        });
        Group::new().head(head).item(item.flush().silent())
    }
}

impl Page {
    fn search(&mut self, query: &Query) {
        let projects = self.licenses.projects.iter().enumerate();
        let fits = |project: &Project| query.is_in([&*project.name, &*project.license]);
        self.shown = projects
            .filter(|(_, project)| fits(project))
            .map(|(index, _)| index)
            .collect();
        if let Some((open, _)) = &self.open
            && !self.shown.contains(open)
        {
            self.open = None;
        }
    }

    fn text(&self, project: usize) -> SharedString {
        let project = &self.licenses.projects[project];
        let text = self.licenses.text_of(project).unwrap_or_else(|| {
            let license = terms(&project.license);
            match project.address.as_deref() {
                Some(address) => text::no_license_text_source(license, address),
                None => text::no_license_text(license),
            }
        });
        text.into()
    }
}

/// Formats a license expression such as `MIT OR Apache-2.0` for display.
fn terms(license: &str) -> String {
    license
        .replace(" OR ", text::or())
        .replace(" AND ", text::and())
}

#[derive(Clone)]
struct List {
    licenses: Rc<Licenses>,
    shown: Rc<[usize]>,
    open: Option<(usize, SharedString)>,
    this: WeakEntity<Content>,
}

impl List {
    /// Draws the rows, with the license text below the expanded one.
    fn draw(self, window: &Window, cx: &App) -> AnyElement {
        let count = self.shown.len();
        let open = self.open.as_ref();
        let place = open.and_then(|(open, _)| self.shown.iter().position(|it| it == open));
        let split = place.map_or(count, |place| place + 1);
        let theme = cx.theme();
        let text = self.open.as_ref().filter(|_| place.is_some());
        let text = text.map(|(open, text)| {
            div()
                .px(px(16.))
                .pt(px(4.))
                .pb(px(18.))
                .line_height(gpui::relative(1.6))
                .text_size(theme.text_small)
                .text_color(theme.text_secondary)
                .child(SelectableText::new(("license-text", *open), text.clone()))
        });
        div()
            // Leaves as much space below the hover background of the last row as
            // there is at its sides.
            .pb(px(3.))
            .child(self.clone().rows(0..split, window))
            .children(text)
            .child(self.rows(split..count, window))
            .into_any_element()
    }

    /// Builds only the visible rows, because there are hundreds.
    fn rows(self, range: Range<usize>, window: &Window) -> impl IntoElement {
        let row_height = window.box_length(px(ROW));
        let height = row_height * range.len() as f32;
        let prepare =
            move |bounds: gpui::Bounds<gpui::Pixels>, window: &mut Window, cx: &mut App| {
                let seen = lapis_ui::seen(window, cx);
                let row = |y: gpui::Pixels| ((y - bounds.top()) / row_height).max(0.);
                let first = row(seen.top()).floor() as usize;
                let end = (row(seen.bottom()).ceil() as usize).min(range.len());
                let room = size(
                    AvailableSpace::Definite(bounds.size.width),
                    AvailableSpace::Definite(row_height),
                );
                let mouse = window.mouse_position();
                let pointed = bounds.contains(&mouse).then(|| row(mouse.y) as usize);
                (first..end)
                    .map(|at| {
                        // Next to the hover background a divider would look like
                        // its border.
                        let is_parted = pointed.is_none_or(|it| it != at && it + 1 != at);
                        let mut row = self.row(range.start + at, is_parted, window, cx);
                        row.layout_as_root(room, window, cx);
                        let top = bounds.top() + row_height * at as f32;
                        row.prepaint_at(point(bounds.left(), top), window, cx);
                        row
                    })
                    .collect::<Vec<_>>()
            };
        canvas(prepare, |_, rows, window, cx| {
            for mut row in rows {
                row.paint(window, cx);
            }
        })
        .w_full()
        .h(height)
    }

    fn row(&self, at: usize, is_parted: bool, window: &mut Window, cx: &mut App) -> AnyElement {
        let index = self.shown[at];
        let project = &self.licenses.projects[index];
        let is_open = self.open.as_ref().is_some_and(|(open, _)| *open == index);
        let turn = transition(
            gpui::ElementId::from(("license-turn", index)),
            if is_open { 0.5 } else { 0. },
            motion::fade(),
            window,
            cx,
        );
        let handle = focus::focus_of(&gpui::ElementId::from(("license-focus", index)), window, cx);
        let radius = cx.theme().radius_md;
        let ring = focus_ring(&handle, radius, window, cx);
        let theme = cx.theme();
        let part = match project.part {
            Part::Library => text::library(),
            Part::Icons => text::icons(),
            Part::Code => text::code(),
            Part::Dictionary => text::dictionary(),
        };
        let this = self.this.clone();
        let small = |width: f32, color: Hsla| {
            div()
                .flex_none()
                .w(px(width))
                .truncate()
                .text_size(theme.text_small)
                .text_color(color)
        };
        div()
            .id(("license", index))
            .w_full()
            .h(px(ROW))
            .px(px(16.))
            .flex()
            .items_center()
            .gap(px(12.))
            .ground(
                Ground::new(radius)
                    .beside(px(4.))
                    .hover(theme.hover)
                    .ring(ring),
            )
            .cursor_pointer()
            .track_focus(&handle.tab_stop(true))
            .key_context(focus::PRESSED)
            .on_click(move |_, _, cx| {
                let _ = this.update(cx, |this, cx| this.toggle(index, cx));
            })
            .when(at > 0 && is_parted, |row| {
                row.child(
                    div()
                        .absolute()
                        .top_0()
                        .left(px(16.))
                        .right(px(16.))
                        .h(px(1.))
                        .bg(theme.divider),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(SharedString::from(project.name.clone())),
            )
            .child(small(100., theme.text_tertiary).child(part))
            .child(small(140., theme.text_secondary).child(terms(&project.license)))
            .child(
                Icon::new(IconName::ChevronDown)
                    .size(px(14.))
                    .color(theme.text_tertiary)
                    .turn(turn),
            )
            .into_any_element()
    }
}

fn check(cx: &mut App) {
    updates(cx).update(cx, |updates, cx| updates.check(cx));
}

fn why(trouble: Trouble) -> &'static str {
    match trouble {
        Trouble::Offline => text::offline(),
        Trouble::TooOften => text::too_often(),
        Trouble::Server => text::bad_server(),
        Trouble::Damaged => text::damaged(),
        Trouble::DiskFull => text::disk_full(),
        Trouble::Disk => text::not_written(),
    }
}

/// The app version and the update status.
fn version(stage: &Stage, asked_at: Option<i64>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let ago = asked_at.map(|at| Calendar::now().ago(at));
    let ago = ago.unwrap_or_default();
    let said = |text: String, color: Hsla| {
        div()
            .flex_none()
            .text_size(theme.text_small)
            .text_color(color)
            .child(text)
            .into_any_element()
    };
    let again =
        |label: &'static str| button("check-updates", label, |_, cx| check(cx)).into_any_element();
    let quiet = theme.text_tertiary;
    let end = match stage {
        Stage::Unasked => vec![again(text::check())],
        Stage::Asking => vec![busy(text::checking(), cx).into_any_element()],
        Stage::Off => {
            let off = said(text::never_checked().into(), quiet);
            // The development panel can simulate a check.
            let check = cfg!(feature = "devtools").then(|| again(text::check()));
            [off].into_iter().chain(check).collect()
        }
        Stage::Nowhere => vec![
            said(text::no_releases().into(), quiet),
            again(text::check()),
        ],
        Stage::Newest => vec![said(text::newest(ago), quiet), again(text::check())],
        Stage::Failed(trouble) => vec![
            said(text::not_checked(ago, why(*trouble)), theme.danger),
            again(common::retry()),
        ],
        Stage::New(..) | Stage::Loading(..) | Stage::Ready(_) => Vec::new(),
    };
    let news = match stage {
        Stage::New(release, _) if release.package.is_none() => {
            let page = release.page.clone();
            let open = button("release-page", text::release_page(), move |_, cx| {
                outside::open_page(&page, cx);
            });
            let open = open.icon(IconName::ExternalLink);
            let hint = said(text::not_managed().into(), theme.text_secondary);
            let end = div().flex().items_center().gap(px(10.));
            let end = end.child(hint).child(open);
            Some((release, end.into_any_element(), None, None))
        }
        Stage::New(release, trouble) => {
            let label = if trouble.is_some() {
                common::retry()
            } else {
                text::load()
            };
            let load = Button::new("load-update", label)
                .small()
                .variant(ButtonVariant::Primary)
                .on_click(|_, _, cx| updates(cx).update(cx, |it, cx| it.load(cx)));
            let failed = trouble.map(|it| said(text::not_loaded(why(it)), theme.danger));
            let end = div().flex().items_center().gap(px(10.)).children(failed);
            let size = release.package.as_ref().map(Package::size);
            Some((release, end.child(load).into_any_element(), size, None))
        }
        Stage::Loading(release, progress) => {
            let part = progress.part();
            let percent = div()
                .flex_none()
                .font_features(format::tabular())
                .text_color(theme.text_secondary)
                .child(format!("{:.0}%", part * 100.));
            let size = Some(progress.size);
            Some((release, percent.into_any_element(), size, Some(part)))
        }
        Stage::Ready(release) => {
            let restart = Button::new("restart", text::restart())
                .small()
                .variant(ButtonVariant::Primary)
                .on_click(|_, _, cx| updates(cx).update(cx, |it, cx| it.restart(cx)));
            Some((release, restart.into_any_element(), None, None))
        }
        _ => None,
    };
    div()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(14.))
                .child(Logo::new(px(48.)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_size(theme.text_emphasis)
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("lapis"),
                        )
                        .child(
                            div()
                                .text_size(theme.text_small)
                                .text_color(quiet)
                                .child(format!(
                                    "{}　{}",
                                    if is_from_source() {
                                        text::from_source()
                                    } else {
                                        env!("CARGO_PKG_VERSION")
                                    },
                                    text::unofficial()
                                )),
                        ),
                )
                .children(end),
        )
        .children(news.map(|(release, end, size, part)| new_version(release, end, size, part, cx)))
        .into_any_element()
}

/// `size` is the download size in bytes, `part` the fraction loaded so far.
fn new_version(
    release: &Release,
    end: AnyElement,
    size: Option<u64>,
    part: Option<f32>,
    cx: &App,
) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let news = &release.news;
    let is_silent = news.sections.is_empty() && release.before.is_empty();
    let before = release.before.iter().map(|news| {
        div()
            .mt(px(14.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .text_size(theme.text_small)
                    .text_color(theme.text_tertiary)
                    .child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text)
                            .child(SharedString::from(news.version.clone())),
                    )
                    .child(SharedString::from(news.published_on.clone())),
            )
            .children(news.sections.iter().map(|it| section(it, cx)))
    });
    div()
        .mt(px(16.))
        .pt(px(14.))
        .border_t_1()
        .border_color(theme.divider)
        .child(
            div()
                .min_h(px(28.))
                .mb(px(6.))
                .flex()
                .items_center()
                .gap(px(10.))
                .text_size(theme.text_small)
                .text_color(theme.text_tertiary)
                .child(
                    div()
                        .text_size(theme.text_body)
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme.text)
                        .child(SharedString::from(news.version.clone())),
                )
                .child(SharedString::from(news.published_on.clone()))
                .children(size.map(format::size))
                .child(div().flex_1())
                .child(end),
        )
        .children(part.map(|part| parts::bar(part, cx)))
        .children(news.sections.iter().map(|it| section(it, cx)))
        .when(is_silent, |it| {
            it.child(
                div()
                    .mt(px(8.))
                    .text_color(theme.text_tertiary)
                    .child(text::nothing_told()),
            )
        })
        .children(before)
}

fn section(section: &Section, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let items = section.changes.iter().map(|change| {
        div()
            .flex()
            .gap(px(8.))
            .child(div().flex_none().child("•"))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(SharedString::from(change.clone())),
            )
    });
    div()
        .mt(px(8.))
        .child(
            div()
                .text_size(theme.text_small)
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_tertiary)
                .child(SharedString::from(section.title.clone())),
        )
        .child(
            div()
                .pl(px(4.))
                .line_height(gpui::relative(1.7))
                .text_color(theme.text_secondary)
                .children(items),
        )
}

impl Shows for Content {
    fn groups(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Group> {
        if self.is_on_page {
            return vec![self.licenses(cx)];
        }
        self.all_groups(window, cx)
    }

    fn all_groups(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Vec<Group> {
        let now = updates(cx);
        let now = now.read(cx);
        let (stage, asked_at) = (now.stage().clone(), now.asked_at());
        let version = Item::block("version", text::version(), move |_, cx| {
            version(&stage, asked_at, cx)
        })
        .words(text::version_words());
        let checks = Item::switch(
            "check-updates",
            text::auto_check(),
            setting!(system.check_updates),
        )
        .hint(text::auto_check_hint())
        .words(text::auto_check_words());

        const CHANNEL: Field<UpdateChannel> = Field {
            get: |settings| settings.system.channel(),
            set: |settings, channel| settings.system.update_channel = Some(channel),
        };
        let is_stable = *(CHANNEL.get)(&parts::now(cx)) == UpdateChannel::Stable;
        let channel = Item::segments(
            "update-channel",
            text::channel(),
            CHANNEL,
            &[
                (UpdateChannel::Stable, text::channel_stable()),
                (UpdateChannel::Canary, text::channel_canary()),
            ],
        )
        .hint(if IS_PREVIEW && is_stable {
            text::channel_waits()
        } else {
            text::channel_hint()
        })
        .words(text::channel_words());
        // Copies installed by other means, such as a package manager, do not
        // update themselves.
        let channel = seams::updates_itself(cx).then_some(channel);

        let this = cx.weak_entity();
        let licenses = Item::row("licenses", text::licenses(), move |_, _| {
            button("licenses", common::see(), move |window, cx| {
                let _ = this.update(cx, |this, cx| this.open_page(window, cx));
            })
        })
        .hint(text::licenses_hint(lapis_licenses::COUNT))
        .words(text::licenses_words());
        let source = Item::row("source", text::source(), |_, _| {
            button("source", common::open(), |_, cx| {
                outside::open_page(env!("CARGO_PKG_REPOSITORY"), cx);
            })
            .icon(IconName::ExternalLink)
        })
        .hint(env!("CARGO_PKG_LICENSE"))
        .words(text::source_words());
        let logs = Item::row("logs", text::logs(), |_, _| {
            button("logs", text::logs_open(), |_, cx| {
                outside::open_folder(services(cx).engine.dir().join("logs"), cx);
            })
        })
        .hint(text::logs_hint())
        .words(text::logs_words());
        let developer = Item::switch(
            "developer-mode",
            text::developer(),
            setting!(system.developer_mode),
        )
        .hint(text::developer_hint())
        .words(text::developer_words());
        let onboarding = Item::row("onboarding", text::onboarding(), |_, _| {
            button("onboarding", text::onboarding_start(), |_, cx| {
                onboarding::open_again(cx)
            })
        })
        .hint(text::onboarding_hint())
        .words(text::onboarding_words());
        let everything = Item::row("reset-all", text::everything(), |_, _| {
            button("reset-all", text::everything_reset(), |_, cx| reset_all(cx))
        })
        .hint(text::everything_hint())
        .words(text::everything_words());
        vec![
            channel
                .into_iter()
                .fold(Group::new().item(version).item(checks), Group::item),
            Group::new()
                .item(licenses)
                .item(source)
                .item(logs)
                .item(developer),
            Group::new().item(onboarding).item(everything),
        ]
    }

    fn inner_page(&self) -> Option<&'static str> {
        self.is_on_page.then(text::licenses)
    }

    fn leave_inner_page(&mut self, cx: &mut Context<Self>) {
        self.is_on_page = false;
        self.page = None;
        self.reading = Task::ready(());
        cx.notify();
    }

    fn news(&self, cx: &App) -> Option<(Hsla, &'static str)> {
        let has_news = updates(cx).read(cx).has_news();
        has_news.then(|| (cx.theme().accent, text::new_version()))
    }
}
