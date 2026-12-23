//! Where everything on the full page goes, from the size of the window alone.
//! Transitions read here where things are and where they will be.

use gpui::{Bounds, Pixels, bounds, point, px, size};
use lapis_store::settings::PageStyle;
use lapis_ui::motion::mix;

use crate::lyrics::Metrics;

/// How high the strip along the top is.
pub const STRIP: f32 = 52.;
/// The height of the glass with the controls under a cover that fills the page.
const DOCK: f32 = 96.;
/// The line with the reason why there are no lyrics.
const STATUS: f32 = 32.;
/// The seek bar with the times under it.
const SEEK: f32 = 38.;
/// A row of small buttons.
pub const SMALL_ROW: f32 = 34.;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn of(bounds: Bounds<Pixels>) -> Self {
        Self::new(
            bounds.left().as_f32(),
            bounds.top().as_f32(),
            bounds.size.width.as_f32(),
            bounds.size.height.as_f32(),
        )
    }

    pub fn right(self) -> f32 {
        self.x + self.width
    }

    pub fn bottom(self) -> f32 {
        self.y + self.height
    }

    pub fn middle(self) -> (f32, f32) {
        (self.x + self.width / 2., self.y + self.height / 2.)
    }

    /// Part of the way to another one.
    pub fn toward(self, other: Self, part: f32) -> Self {
        let mix = |from: f32, to: f32| mix(from, to, part);
        Self {
            x: mix(self.x, other.x),
            y: mix(self.y, other.y),
            width: mix(self.width, other.width),
            height: mix(self.height, other.height),
        }
    }

    /// About its middle.
    pub fn scaled(self, scale: f32) -> Self {
        let (x, y) = self.middle();
        let (width, height) = (self.width * scale, self.height * scale);
        Self::new(x - width / 2., y - height / 2., width, height)
    }

    pub fn bounds(self) -> Bounds<Pixels> {
        bounds(
            point(px(self.x), px(self.y)),
            size(px(self.width), px(self.height)),
        )
    }
}

