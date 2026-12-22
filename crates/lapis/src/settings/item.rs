//! What a section of the settings is made of. A section says what it has, and
//! the dialog draws it, finds it, and puts it back to what it was in the
//! beginning.

use std::rc::Rc;

use gpui::{AnyElement, App, IntoElement, SharedString, Window};
use lapis_store::Settings;

/// One value among the settings: whether it is another one, and how to take it
/// over. Made with [`setting!`].
#[derive(Clone, Copy)]
pub struct Setting {
    pub differs: fn(&Settings, &Settings) -> bool,
    pub copy: fn(&Settings, &mut Settings),
}

macro_rules! setting {
    ($($path:ident).+) => {
        $crate::settings::item::Setting {
            differs: |one, other| one.$($path).+ != other.$($path).+,
            copy: |from, to| to.$($path).+ = from.$($path).+.clone(),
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

pub struct Item {
    /// What the search and whoever else leads to.
    pub id: SharedString,
    pub label: SharedString,
    pub hint: SharedString,
    /// Other words it is found by.
    pub words: &'static str,
    pub draw: Draw,
    /// It draws all of its room itself, instead of a control at the end of a
    /// line with the label.
    pub is_block: bool,
    pub is_flush: bool,
    /// One of many that are read as a table.
    pub is_low: bool,
    /// Not found by the search: it has nothing to change.
    pub is_silent: bool,
    pub is_dim: bool,
    /// The hint says what is wrong.
    pub is_bad: bool,
    pub settings: Vec<Setting>,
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
            is_block: false,
            is_flush: false,
            is_low: false,
            is_silent: false,
            is_dim: false,
            is_bad: false,
            settings: Vec::new(),
            undo: None,
        }
    }

    /// Something of its own. The label is only for the search.
    pub fn block<E: IntoElement>(
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        content: impl FnOnce(&mut Window, &mut App) -> E + 'static,
    ) -> Self {
        Self {
            is_block: true,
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

    /// The values it changes. It can be put back once one is another than in
    /// the beginning.
    pub fn of(mut self, settings: impl IntoIterator<Item = Setting>) -> Self {
        self.settings = settings.into_iter().collect();
        self
    }

    pub fn undo(mut self, undo: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.undo = Some(Rc::new(undo));
        self
    }

    /// A block without room around it.
    pub fn flush(mut self) -> Self {
        self.is_flush = true;
        self
    }

    /// A line that takes less room.
    pub fn low(mut self) -> Self {
        self.is_low = true;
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

    /// What is wrong, if anything is. It takes the place of the hint.
    pub fn bad(mut self, why: Option<impl Into<SharedString>>) -> Self {
        if let Some(why) = why {
            self.hint = why.into();
            self.is_bad = true;
        }
        self
    }

    pub fn is_changed(&self, now: &Settings, usual: &Settings) -> bool {
        self.settings.iter().any(|it| (it.differs)(now, usual))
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
