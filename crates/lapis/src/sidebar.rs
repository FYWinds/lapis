use gpui::{
    Context, DragMoveEvent, Empty, EventEmitter, FontWeight, IntoElement, Pixels, Render,
    SharedString, Window, WindowControlArea, div, prelude::*, px,
};
use gpui_base::{MotionReveal, spring};
use lapis_ui::{
    ActiveTheme, ComponentMeta, ComponentUse, Icon, IconName, NavItem, component_meta, motion,
};

use crate::fixtures;
use crate::route::Route;
use crate::shell::TOP_BAR_HEIGHT;

static META: ComponentMeta = component_meta!("Sidebar");
static SECTION: ComponentMeta = component_meta!("SidebarSection");

const DEFAULT_WIDTH: Pixels = px(220.);
const MIN_WIDTH: Pixels = px(176.);
const MAX_WIDTH: Pixels = px(360.);

/// A titled group of playlists. The user can fold it and move it.
struct Section {
    /// Stays the same when sections are reordered; names their animation state.
    key: usize,
    title: &'static str,
    collapsed: bool,
    /// Indices into the made-up playlists, in the order shown.
    playlists: Vec<usize>,
}

/// What a dragged section title carries.
struct DraggedSection {
    position: usize,
    title: SharedString,
}

/// What a dragged playlist carries.
struct DraggedPlaylist {
    section: usize,
    position: usize,
    icon: IconName,
    title: SharedString,
}

/// Dragging the sidebar's edge. It shows nothing at the pointer.
struct ResizeSidebar;

impl Render for ResizeSidebar {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

/// What follows the pointer while a section or a playlist is dragged.
struct DragChip {
    icon: Option<IconName>,
    label: SharedString,
}

impl Render for DragChip {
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
            .shadow(theme.shadow_floating())
            .font(theme.font())
            .text_size(theme.text_body)
            .text_color(theme.text)
            .children(
                self.icon
                    .map(|icon| Icon::new(icon).size(px(17.)).color(theme.text_secondary)),
            )
            .child(self.label.clone())
    }
}

fn icon_of(playlist: usize) -> IconName {
    if playlist == 0 {
        IconName::Heart
    } else {
        IconName::ListMusic
    }
}

/// The left column of the main window: the brand, the sections of playlists,
/// and in development builds the tools. It emits the page to open.
///
/// How the sections are folded and ordered and how wide the column is live
/// only as long as the window; nothing is stored yet.
pub struct Sidebar {
    route: Route,
    sections: Vec<Section>,
    width: Pixels,
}

impl EventEmitter<Route> for Sidebar {}

impl Sidebar {
    pub fn new(route: Route) -> Self {
        let section = |key, title, playlists: &[usize]| Section {
            key,
            title,
            collapsed: false,
            playlists: playlists.to_vec(),
        };
        Self {
            route,
            sections: vec![
                section(0, "我的音乐", &[0]),
                section(1, "创建的歌单", &[1, 2, 3, 4]),
                section(2, "收藏的歌单", &[5, 6, 7]),
            ],
            width: DEFAULT_WIDTH,
        }
    }

    /// Marks the page that is open.
    pub fn set_route(&mut self, route: Route, cx: &mut Context<Self>) {
        self.route = route;
        cx.notify();
    }

    fn move_section(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if from != to && from < self.sections.len() && to < self.sections.len() {
            let section = self.sections.remove(from);
            self.sections.insert(to, section);
            cx.notify();
        }
    }

    fn move_playlist(&mut self, key: usize, from: usize, to: usize, cx: &mut Context<Self>) {
        let Some(section) = self.sections.iter_mut().find(|section| section.key == key) else {
            return;
        };
        if from != to && from < section.playlists.len() && to < section.playlists.len() {
            let playlist = section.playlists.remove(from);
            section.playlists.insert(to, playlist);
            cx.notify();
        }
    }

