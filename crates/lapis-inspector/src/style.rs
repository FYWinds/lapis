//! The style properties that the panel can edit, and their text form.

use gpui::{
    AbsoluteLength, AlignContent, AlignItems, DefiniteLength, Display, Fill, FlexDirection,
    FontWeight, Hsla, Length, Rgba, StyleRefinement, px, rems,
};

use crate::text::style as text;

pub struct Property {
    pub name: fn() -> &'static str,
    pub editor: Editor,
}

pub enum Editor {
    Texts(&'static [TextValue]),
    Choice(Choice),
}

/// A value that is edited as text. Empty text removes it from the style.
pub struct TextValue {
    pub read: fn(&StyleRefinement) -> String,
    /// Returns false, and changes nothing, if the text is not a valid value.
    pub write: fn(&mut StyleRefinement, &str) -> bool,
}

/// One of several named values, or none.
pub struct Choice {
    pub names: &'static [&'static str],
    pub read: fn(&StyleRefinement) -> Option<usize>,
    pub write: fn(&mut StyleRefinement, Option<usize>),
}

macro_rules! texts {
    ($name:ident: $($($field:ident).+),+) => {
        Property {
            name: text::$name,
            editor: Editor::Texts(&[$(TextValue {
                read: |style| read(&style.$($field).+),
                write: |style, text| write(&mut style.$($field).+, text),
            }),+]),
        }
    };
}

macro_rules! choice {
    ($name:ident: $field:ident, $($label:literal => $value:expr),+) => {
        Property {
            name: text::$name,
            editor: Editor::Choice(Choice {
                names: &[$($label),+],
                read: |style| [$($value),+].iter().position(|it| style.$field.as_ref() == Some(it)),
                write: |style, chosen| style.$field = chosen.map(|index| [$($value),+][index]),
            }),
        }
    };
}

pub static PROPERTIES: &[Property] = &[
    choice!(display: display,
        "flex" => Display::Flex, "block" => Display::Block,
        "grid" => Display::Grid, "none" => Display::None),
    choice!(direction: flex_direction,
        "row" => FlexDirection::Row, "column" => FlexDirection::Column),
    choice!(align: align_items,
        "start" => AlignItems::FlexStart, "center" => AlignItems::Center,
        "end" => AlignItems::FlexEnd, "stretch" => AlignItems::Stretch,
        "baseline" => AlignItems::Baseline),
    choice!(justify: justify_content,
        "start" => AlignContent::FlexStart, "center" => AlignContent::Center,
        "end" => AlignContent::FlexEnd, "between" => AlignContent::SpaceBetween,
        "around" => AlignContent::SpaceAround),
    texts!(gap: gap.width, gap.height),
    texts!(size: size.width, size.height),
    texts!(least: min_size.width, min_size.height),
    texts!(most: max_size.width, max_size.height),
    texts!(padding: padding.top, padding.right, padding.bottom, padding.left),
    texts!(margin: margin.top, margin.right, margin.bottom, margin.left),
    texts!(border: border_widths.top, border_widths.right, border_widths.bottom, border_widths.left),
    texts!(radius: corner_radii.top_left, corner_radii.top_right,
        corner_radii.bottom_right, corner_radii.bottom_left),
    texts!(opacity: opacity),
    texts!(font_size: text.font_size, text.line_height),
    texts!(font_weight: text.font_weight),
    texts!(background: background),
    texts!(color: text.color),
    texts!(border_color: border_color),
];

fn read<T: Value>(value: &Option<T>) -> String {
    value.as_ref().map(T::to_text).unwrap_or_default()
}

fn write<T: Value>(place: &mut Option<T>, text: &str) -> bool {
    let text = text.trim();
    let value = T::from_text(text);
    let is_valid = value.is_some() || text.is_empty();
    if is_valid {
        *place = value;
    }
    is_valid
}

/// The text form of a style value.
trait Value: Sized {
    fn to_text(&self) -> String;
    fn from_text(text: &str) -> Option<Self>;
}

