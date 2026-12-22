use gpui::{
    AnyElement, App, Context, ElementId, Entity, FontWeight, IntoElement, Render, SharedString,
    Subscription, Window, WindowControlArea, div, prelude::*, px,
};
use gpui_base::{MotionReveal, spring};
use lapis_model::{PlaylistId, PlaylistKind, PlaylistSummary};
use lapis_ui::{
    ActiveTheme, ComponentMeta, ComponentUse, ContextMenu, Glass, Icon, IconName, Menu, MenuItem,
    NavItem, Skeleton, component_meta, metrics, motion,
};

use crate::navigator::{self, Navigator};
use crate::route::Route;
use crate::services::services;

static META: ComponentMeta = component_meta!("Sidebar");
static SECTION: ComponentMeta = component_meta!("SidebarSection");

const RADIUS: f32 = 18.;

/// The groups of playlists, which can be folded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Group {
    Own,
    Kept,
}

impl Group {
    const ALL: [Self; 2] = [Self::Own, Self::Kept];

    fn title(self) -> &'static str {
        match self {
            Self::Own => "创建的歌单",
            Self::Kept => "收藏的歌单",
        }
    }

    fn holds(self, kind: PlaylistKind) -> bool {
        match self {
            Self::Own => kind == PlaylistKind::Own,
            Self::Kept => kind == PlaylistKind::Subscribed,
        }
    }

    fn name(self, what: &'static str) -> ElementId {
        ElementId::from((what, self as usize))
    }
}

/// What a dragged playlist carries, and what follows the pointer meanwhile.
#[derive(Clone)]
struct DraggedPlaylist {
    group: Group,
    id: PlaylistId,
    title: SharedString,
}

impl Render for DraggedPlaylist {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .h(px(34.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(10.))
            .rounded(theme.radius_md)
            .bg(theme.floating)
            .border_1()
            .border_color(theme.border_strong)
            .shadow(theme.shadow_raised())
            .font(theme.font())
            .text_size(theme.text_body)
            .text_color(theme.text)
            .child(
                Icon::new(IconName::ListMusic)
                    .size(px(17.))
                    .color(theme.text_secondary),
            )
            .child(self.title.clone())
    }
}

/// The glass column at the left: the brand, the account's playlists, and in
/// development builds the tools.
///
/// How the groups are folded and the playlists ordered lives only as long as
/// the window; nothing is stored yet.
pub struct Sidebar {
    navigator: Entity<Navigator>,
    folded: Vec<Group>,
    /// Playlists the user moved, in their new order; the others follow.
    order: Vec<PlaylistId>,
    _watching: [Subscription; 2],
}

impl Sidebar {
    pub fn new(navigator: Entity<Navigator>, cx: &mut Context<Self>) -> Self {
        let library = services(cx).library.clone();
        Self {
            _watching: [
                cx.observe(&navigator, |_, _, cx| cx.notify()),
                cx.observe(&library, |_, _, cx| cx.notify()),
            ],
            navigator,
            folded: Vec::new(),
            order: Vec::new(),
        }
    }

    /// The playlists of a group in the order they are shown.
    fn list(&self, group: Group, cx: &App) -> Vec<PlaylistSummary> {
        let library = services(cx).library.read(cx);
        let mut list: Vec<_> = library
            .playlists()
            .value()
            .into_iter()
            .flatten()
            .filter(|playlist| group.holds(playlist.kind))
            .cloned()
            .collect();
        list.sort_by_key(|playlist| {
            self.order
                .iter()
                .position(|&id| id == playlist.id)
                .unwrap_or(usize::MAX)
        });
        list
    }

    /// Puts a playlist in the place of another one of its group.
    fn move_to(&mut self, dragged: &DraggedPlaylist, to: PlaylistId, cx: &mut Context<Self>) {
        let mut ids: Vec<_> = self
            .list(dragged.group, cx)
            .iter()
            .map(|playlist| playlist.id)
            .collect();
        let at = |id| ids.iter().position(|&other| other == id);
        let (Some(from), Some(to)) = (at(dragged.id), at(to)) else {
            return;
        };
        let moved = ids.remove(from);
        ids.insert(to, moved);
        self.order.retain(|id| !ids.contains(id));
        self.order.extend(ids);
        cx.notify();
    }