    fn section(
        &self,
        position: usize,
        open: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let section = &self.sections[position];
        let key = section.key;
        let drop_tint = theme.accent.opacity(0.10);
        let (secondary, tertiary) = (theme.text_secondary, theme.text_tertiary);

        let header = div()
            .id(("section-title", key))
            .h(px(30.))
            .mt(px(6.))
            .px(px(10.))
            .flex()
            .items_center()
            .rounded(theme.radius_sm)
            .cursor_pointer()
            .text_size(theme.text_caption)
            .font_weight(FontWeight::MEDIUM)
            .text_color(tertiary)
            .hover(move |style| style.text_color(secondary))
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(section) = this.sections.iter_mut().find(|section| section.key == key) {
                    section.collapsed = !section.collapsed;
                    cx.notify();
                }
            }))
            .on_drag(
                DraggedSection {
                    position,
                    title: section.title.into(),
                },
                |dragged, _, _, cx| {
                    cx.new(|_| DragChip {
                        icon: None,
                        label: dragged.title.clone(),
                    })
                },
            )
            .child(div().flex_1().child(section.title))
            // Points down when open and right when folded.
            .child(
                Icon::new(IconName::ChevronDown)
                    .size(px(13.))
                    .turn(-0.25 * (1. - open)),
            );

        // The reveal lays its child out on its own: without a width the
        // column would shrink to its longest title.
        let items =
            div()
                .w_full()
                .flex()
                .flex_col()
                .children(
                    section
                        .playlists
                        .iter()
                        .enumerate()
                        .map(|(index, &playlist)| {
                            let route = Route::Playlist(playlist);
                            let title = fixtures::playlists()[playlist].title.clone();
                            div()
                                .id(("playlist", playlist))
                                .rounded(theme.radius_md)
                                .on_drag(
                                    DraggedPlaylist {
                                        section: key,
                                        position: index,
                                        icon: icon_of(playlist),
                                        title: title.clone(),
                                    },
                                    |dragged, _, _, cx| {
                                        cx.new(|_| DragChip {
                                            icon: Some(dragged.icon),
                                            label: dragged.title.clone(),
                                        })
                                    },
                                )
                                // A playlist moves only within its own section.
                                .drag_over::<DraggedPlaylist>(move |style, dragged, _, _| {
                                    if dragged.section == key && dragged.position != index {
                                        style.bg(drop_tint)
                                    } else {
                                        style
                                    }
                                })
                                .on_drop(cx.listener(
                                    move |this, dragged: &DraggedPlaylist, _, cx| {
                                        if dragged.section == key {
                                            this.move_playlist(key, dragged.position, index, cx);
                                        }
                                    },
                                ))
                                .child(
                                    NavItem::new(
                                        ("playlist-item", playlist),
                                        icon_of(playlist),
                                        title,
                                    )
                                    .selected(route == self.route)
                                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(route))),
                                )
                        }),
                );

        let block = div()
            .id(("section", key))
            .rounded(theme.radius_md)
            .drag_over::<DraggedSection>(move |style, dragged, _, _| {
                if dragged.position != position {
                    style.bg(drop_tint)
                } else {
                    style
                }
            })
            .on_drop(cx.listener(move |this, dragged: &DraggedSection, _, cx| {
                this.move_section(dragged.position, position, cx);
            }))
            .child(header)
            .child(MotionReveal::new(
                ("section-items", key),
                open,
                items.into_any_element(),
            ));
        ComponentUse::new(&SECTION).tag(block)
    }
}

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Folding animates; the values are read before the theme is borrowed.
        let open: Vec<f32> = self
            .sections
            .iter()
            .map(|section| {
                spring(
                    gpui::ElementId::from(("section-open", section.key)),
                    if section.collapsed { 0. } else { 1. },
                    motion::smooth(),
                    window,
                    cx,
                )
            })
            .collect();
        let sections: Vec<_> = open
            .into_iter()
            .enumerate()
            .map(|(position, open)| self.section(position, open, cx))
            .collect();

        let theme = cx.theme();
        let accent = theme.accent;
        let brand = div()
            .id("brand")
            .flex_none()
            .h(px(TOP_BAR_HEIGHT))
            .px(px(20.))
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
            .relative()
            .flex_none()
            .w(self.width)
            .h_full()
            .flex()
            .flex_col()
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.border)
            // The column starts at the window's left edge, so the pointer's
            // position is the width asked for.
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<ResizeSidebar>, _, cx| {
                    this.width = event.event.position.x.clamp(MIN_WIDTH, MAX_WIDTH);
                    cx.notify();
                }),
            )
            .child(brand)
            .child(
                div()
                    .id("sections")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(10.))
                    .pb(px(10.))
                    .children(sections),
            );
        #[cfg(feature = "devtools")]
        let sidebar = sidebar.child(
            div()
                .flex_none()
                .px(px(10.))
                .pb(px(10.))
                .border_t_1()
                .border_color(theme.divider)
                .child(
                    div()
                        .h(px(30.))
                        .mt(px(6.))
                        .px(px(10.))
                        .flex()
                        .items_center()
                        .text_size(theme.text_caption)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_tertiary)
                        .child("开发构建"),
                )
                .child(
                    NavItem::new("gallery", IconName::LayoutGrid, "组件与动画")
                        .selected(self.route == Route::Gallery)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(Route::Gallery))),
                )
                .child(lapis_devtools::sidebar_controls(cx)),
        );
        // Below the title bar's height, where the brand's drag area ends.
        let sidebar = sidebar.child(
            div()
                .id("sidebar-edge")
                .absolute()
                .top(px(TOP_BAR_HEIGHT))
                .bottom_0()
                .right_0()
                .w(px(5.))
                .cursor_col_resize()
                .hover(move |style| style.bg(accent.opacity(0.5)))
                .on_drag(ResizeSidebar, |_, _, _, cx| cx.new(|_| ResizeSidebar))
                // A double click puts the width back.
                .on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                    if event.click_count() >= 2 {
                        this.width = DEFAULT_WIDTH;
                        cx.notify();
                    }
                })),
        );
        ComponentUse::new(&META).tag(sidebar)
    }
}
