use gpui::{
    App, ClickEvent, ElementId, FontWeight, IntoElement, Pixels, RenderOnce, SharedString, Window,
    div, prelude::*, px,
};
use lapis_experiments::registry::TrackRowDensity;

use crate::{
    ActiveTheme, ComponentMeta, ComponentUse, Cover, ExperimentsExt, Icon, IconName, component_meta,
};

static META: ComponentMeta = component_meta!("TrackRow");

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// One track in a track list: position, artwork, title and artists, album,
/// duration.
#[derive(IntoElement)]
pub struct TrackRow {
    id: ElementId,
    index: usize,
    cover: u64,
    title: SharedString,
    artists: SharedString,
    album: SharedString,
    duration: SharedString,
    selected: bool,
    playing: bool,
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
            cover: index as u64,
            title: SharedString::default(),
            artists: SharedString::default(),
            album: SharedString::default(),
            duration: SharedString::default(),
            selected: false,
            playing: false,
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

    /// Seed of the placeholder artwork.
    pub fn cover(mut self, seed: u64) -> Self {
        self.cover = seed;
        self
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

    /// This is the track being played.
    pub fn playing(mut self, playing: bool) -> Self {
        self.playing = playing;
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
        let hover = theme.hover;

        let position =
            div()
                .flex_none()
                .w(px(28.))
                .flex()
                .justify_center()
                .child(if self.playing {
                    Icon::new(IconName::AudioLines)
                        .size(px(15.))
                        .color(theme.accent)
                        .into_any_element()
                } else {
                    div()
                        .text_size(theme.text_small)
                        .text_color(theme.text_tertiary)
                        .child(format!("{:02}", self.index + 1))
                        .into_any_element()
                });

        let title = div()
            .truncate()
            .text_color(if self.playing {
                theme.accent
            } else {
                theme.text
            })
            .font_weight(FontWeight::MEDIUM)
            .child(self.title.clone());
        let artists = div()
            .truncate()
            .text_size(theme.text_small)
            .text_color(theme.text_secondary)
            .child(self.artists.clone());
        let heading = match density {
            // Two lines: the title above the artists.
            TrackRowDensity::Comfortable => div()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(title)
                .child(artists),
            // One line: the artists follow the title.
            TrackRowDensity::Compact => div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(title)
                .child(artists),
        };

        let mut row = div()
            .id(self.id)
            .h(height)
            .w_full()
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(8.))
            .rounded(theme.radius_md)
            .text_size(theme.text_body)
            .when(self.selected, |row| row.bg(theme.pressed))
            .hover(move |style| style.bg(hover))
            .child(position)
            .when(density == TrackRowDensity::Comfortable, |row| {
                row.child(Cover::new(self.cover, px(40.)))
            })
            .child(
                // The hairline sits under the text only, not under the artwork.
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .border_b_1()
                    .border_color(theme.divider)
                    .child(heading.flex_1().min_w_0())
                    .child(
                        div()
                            .flex_none()
                            .w(px(220.))
                            .truncate()
                            .text_color(theme.text_secondary)
                            .child(self.album.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(px(48.))
                            .flex()
                            .justify_end()
                            .text_size(theme.text_small)
                            .text_color(theme.text_tertiary)
                            .child(self.duration.clone()),
                    ),
            );
        if let Some(on_click) = self.on_click {
            row = row.on_click(on_click);
        }

        let (index, selected, playing, title) =
            (self.index, self.selected, self.playing, self.title);
        self.usage
            .props(|| {
                format!("index={index} selected={selected} playing={playing} density={density:?}")
            })
            .text(|| title)
            .tag(row)
    }
}