    fn entry(
        &self,
        playlist: &PlaylistSummary,
        low: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let route = Route::Playlist(playlist.id);
        let menu_id = ElementId::from(("playlist-menu", playlist.id.0));
        let icon = if playlist.kind == PlaylistKind::Liked {
            IconName::Heart
        } else {
            IconName::ListMusic
        };
        let item = NavItem::new(("playlist", playlist.id.0), icon, playlist.title.clone())
            .low(low)
            .selected(self.navigator.read(cx).current().route == route)
            .held(ContextMenu::is_open(menu_id.clone(), cx))
            .on_click(move |_, _, cx| navigator::go(route, cx));
        let (id, empty) = (playlist.id, playlist.song_count == 0);
        ContextMenu::new(menu_id, item, move |_, _| {
            Menu::new()
                .item(
                    MenuItem::new("播放")
                        .icon(IconName::Play)
                        .disabled(empty)
                        .on_select(move |_, cx| play(id, cx)),
                )
                .item(
                    MenuItem::new("打开")
                        .icon(IconName::ListMusic)
                        .on_select(move |_, cx| navigator::go(Route::Playlist(id), cx)),
                )
        })
    }

    fn group(
        &self,
        group: Group,
        open: f32,
        low: bool,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let list = self.list(group, cx);
        if list.is_empty() {
            return None;
        }
        let theme = cx.theme();
        let (secondary, tertiary) = (theme.text_on_glass, theme.text_tertiary);
        let (drop_tint, radius) = (theme.accent.opacity(0.10), theme.radius_md);
        let title = div()
            .id(group.name("group"))
            .group("title")
            .h(px(30.))
            .mt(px(8.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(4.))
            .cursor_pointer()
            .text_size(theme.text_caption)
            .font_weight(FontWeight::MEDIUM)
            .text_color(tertiary)
            .hover(move |style| style.text_color(secondary))
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.folded.contains(&group) {
                    this.folded.retain(|&other| other != group);
                } else {
                    this.folded.push(group);
                }
                cx.notify();
            }))
            .child(group.title())
            // Points down when open and right when folded; out only where it
            // says something.
            .child(
                div()
                    .when(open > 0.99, |arrow| {
                        arrow
                            .invisible()
                            .group_hover("title", |style| style.visible())
                    })
                    .child(
                        Icon::new(IconName::ChevronDown)
                            .size(px(13.))
                            .turn(-0.25 * (1. - open)),
                    ),
            );
        let items: Vec<_> = list
            .iter()
            .map(|playlist| {
                let id = playlist.id;
                let dragged = DraggedPlaylist {
                    group,
                    id,
                    title: playlist.title.clone().into(),
                };
                div()
                    .id(("playlist-drag", id.0))
                    .rounded(radius)
                    .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
                    // A playlist moves only within its own group.
                    .drag_over::<DraggedPlaylist>(move |style, dragged, _, _| {
                        if dragged.group == group && dragged.id != id {
                            style.bg(drop_tint)
                        } else {
                            style
                        }
                    })
                    .on_drop(cx.listener(move |this, dragged: &DraggedPlaylist, _, cx| {
                        this.move_to(dragged, id, cx);
                    }))
                    .child(self.entry(playlist, low, cx))
            })
            .collect();
        // The reveal lays its child out on its own: without a width the column
        // would shrink to its longest title.
        let items = div().w_full().flex().flex_col().children(items);
        let block = div().child(title).child(MotionReveal::new(
            group.name("group-items"),
            open,
            items.into_any_element(),
        ));
        Some(ComponentUse::new(&SECTION).tag(block))
    }

    fn lists(&self, open: [f32; 2], low: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let library = services(cx).library.read(cx);
        let known = library.playlists().value().is_some();
        let nobody = matches!(library.account().value(), Some(None));
        let liked = library
            .playlists()
            .value()
            .into_iter()
            .flatten()
            .find(|playlist| playlist.kind == PlaylistKind::Liked)
            .cloned();
        if nobody {
            let theme = cx.theme();
            let note = div()
                .mt(px(6.))
                .px(px(12.))
                .py(px(14.))
                .rounded(theme.radius_lg)
                .bg(theme.ink(0.05))
                .text_size(theme.text_small)
                .text_color(theme.text_on_glass)
                .child("登录后，你的歌单和收藏会出现在这里。");
            return vec![note.into_any_element()];
        }
        if !known {
            return (0..5)
                .map(|index| {
                    div()
                        .h(px(NavItem::HEIGHT))
                        .px(px(10.))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(Skeleton::new().size(px(17.)).rounded(px(5.)))
                        .child(
                            Skeleton::new()
                                .w(px([112., 76., 96., 64., 104.][index]))
                                .h(px(9.))
                                .rounded_full(),
                        )
                        .into_any_element()
                })
                .collect();
        }
        let liked = liked.map(|liked| self.entry(&liked, low, cx).into_any_element());
        let mut lists: Vec<_> = liked.into_iter().collect();
        for (group, open) in Group::ALL.into_iter().zip(open) {
            let group = self.group(group, open, low, cx);
            lists.extend(group.map(IntoElement::into_any_element));
        }
        lists
    }
}

