use gpui::{
    App, ClickEvent, ElementId, IntoElement, Pixels, RenderOnce, SharedString, Window, div,
    prelude::*, px,
};
use lapis_experiments::registry::TrackRowDensity;

use crate::{ActiveTheme, ComponentMeta, ComponentUse, ExperimentsExt, component_meta};

static META: ComponentMeta = component_meta!("TrackRow");

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// One track in a track list: position, title and artists, album, duration.
#[derive(IntoElement)]
pub struct TrackRow {
    id: ElementId,
    index: usize,
    title: SharedString,
    artists: SharedString,
    album: SharedString,
    duration: SharedString,
    selected: bool,
    on_click: Option<ClickHandler>,
    usage: ComponentUse,
}

impl TrackRow {
    /// `index` counts from zero; the row shows it from one.
    #[track_caller]
    pub fn new(id: impl Into<ElementId>, index: usize) -> Self {
        Self {
            id: id.into(),
            index,
            title: SharedString::default(),
            artists: SharedString::default(),
            album: SharedString::default(),
            duration: SharedString::default(),
            selected: false,
            on_click: None,
            usage: ComponentUse::new(&META),
        }
    }

    /// Height of every row, for lists that need it before rendering rows.
    pub fn height(cx: &App) -> Pixels {
        match cx.experiment::<TrackRowDensity>() {
            TrackRowDensity::Comfortable => px(56.),
            TrackRowDensity::Compact => px(40.),
        }
    }

    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = title.into();
        self
    }

    pub fn artists(mut self, artists: impl Into<SharedString>) -> Self {
        self.artists = artists.into();
        self
    }

    pub fn album(mut self, album: impl Into<SharedString>) -> Self {
        self.album = album.into();
        self
    }

    /// Already formatted, such as `3:07`.
    pub fn duration(mut self, duration: impl Into<SharedString>) -> Self {
        self.duration = duration.into();
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for TrackRow {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let density = cx.experiment::<TrackRowDensity>();
        let height = Self::height(cx);
        let theme = cx.theme();
        let hover = theme.surface_hover;
        let muted = theme.text_muted;

        let title = div()
            .truncate()
            .text_color(if self.selected {
                theme.accent
            } else {
                theme.text
            })
            .child(self.title.clone());
        let heading = match density {
            // Two lines: the title above the artists.
            TrackRowDensity::Comfortable => div().flex().flex_col().gap(px(2.)).child(title).child(
                div()
                    .truncate()
                    .text_size(theme.text_small)
                    .text_color(muted)
                    .child(self.artists.clone()),
            ),
            // One line: the artists follow the title.
            TrackRowDensity::Compact => div().flex().items_center().gap_2().child(title).child(
                div()
                    .truncate()
                    .text_size(theme.text_small)
                    .text_color(muted)
                    .child(self.artists.clone()),
            ),
        };

        let mut row = div()
            .id(self.id)
            .h(height)
            .w_full()
            .flex()
            .items_center()
            .gap_3()
            .px_3()
            .rounded(theme.radius_small)
            .text_size(theme.text_body)
            .when(self.selected, |row| row.bg(theme.surface))
            .hover(move |style| style.bg(hover))
            .child(
                div()
                    .flex_none()
                    .w(px(32.))
                    .flex()
                    .justify_end()
                    .text_size(theme.text_small)
                    .text_color(muted)
                    .child(format!("{:02}", self.index + 1)),
            )
            .when(density == TrackRowDensity::Comfortable, |row| {
                row.child(
                    div()
                        .flex_none()
                        .size(px(40.))
                        .rounded(theme.radius_small)
                        .bg(theme.surface_active),
                )
            })
            .child(heading.flex_1().min_w_0())
            .child(
                div()
                    .flex_none()
                    .w(px(220.))
                    .truncate()
                    .text_color(muted)
                    .child(self.album.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(48.))
                    .flex()
                    .justify_end()
                    .text_size(theme.text_small)
                    .text_color(muted)
                    .child(self.duration.clone()),
            );
        if let Some(on_click) = self.on_click {
            row = row.on_click(on_click);
        }

        let (index, selected, title) = (self.index, self.selected, self.title);
        self.usage
            .props(|| format!("index={index} selected={selected} density={density:?}"))
            .text(|| title)
            .tag(row)
    }
}