impl Value for f32 {
    fn to_text(&self) -> String {
        // Hides the rounding errors of layout values.
        ((self * 1000.).round() / 1000.).to_string()
    }

    fn from_text(text: &str) -> Option<Self> {
        text.parse().ok().filter(|number: &f32| number.is_finite())
    }
}

impl Value for FontWeight {
    fn to_text(&self) -> String {
        self.0.to_text()
    }

    fn from_text(text: &str) -> Option<Self> {
        f32::from_text(text).map(Self)
    }
}

/// `12` and `12px` are pixels, `1.5rem` is relative to the interface scale.
impl Value for AbsoluteLength {
    fn to_text(&self) -> String {
        match self {
            Self::Pixels(pixels) => pixels.as_f32().to_text(),
            Self::Rems(rems) => format!("{}rem", rems.0.to_text()),
        }
    }

    fn from_text(text: &str) -> Option<Self> {
        if let Some(number) = text.strip_suffix("rem") {
            return Some(rems(f32::from_text(number)?).into());
        }
        let number = text.strip_suffix("px").unwrap_or(text);
        Some(px(f32::from_text(number)?).into())
    }
}

/// Also `50%` of the parent.
impl Value for DefiniteLength {
    fn to_text(&self) -> String {
        match self {
            Self::Absolute(length) => length.to_text(),
            Self::Fraction(part) => format!("{}%", (part * 100.).to_text()),
        }
    }

    fn from_text(text: &str) -> Option<Self> {
        match text.strip_suffix('%') {
            Some(percent) => Some(Self::Fraction(f32::from_text(percent)? / 100.)),
            None => AbsoluteLength::from_text(text).map(Self::Absolute),
        }
    }
}

/// Also `auto`.
impl Value for Length {
    fn to_text(&self) -> String {
        match self {
            Self::Definite(length) => length.to_text(),
            Self::Auto => "auto".into(),
        }
    }

    fn from_text(text: &str) -> Option<Self> {
        match text {
            "auto" => Some(Self::Auto),
            _ => DefiniteLength::from_text(text).map(Self::Definite),
        }
    }
}

/// `#rrggbb`, or `#rrggbbaa` if it is translucent.
impl Value for Hsla {
    fn to_text(&self) -> String {
        let Rgba { r, g, b, a } = self.to_rgb();
        let [r, g, b, a] = [r, g, b, a].map(|part| (part * 255.).round() as u8);
        match a {
            255 => format!("#{r:02x}{g:02x}{b:02x}"),
            _ => format!("#{r:02x}{g:02x}{b:02x}{a:02x}"),
        }
    }

    fn from_text(text: &str) -> Option<Self> {
        Rgba::try_from(text).ok().map(Into::into)
    }
}

/// Only solid colors can be typed.
impl Value for Fill {
    fn to_text(&self) -> String {
        let solid = self.color().and_then(|color| color.as_solid());
        solid.map_or_else(|| "gradient".into(), |color| color.to_text())
    }

    fn from_text(text: &str) -> Option<Self> {
        Hsla::from_text(text).map(Into::into)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_survive_being_written_as_text() {
        for text in ["12", "0.5", "1.5rem", "50%", "auto", "-4"] {
            let length = Length::from_text(text).map(|length| length.to_text());
            assert_eq!(length.as_deref(), Some(text));
        }
        for text in ["#1f2937", "#ff000080"] {
            let color = Hsla::from_text(text).map(|color| color.to_text());
            assert_eq!(color.as_deref(), Some(text));
        }
        assert_eq!(Length::from_text("12px"), Length::from_text("12"));
        for text in ["", "wide", "12em", "NaN", "%"] {
            assert!(Length::from_text(text).is_none(), "{text}");
        }
    }

    #[test]
    fn only_valid_text_changes_a_style() {
        let mut style = StyleRefinement::default();
        assert!(write(&mut style.size.width, " 40 "));
        assert!(!write(&mut style.size.width, "4 0"));
        assert_eq!(read(&style.size.width), "40");
        assert!(write(&mut style.size.width, ""));
        assert!(style.size.width.is_none());
    }
}
