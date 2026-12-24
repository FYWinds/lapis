//! All charts: the official ones with their top three songs, the others
//! filtered by group.

use gpui::{
    App, Context, ElementId, Entity, FontWeight, IntoElement, MouseButton, Render, SharedString,
    Window, div, prelude::*, px, relative,
};
use lapis_model::{Chart, ChartEntry, ChartGroup, SongId, Track};
use lapis_ui::{
    ActiveTheme, Card, CardGrid, CardShape, Chip, ComponentMeta, ComponentUse, CoverArt, Icon,
    IconName, LinkText, ListHeader, Message, PageFrame, PageScroll, Section, Skeleton, Slides,
    SongRow, Wording, component_meta, metrics, page_width, tipped,
};

use super::common;
use crate::data::artwork;
use crate::data::asked::Asked;
use crate::data::charts::{Charts, all};
use crate::data::scripts;
use crate::playing::playback::Turned;
use crate::services::services;
use crate::shell::navigator;
use crate::shell::navigator::{Headline, Page};
use crate::text;
use crate::things::song_rows::moved;
use crate::things::{self, Thing};
use crate::things::{cards, song_rows};

static META: ComponentMeta = component_meta!("ChartsPage");

const COVER: f32 = 64.;
/// Songs shown per chart, even if the response contains more.
const PLACES: usize = 3;

pub struct ChartsPage {
    charts: Entity<Asked<Vec<ChartGroup>>>,
    /// The selected group of the other charts. `None` shows all of them.
    group: Option<SharedString>,
    slides: Slides,
    scroll: PageScroll,
}

impl ChartsPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let charts = services(cx).charts.clone().update(cx, Charts::ask);
        cx.observe(&charts, |_, charts, cx| {
            // The song menus need more data than the chart entries contain.
            let groups = charts.read(cx).value().map_or(&[][..], Vec::as_slice);
            let top = all(groups).flat_map(|chart| chart.top.iter().take(PLACES));
            let songs: Vec<SongId> = top.map(|entry| entry.song).collect();
            let known = services(cx).songs.clone();
            known.update(cx, |known, cx| known.want(songs.into_iter(), cx));
            cx.notify();
        })
        .detach();
        let (playback, songs) = (services(cx).playback.clone(), services(cx).songs.clone());
        cx.subscribe(&playback, |_, _, _: &Turned, cx| cx.notify())
            .detach();
        cx.observe(&songs, |_, _, cx| cx.notify()).detach();
        Self {
            charts,
            group: None,
            slides: Slides::default(),
            scroll: PageScroll::new(),
        }
    }

    fn others(&self, groups: &[ChartGroup], cx: &mut Context<Self>) -> Section {
        let count = |group: &ChartGroup| {
            let others = group.charts.iter().filter(|chart| chart.top.is_empty());
            others.count()
        };
        let all: usize = groups.iter().map(count).sum();
        let chip = |name: Option<SharedString>, count: usize, cx: &mut Context<Self>| {
            let chosen = self.group == name;
            let label = name.clone().unwrap_or_else(|| text::common::all().into());
            Chip::new(ElementId::Name(label.clone()), label)
                .count(count.to_string())
                .chosen(chosen)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.group != name {
                        this.slides.begin();
                        this.group = name.clone();
                        cx.notify();
                    }
                }))
        };
        let section = Section::new("others", text::charts::others());
        let mut section = section.tool(chip(None, all, cx));
        for group in groups.iter().filter(|group| count(group) > 0) {
            section = section.tool(chip(Some(group.name.clone().into()), count(group), cx));
        }
        let shown: Vec<Chart> = (groups.iter())
            .filter(|group| self.group.as_ref().is_none_or(|name| **name == *group.name))
            .flat_map(|group| &group.charts)
            .filter(|chart| chart.top.is_empty())
            .cloned()
            .collect();
        let slides = self.slides.clone();
        let grid = CardGrid::new(
            CardShape::Square,
            shown.len(),
            move |at, width, window, cx| {
                let chart = &shown[at];
                let card = cards::chart(chart, CardShape::Square, width, window, cx);
                let id = ElementId::NamedInteger("chart".into(), chart.id.0);
                let card = card.into_any_element();
                slides.row(id, px(0.), card, window, cx).into_any_element()
            },
        );
        section.child(self.slides.top()).child(grid)
    }
}

/// The grid of official charts, with as many columns as fit the page.
fn leads(window: &Window, cx: &App) -> gpui::Div {
    let width = page_width(window, cx).as_f32();
    let columns = 1 + u16::from(width >= 660.) + 2 * u16::from(width >= 1300.);
    div()
        .px(px(metrics::GUTTER))
        .grid()
        .grid_cols(columns)
        .gap_x(px(20.))
        .gap_y(px(16.))
}

fn lead(cx: &App) -> gpui::Div {
    div()
        .min_w_0()
        .pt(px(8.))
        .px(px(8.))
        .pb(px(6.))
        .rounded(px(12.))
        .bg(cx.theme().ink(0.04))
}

fn head() -> gpui::Div {
    div()
        .mb(px(4.))
        .p(px(6.))
        .flex()
        .items_center()
        .gap(px(14.))
}

fn loading(cx: &App) -> impl IntoElement + use<> {
    let bar = |part: f32, height: f32| Skeleton::bar(relative(part), px(height));
    let words = div().flex_1().flex().flex_col().gap(px(9.));
    let words = words.child(bar(0.38, 13.)).child(bar(0.26, 8.));
    let cover = Skeleton::new().flex_none().size(px(COVER)).rounded(px(6.));
    lead(cx)
        .child(head().child(cover).child(words))
        .children((0..PLACES).map(SongRow::loading))
}