/// The column with the cover and the controls, beside lyrics or alone.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Column {
    pub cover: Rect,
    /// Why there are no lyrics, where there are none.
    pub status: Rect,
    pub title: Rect,
    /// The font size of the title.
    pub font: f32,
    pub seek: Rect,
    /// The play button and what is beside it.
    pub transport: Rect,
    /// The small buttons, left and right.
    pub track: Rect,
    pub tools: Rect,
    /// The play button.
    pub play: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Split {
    /// Beside the lyrics.
    pub beside: Column,
    pub alone: Column,
    edge: f32,
    bottom: f32,
    gap: f32,
    font: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Verses {
    pub edge: f32,
    /// How high the controls are.
    pub bar: f32,
    /// Of the lyrics, and of the title in their place.
    pub font: f32,
    /// The cover in the place of the lyrics.
    pub cover: f32,
    pub small_cover: Rect,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Picture {
    pub edge: f32,
    /// The glass with the lyrics.
    pub panel: Rect,
    /// The font size of the title.
    pub title: f32,
    font: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Geometry {
    pub width: f32,
    pub height: f32,
    /// How wide what lies over the right side is.
    pub sheet: f32,
    pub split: Split,
    pub verses: Verses,
    pub picture: Picture,
}

/// The lyrics are placed so in a style.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stand {
    pub area: Rect,
    pub metrics: Metrics,
}

fn split(width: f32, height: f32) -> Split {
    let edge = (width * 0.05).clamp(28., 88.);
    let gap = (width * 0.056).clamp(36., 104.);
    let bottom = (height * 0.046).clamp(22., 48.);
    let below_cover = (height * 0.034).clamp(16., 34.);
    let below_title = (height * 0.024).clamp(12., 24.);
    let below_seek = (height * 0.012).clamp(4., 12.);
    let below_play = (height * 0.016).clamp(6., 16.);
    let play = (height * 0.072).clamp(44., 60.);
    let font = (width * 0.017).clamp(18., 26.);
    let top = 60.;
    let room = height - top - bottom;

    let title = font * 2.6 + 26.;
    let under = title + below_title + SEEK + below_seek + play + below_play + SMALL_ROW + 2.;
    let side = (room - below_cover - under - 8.)
        .min(width * 0.32)
        .clamp(200., 560.);
    let mut y = top + (room - side - below_cover - under).max(0.) / 2.;
    let mut place = |height: f32, below: f32| {
        let rect = Rect::new(edge, y, side, height);
        y += height + below;
        rect
    };
    let cover = place(side, below_cover);
    let title = place(title, below_title);
    let seek = place(SEEK, below_seek);
    let transport = place(play, below_play);
    let row = place(SMALL_ROW + 2., 0.);
    let half = |left: bool| Rect {
        x: if left {
            row.x - 6.
        } else {
            row.x + row.width / 2. + 6.
        },
        width: row.width / 2.,
        ..row
    };
    let beside = Column {
        cover,
        status: Rect::new(edge, cover.bottom(), side, STATUS),
        title,
        font,
        seek,
        transport,
        track: half(true),
        tools: half(false),
        play,
    };

    let font_alone = font + 4.;
    let title = font_alone * 1.3 + 26.;
    let (below_cover_alone, below_status) = (14., 12.);
    let under = STATUS + below_status + title + below_title + SEEK + below_seek + 2. + play;
    let side = (height
        - 60.
        - bottom
        - below_cover
        - 44.
        - font_alone * 1.3
        - 26.
        - below_title
        - SEEK
        - below_seek
        - play
        - 8.)
        .clamp(220., 640.);
    // Clear of the island in the corner.
    let room_beside = width - 2. * (132. + edge + 8.);
    let wide = (side * 1.6)
        .max(room_beside.min(600.))
        .min(880_f32.min(width - 2. * edge).min(room_beside));
    let left = (width - wide) / 2.;
    let mut y = top + (room - side - below_cover_alone - under).max(0.) / 2.;
    let cover = Rect::new((width - side) / 2., y, side, side);
    y += side + below_cover_alone;
    let mut place = |height: f32, below: f32| {
        let rect = Rect::new(left, y, wide, height);
        y += height + below;
        rect
    };
    let status = place(STATUS, below_status);
    let title = place(title, below_title);
    let seek = place(SEEK, below_seek + 2.);
    let row = place(play, 0.);
    let transport_width = (play + 2. * 46. + 2. * 38. + 4. * 12.).min(wide * 0.5);
    let transport = Rect::new(
        row.x + (row.width - transport_width) / 2.,
        row.y,
        transport_width,
        row.height,
    );
    let small_y = row.y + (row.height - SMALL_ROW) / 2.;
    let alone = Column {
        cover,
        status,
        title,
        font: font_alone,
        seek,
        transport,
        track: Rect::new(row.x - 6., small_y, transport.x - row.x, SMALL_ROW),
        tools: Rect::new(
            transport.right() + 6.,
            small_y,
            row.right() - transport.right(),
            SMALL_ROW,
        ),
        play,
    };
    Split {
        beside,
        alone,
        edge,
        bottom,
        gap,
        font: (width * 0.0245).clamp(22., 40.),
    }
}

fn verses(width: f32, height: f32) -> Verses {
    let edge = (width * 0.075).clamp(48., 140.).round();
    let bar = if height < 680. {
        108.
    } else if height > 900. {
        124.
    } else {
        116.
    };
    let between = height - STRIP - bar;
    // Under the line of the seek bar, and above the edge of the window.
    let row = height - bar + 30. + (bar - 30. - 10. - 56.) / 2.;
    Verses {
        edge,
        bar,
        font: (width * 0.034).min(height * 0.053).clamp(28., 52.),
        cover: (between * 0.68)
            .min((width - 2. * edge) * 0.36)
            .clamp(180., 440.)
            .round(),
        small_cover: Rect::new(edge, row, 56., 56.),
    }
}

impl Geometry {
    pub fn new(width: f32, height: f32) -> Self {
        let sheet = (width * 0.34).clamp(340., 440.).round();
        let edge = if width < 1060. { 16. } else { 20. };
        Self {
            width,
            height,
            sheet,
            split: split(width, height),
            verses: verses(width, height),
            picture: Picture {
                edge,
                // As wide as the sheet, which covers it.
                panel: Rect::new(width - edge - sheet, STRIP, sheet, height - STRIP - edge),
                title: (height * 0.053).clamp(30., 52.).round(),
                font: (sheet / 16.5).clamp(20., 30.),
            },
        }
    }

    pub fn lyrics(&self, style: PageStyle) -> Stand {
        let (width, height) = (self.width, self.height);
        match style {
            PageStyle::Split => {
                let split = &self.split;
                let left = split.beside.cover.right() + split.gap / 2.;
                Stand {
                    area: Rect::new(left, 0., width - left, height),
                    metrics: Metrics {
                        size: split.font,
                        pad: (split.font * 0.4).round(),
                        gutter: 50.,
                        left: split.gap / 2.,
                        right: split.edge,
                        widest: f32::INFINITY,
                        top: 58.,
                        zone: split.bottom + 54.,
                        anchor: 0.33,
                    },
                }
            }
            PageStyle::Lyrics => {
                let verses = &self.verses;
                Stand {
                    area: Rect::new(0., STRIP, width, height - STRIP - verses.bar),
                    metrics: Metrics {
                        size: verses.font,
                        pad: (verses.font * 0.4).round(),
                        gutter: 54.,
                        left: verses.edge,
                        right: verses.edge,
                        widest: 19.5,
                        top: 0.,
                        zone: 64.,
                        anchor: 0.31,
                    },
                }
            }
            PageStyle::Cover => Stand {
                area: self.picture.panel,
                metrics: Metrics {
                    size: self.picture.font,
                    pad: 14.,
                    gutter: 46.,
                    left: 24.,
                    right: 24.,
                    widest: f32::INFINITY,
                    top: 14.,
                    zone: 66.,
                    anchor: 0.3,
                },
            },
        }
    }

    /// How far the island is from the right and from the bottom.
    pub fn island(&self, style: PageStyle, bare: bool) -> (f32, f32) {
        let edge = self.picture.edge;
        match style {
            PageStyle::Split => (self.split.edge, self.split.bottom),
            PageStyle::Lyrics => (self.verses.edge, self.verses.bar + 12.),
            PageStyle::Cover if bare => (edge, edge + DOCK + 14.),
            PageStyle::Cover => (edge + 14., edge + 14.),
        }
    }

    /// Where the queue or the comments lie over the page.
    pub fn sheet(&self, style: PageStyle) -> Rect {
        let (top, right, bottom) = match style {
            PageStyle::Split => (56., 16., self.split.bottom),
            PageStyle::Lyrics => (56., 16., self.verses.bar + 8.),
            PageStyle::Cover => (STRIP, self.picture.edge, self.picture.edge),
        };
        Rect::new(
            self.width - right - self.sheet,
            top,
            self.sheet,
            self.height - top - bottom,
        )
    }

    /// Where the free part of a page filled by a cover ends. `open` says how
    /// much of the glass with the lyrics is there.
    pub fn free(&self, open: f32) -> f32 {
        self.width - open * (self.picture.edge + self.picture.panel.width)
    }

    pub fn dock(&self, open: f32) -> Rect {
        let edge = self.picture.edge;
        Rect::new(
            edge,
            self.height - edge - DOCK,
            self.free(open) - 2. * edge,
            DOCK,
        )
    }

    /// The large cover where the lyrics would be.
    pub fn hero(&self) -> Rect {
        let Verses {
            edge, bar, cover, ..
        } = self.verses;
        let between = self.height - STRIP - bar;
        Rect::new(edge, STRIP + (between - cover) / 2., cover, cover)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOWS: [(f32, f32); 5] = [
        (960., 600.),
        (1180., 760.),
        (1600., 1000.),
        (960., 1000.),
        (2560., 1400.),
    ];

    #[test]
    fn the_cover_and_the_lyrics_grow_with_the_window() {
        let cover = |width, height| Geometry::new(width, height).split.beside.cover;
        assert_eq!(cover(1180., 760.).width.round(), 378.);
        assert_eq!(cover(1180., 760.).x, 59.);
        assert_eq!(cover(960., 600.).width.round(), 262.);
        assert_eq!(cover(1600., 1000.).width, 512.);
        let font = |width, height| Geometry::new(width, height).split.font;
        assert!((font(960., 600.) - 23.52).abs() < 0.01);
        assert!((font(1600., 1000.) - 39.2).abs() < 0.01);
    }

    #[test]
    fn nothing_leaves_the_window_or_lies_on_something_else() {
        for (width, height) in WINDOWS {
            let geometry = Geometry::new(width, height);
            for column in [geometry.split.beside, geometry.split.alone] {
                let rows = [column.cover, column.title, column.seek, column.transport];
                assert!(column.cover.y >= STRIP, "{width}x{height}: {column:?}");
                for pair in rows.windows(2) {
                    let is_clear = pair[1].y >= pair[0].bottom() - 0.01;
                    assert!(is_clear, "{width}x{height}: {column:?}");
                }
                for rect in rows.into_iter().chain([column.track, column.tools]) {
                    let fits = rect.x >= 0. && rect.right() <= width && rect.bottom() <= height;
                    assert!(fits, "{width}x{height}: {rect:?}");
                }
            }
            let lyrics = geometry.lyrics(PageStyle::Split);
            assert!(lyrics.area.x >= geometry.split.beside.cover.right());
            let dock = geometry.dock(1.);
            assert!(dock.right() < geometry.picture.panel.x);
            assert!(dock.width >= 500., "{width}x{height}: {dock:?}");
        }
    }

    #[test]
    fn part_of_the_way_is_between_both() {
        let (from, to) = (Rect::new(0., 0., 10., 10.), Rect::new(100., 50., 30., 30.));
        assert_eq!(from.toward(to, 0.), from);
        assert_eq!(from.toward(to, 1.), to);
        assert_eq!(from.toward(to, 0.5), Rect::new(50., 25., 20., 20.));
    }
}
