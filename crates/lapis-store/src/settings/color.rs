use std::{fmt, str::FromStr};

use toml_edit::Value as Toml;

use super::value::Value;

/// `0xRRGGBB`. Written as `#RRGGBB` in the file and in text fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Color(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidColor;

impl fmt::Display for Color {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:06X}", self.0)
    }
}

impl FromStr for Color {
    type Err = InvalidColor;

    fn from_str(text: &str) -> Result<Self, InvalidColor> {
        let digits = text.strip_prefix('#').ok_or(InvalidColor)?;
        // `from_str_radix` also accepts a sign.
        let is_color = digits.len() == 6 && digits.bytes().all(|it| it.is_ascii_hexdigit());
        let number = is_color.then(|| u32::from_str_radix(digits, 16).ok());
        number.flatten().map(Self).ok_or(InvalidColor)
    }
}

impl Value for Color {
    fn read(value: &Toml) -> Option<Self> {
        value.as_str()?.parse().ok()
    }

    fn write(&self) -> Toml {
        self.to_string().into()
    }
}
