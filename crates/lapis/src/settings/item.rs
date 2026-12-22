//! What a section of the settings is made of. A section says what it has, and
//! the dialog draws it, finds it, and puts it back to what it was in the
//! beginning.

use std::rc::Rc;

use gpui::{AnyElement, App, IntoElement, SharedString, Window};
use lapis_store::Settings;
use lapis_ui::SelectOption;

use super::parts;

/// What can be put back among the settings: whether it is another one, and how
/// to take it over.
pub trait Setting {
    fn differs(&self, one: &Settings, other: &Settings) -> bool;
    fn copy(&self, from: &Settings, to: &mut Settings);
}

/// One value among the settings. Made with [`setting!`].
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
/// Does something when it is asked to.
pub type Act = Rc<dyn Fn(&mut Window, &mut App)>;

fn draws<E: IntoElement>(build: impl FnOnce(&mut Window, &mut App) -> E + 'static) -> Draw {
    Box::new(|window, cx| build(window, cx).into_any_element())
}

/// How an item fills its part of the card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    /// Its name, and a control at the end.
    Line,
    /// The same for one of many that are read as a table.
    LowLine,
    /// It draws everything itself.
    Block,
    /// That without room around it.
    Flush,
}

pub struct Item {
    /// What the search and whoever else leads to.
    pub id: SharedString,
    pub label: SharedString,
    pub hint: SharedString,
    /// Other words it is found by.
    pub words: &'static str,
    pub draw: Draw,
    pub form: Form,
    /// Not found by the search: it has nothing to change.
    pub is_silent: bool,
    pub is_dim: bool,
    /// What is wrong, in place of the hint.
    pub trouble: Option<SharedString>,
    pub settings: Vec<Rc<dyn Setting>>,
    /// Going back to the beginning takes more than changing the setting. It is
    /// left alone then when all of them are put back together.
    pub undo: Option<Act>,
}

impl Item {
    /// A line with a name, and what changes it at the end.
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

    /// One of a few.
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

    /// One of many.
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

    /// Something of its own. The label is only for the search.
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

    /// What it means, under the name. Nothing is shown for an empty one.
    pub fn hint(mut self, hint: impl Into<SharedString>) -> Self {
        self.hint = hint.into();
        self
    }

    pub fn words(mut self, words: &'static str) -> Self {
        self.words = words;
        self
    }

    /// A value it changes. It can be put back once that is another than in the
    /// beginning.
    pub fn of(mut self, setting: impl Setting + 'static) -> Self {
        self.settings.push(Rc::new(setting));
        self
    }

    pub fn undo(mut self, undo: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.undo = Some(Rc::new(undo));
        self
    }

    /// A block without room around it.
    pub fn flush(mut self) -> Self {
        self.form = Form::Flush;
        self
    }

    /// A line that takes less room.
    pub fn low(mut self) -> Self {
        self.form = Form::LowLine;
        self
    }

    pub fn silent(mut self) -> Self {
        self.is_silent = true;
        self
    }

    /// Cannot be used now.
    pub fn dim(mut self, dim: bool) -> Self {
        self.is_dim = dim;
        self
    }

    /// What is wrong, if anything is.
    pub fn bad(mut self, why: Option<impl Into<SharedString>>) -> Self {
        self.trouble = why.map(Into::into);
        self
    }

    /// What stands under the name.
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
    /// Small, after the title.
    pub note: SharedString,
    /// At the end of the line with the title.
    pub tools: Option<AnyElement>,
    /// Inside of the card, above the items.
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