/// Plays a playlist without opening it.
fn play(id: PlaylistId, cx: &mut App) {
    let services = services(cx);
    let (answer, player, songs) = (
        services.backend.playlist(id),
        services.player.clone(),
        services.songs.clone(),
    );
    cx.spawn(async move |cx| match answer.await {
        Ok(playlist) => {
            songs.update(cx, |songs, cx| songs.add(playlist.songs, cx));
            let ids = playlist.entries.iter().map(|entry| entry.song).collect();
            player.update(cx, |player, cx| player.play(ids, 0, id, cx));
        }
        Err(_) => cx.update(|cx| {
            let failed = lapis_ui::Toast::new("没能播放这个歌单");
            lapis_ui::toast(cx, failed.tone(lapis_ui::ToastTone::Error));
        }),
    })
    .detach();
}

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let low = window.viewport_size().height < px(metrics::LOW);
        // Folding animates; the values are read before the theme is borrowed.
        let open = Group::ALL.map(|group| {
            let folded = self.folded.contains(&group);
            let to = if folded { 0. } else { 1. };
            spring(group.name("group-open"), to, motion::smooth(), window, cx)
        });
        let lists = self.lists(open, low, cx);

        let theme = cx.theme();
        let brand = div()
            .id("brand")
            .flex_none()
            .h(px(44.))
            .pl(px(16.))
            .pr(px(10.))
            .flex()
            .items_center()
            .gap(px(10.))
            .window_control_area(WindowControlArea::Drag)
            .child(
                div()
                    .size(px(26.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(theme.radius_md)
                    .bg(theme.accent)
                    .child(
                        Icon::new(IconName::AudioLines)
                            .size(px(15.))
                            .color(theme.on_accent),
                    ),
            )
            .child(
                div()
                    .text_size(theme.text_emphasis)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("lapis"),
            );
        let sidebar = div()
            .id("sidebar")
            .occlude()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .font(theme.font())
            .text_size(theme.text_body)
            .text_color(theme.text)
            .child(Glass::large(px(RADIUS)).pane(cx))
            .child(brand)
            .child(
                div()
                    .id("lists")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(10.))
                    .pt(px(4.))
                    .pb(px(12.))
                    .children(lists),
            );
        #[cfg(feature = "devtools")]
        let sidebar = {
            let route = self.navigator.read(cx).current().route;
            sidebar.child(
                div()
                    .relative()
                    .flex_none()
                    .px(px(10.))
                    .py(px(6.))
                    .border_t_1()
                    .border_color(theme.divider)
                    .when(!low, |tools| {
                        tools.child(
                            div()
                                .h(px(26.))
                                .px(px(10.))
                                .flex()
                                .items_center()
                                .text_size(theme.text_caption)
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text_tertiary)
                                .child("开发构建"),
                        )
                    })
                    .child(
                        NavItem::new("gallery", IconName::LayoutGrid, "组件与动画")
                            .low(low)
                            .selected(route == Route::Gallery)
                            .on_click(|_, _, cx| navigator::go(Route::Gallery, cx)),
                    )
                    .child(lapis_devtools::sidebar_controls(low, cx)),
            )
        };
        ComponentUse::new(&META).tag(sidebar)
    }
}
