//! The building blocks of a settings section. A section describes its items, and
//! the dialog draws them, searches them and resets them to their defaults.

use std::rc::Rc;

use gpui::{AnyElement, App, IntoElement, SharedString, Window};
use lapis_store::Settings;
use lapis_ui::SelectOption;

use super::parts;

/// A part of the settings that can be reset: it can be compared and copied
/// between two [`Settings`].
pub trait Setting {
    fn differs(&self, one: &Settings, other: &Settings) -> bool;
    fn copy(&self, from: &Settings, to: &mut Settings);

    /// Undoes a reset. `before` are the settings before it.
    fn undo(&self, before: &Settings, to: &mut Settings) {
        self.copy(before, to);
    }
}

/// A single value in the settings. Created with [`setting!`].
pub struct Field<T> {
    pub get: fn(&Settings) -> &T,
    pub set: fn(&mut Settings, T),
}

impl<T> Clone for Field<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Field<T> {}

impl<T: Clone + PartialEq> Setting for Field<T> {
    fn differs(&self, one: &Settings, other: &Settings) -> bool {
        (self.get)(one) != (self.get)(other)
    }

    fn copy(&self, from: &Settings, to: &mut Settings) {
        (self.set)(to, (self.get)(from).clone());
    }
}

macro_rules! setting {
    ($($path:ident).+) => {
        $crate::settings::item::Field {
            get: |settings| &settings.$($path).+,
            set: |settings, value| settings.$($path).+ = value,
        }
    };
}
pub(super) use setting;

pub type Draw = Box<dyn FnOnce(&mut Window, &mut App) -> AnyElement>;
pub type Act = Rc<dyn Fn(&mut Window, &mut App)>;

fn draws<E: IntoElement>(build: impl FnOnce(&mut Window, &mut App) -> E + 'static) -> Draw {
    Box::new(|window, cx| build(window, cx).into_any_element())
}

/// The layout of an item in its card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    /// The label, with a control at the end.
    Line,
    /// A lower `Line`, for long lists that look like a table.
    LowLine,
    /// The item draws all of its content itself.
    Block,
    /// A `Block` without padding.
    Flush,
}

pub struct Item {
    /// Used to jump to the item, for example from the search.
    pub id: SharedString,
    pub label: SharedString,
    pub hint: SharedString,
    /// Additional search terms.
    pub words: &'static str,
    pub draw: Draw,
    pub form: Form,
    /// Excluded from the search because there is nothing to change.
    pub is_silent: bool,
    pub is_dim: bool,
    /// An error message, shown instead of the hint.
    pub trouble: Option<SharedString>,
    pub settings: Vec<Rc<dyn Setting>>,
    /// For items where resetting requires more than changing the setting. They
    /// are skipped when several items are reset together.
    pub undo: Option<Act>,
}

impl Item {
    /// A line with a label, and a control at the end.
    pub fn row<E: IntoElement>(
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        control: impl FnOnce(&mut Window, &mut App) -> E + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            hint: SharedString::default(),
            words: "",
            draw: draws(control),
            form: Form::Line,
            is_silent: false,
            is_dim: false,
            trouble: None,
            settings: Vec::new(),
            undo: None,
        }
    }

    pub fn switch(id: &'static str, label: &'static str, field: Field<bool>) -> Self {
        Self::row(id, label, move |_, cx| parts::switch(id, field, cx)).of(field)
    }

    /// A choice between a few options, all of them visible.
    pub fn segments<T: Copy + PartialEq + 'static>(
        id: &'static str,
        label: &'static str,
        field: Field<T>,
        choices: &[(T, &'static str)],
    ) -> Self {
        let choices = choices.to_vec();
        Self::row(id, label, move |_, cx| {
            parts::segments(id, &choices, field, cx)
        })
        .of(field)
    }

    /// A choice from a longer list of options.
    pub fn pick<T: Clone + PartialEq + 'static>(
        id: &'static str,
        label: &'static str,
        field: Field<T>,
        width: f32,
        choices: impl IntoIterator<Item = (T, SelectOption)> + 'static,
    ) -> Self {
        Self::row(id, label, move |_, cx| {
            parts::pick(id, width, choices, field, cx)
        })
        .of(field)
    }

    /// Custom content. The label is only used by the search.
    pub fn block<E: IntoElement>(
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        content: impl FnOnce(&mut Window, &mut App) -> E + 'static,
    ) -> Self {
        Self {
            form: Form::Block,
            ..Self::row(id, label, content)
        }
    }

    /// The explanation below the label. Nothing is shown if it is empty.
    pub fn hint(mut self, hint: impl Into<SharedString>) -> Self {
        self.hint = hint.into();
        self
    }

    pub fn words(mut self, words: &'static str) -> Self {
        self.words = words;
        self
    }

    /// Adds a setting that the item changes. The item can be reset if one of them
    /// differs from its default.
    pub fn of(mut self, setting: impl Setting + 'static) -> Self {
        self.settings.push(Rc::new(setting));
        self
    }

    pub fn undo(mut self, undo: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.undo = Some(Rc::new(undo));
        self
    }

    /// Removes the padding around a block.
    pub fn flush(mut self) -> Self {
        self.form = Form::Flush;
        self
    }

    /// Reduces the height of a line.
    pub fn low(mut self) -> Self {
        self.form = Form::LowLine;
        self
    }

    pub fn silent(mut self) -> Self {
        self.is_silent = true;
        self
    }

    /// Grays the item out and disables it if `dim` is true.
    pub fn dim(mut self, dim: bool) -> Self {
        self.is_dim = dim;
        self
    }

    /// Shows an error message instead of the hint, if there is one.
    pub fn bad(mut self, why: Option<impl Into<SharedString>>) -> Self {
        self.trouble = why.map(Into::into);
        self
    }

    /// The text below the label.
    pub fn about(&self) -> &SharedString {
        self.trouble.as_ref().unwrap_or(&self.hint)
    }

    pub fn is_changed(&self, now: &Settings, usual: &Settings) -> bool {
        self.settings.iter().any(|it| it.differs(now, usual))
    }
}

/// A card with items.
#[derive(Default)]
pub struct Group {
    pub title: SharedString,
    /// Small text after the title.
    pub note: SharedString,
    /// At the end of the title line.
    pub tools: Option<AnyElement>,
    /// Inside the card, above the items.
    pub head: Option<AnyElement>,
    pub items: Vec<Item>,
}

impl Group {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn titled(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            ..Self::default()
        }
    }

    pub fn note(mut self, note: impl Into<SharedString>) -> Self {
        self.note = note.into();
        self
    }

    pub fn tools(mut self, tools: impl IntoElement) -> Self {
        self.tools = Some(tools.into_any_element());
        self
    }

    pub fn head(mut self, head: impl IntoElement) -> Self {
        self.head = Some(head.into_any_element());
        self
    }

    pub fn item(mut self, item: Item) -> Self {
        self.items.push(item);
        self
    }
}