/// An official chart with its top songs. Playing one of them continues with
/// the rest of the chart.
fn official(chart: &Chart, window: &mut Window, cx: &mut App) -> impl IntoElement + use<> {
    let thing = Thing::from(chart);
    let kind = thing.kind;
    let cover = artwork::cover(&chart.artwork, chart.id.0, px(COVER), window, cx);
    let playing = kind.playing(cx);
    let rows: Vec<_> = (chart.top.iter().take(PLACES))
        .map(|entry| place(&thing, entry, window, cx))
        .collect();
    let theme = cx.theme();
    let (hover, ground, over) = (theme.hover, theme.ink(0.08), theme.ink(0.16));
    let (icon, tip) = match playing {
        Some(true) => (IconName::PauseFilled, text::common::pause()),
        _ => (IconName::PlayFilled, text::common::play()),
    };
    let played = thing.clone();
    let play = div()
        .id("play")
        .flex_none()
        .size(px(36.))
        .mr(px(6.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(ground)
        .hover(move |style| style.bg(over))
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            things::play(&played, cx);
        })
        .child(tipped("tip", tip, Icon::new(icon).size(px(17.))));
    let words = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(2.))
        .line_height(relative(1.4))
        .child(
            div()
                .truncate()
                .text_size(theme.text_section)
                .font_weight(FontWeight::SEMIBOLD)
                .when(playing.is_some(), |title| title.text_color(theme.accent))
                .child(SharedString::from(chart.title.clone())),
        )
        .child(
            div()
                .truncate()
                .text_size(theme.text_small)
                .text_color(theme.text_tertiary)
                .child(SharedString::from(chart.schedule.clone())),
        );
    let head = head()
        .id("head")
        .rounded(theme.radius_md)
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .on_click(move |_, _, cx| navigator::go(kind.route(), cx))
        .child(lapis_ui::Cover::new(cover, px(COVER)))
        .child(words)
        .child(play);
    let menu_id = ElementId::from(("chart-menu", chart.id.0));
    lead(cx)
        .id(ElementId::from(("official", chart.id.0)))
        .child(lapis_ui::ContextMenu::new(menu_id, head, move |_, cx| {
            things::menu(&thing, cx)
        }))
        .children(rows)
}

fn place(chart: &Thing, entry: &ChartEntry, window: &mut Window, cx: &mut App) -> SongRow {
    let id = entry.song;
    if let Some(song) = services(cx).songs.read(cx).song(id).cloned() {
        // Show the full song data, but use the chart as the playback source.
        let source = chart.source();
        let group = song_rows::Group::new([song], source);
        let row = group.row(0, window, cx);
        return ranked(row, chart, entry);
    }
    let cover = artwork::cover(&entry.artwork, id.0, SongRow::cover_size(), window, cx);
    let playback = services(cx).playback.read(cx);
    let is_current = playback.track() == Some(Track::Song(id));
    let names = scripts::pair(&entry.title, &entry.artists, cx);
    let title = Wording::new(entry.title.clone(), names.title);
    let artists = LinkText::new("artists").script(names.artists);
    let row = SongRow::new(ElementId::from(("song", id.0)), title)
        .cover(cover)
        .artists(artists.text(entry.artists.clone()))
        .playing(is_current.then(|| playback.is_playing()));
    ranked(row, chart, entry)
}

fn ranked(row: SongRow, chart: &Thing, entry: &ChartEntry) -> SongRow {
    let (chart, song) = (chart.clone(), entry.song);
    row.rank(entry.rank)
        .moved(moved(entry.rank, entry.last_rank))
        .end("")
        .on_play(move |_, _, cx| {
            things::press(&chart, song, cx);
        })
}

impl Page for ChartsPage {
    fn scroll(&self) -> &PageScroll {
        &self.scroll
    }

    fn headline(_: &Entity<Self>, _: &mut Window, _: &mut App) -> Option<Headline> {
        Some(Headline {
            title: text::common::charts().into(),
            cover: CoverArt::default(),
            playing: false,
            play: None,
        })
    }
}

impl Render for ChartsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let usage = ComponentUse::new(&META);
        let page = PageFrame::new("charts", &self.scroll).child(ListHeader::new(
            "title",
            &self.scroll,
            text::common::charts(),
        ));
        let again = {
            let charts = self.charts.clone();
            move |_: &mut Window, cx: &mut App| charts.update(cx, |charts, cx| charts.again(cx))
        };
        let charts = self.charts.read(cx).load().clone();
        let page = match (charts.value(), charts.error()) {
            (Some(groups), _) if groups.is_empty() => page.child(
                Message::new(IconName::Chart, text::charts::none())
                    .text(text::charts::none_hint())
                    .action(common::retry(again)),
            ),
            (Some(groups), _) => {
                let main = groups.iter().flat_map(|group| &group.charts);
                let main: Vec<_> = main.filter(|chart| !chart.top.is_empty()).collect();
                let main = (!main.is_empty()).then(|| {
                    let main = main.into_iter().map(|chart| official(chart, window, cx));
                    let main: Vec<_> = main.collect();
                    Section::new("official", text::charts::official())
                        .child(leads(window, cx).children(main))
                });
                page.children(main).child(self.others(groups, cx))
            }
            (None, Some(error)) => page.child(common::failure(error, again).block()),
            (None, None) => {
                let main = (0..4).map(|_| loading(cx));
                let main = leads(window, cx).children(main);
                let others = CardGrid::new(CardShape::Square, 10, |at, width, _, _| {
                    Card::loading(CardShape::Square, width, at).into_any_element()
                });
                page.child(Section::new("official", text::charts::official()).child(main))
                    .child(Section::new("others", text::charts::others()).child(others))
            }
        };
        usage.tag(div().size_full().child(page))
    }
}
