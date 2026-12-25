use gpui::{
    App, Context, Div, Entity, Focusable, InspectorElementId, IntoElement, Pixels, Render,
    SharedString, StyleRefinement, Window, div, prelude::*, px, transparent_black,
};
use gpui_base::Input;
use gpui_base::input::{InputEvent, InputState};
use lapis_ui::{ActiveTheme, Button, IconName, clipboard};

use crate::selection::{Drawn, Selection, restore_style, restyle};
use crate::style::{Choice, Editor, PROPERTIES, Property, TextValue};
use crate::text::element as text;
use crate::{State, is_picking, pick, selection};

const LABEL_WIDTH: f32 = 84.;

/// The page about the selected element.
pub struct ElementPage {
    /// The text fields of each property in [`PROPERTIES`].
    fields: Vec<Vec<Field>>,
    /// The element whose style the fields show.
    shown: Option<InspectorElementId>,
}

#[derive(Clone)]
struct Field {
    value: &'static TextValue,
    input: Entity<InputState>,
}

impl Field {
    fn new(value: &'static TextValue, window: &mut Window, cx: &mut Context<ElementPage>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe_in(&input, window, move |_, input, event, window, cx| {
            // Only sent for changes by the user.
            if let InputEvent::Change = event {
                let text = input.read(cx).value();
                restyle(|style| _ = (value.write)(style, &text), window, cx);
            }
        })
        .detach();
        Self { value, input }
    }
}

impl ElementPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let fields = PROPERTIES.iter().map(|property| match &property.editor {
            Editor::Texts(values) => values.iter().map(|it| Field::new(it, window, cx)).collect(),
            Editor::Choice(_) => Vec::new(),
        });
        Self {
            fields: fields.collect(),
            shown: None,
        }
    }

    /// Makes the fields show the current style. Leaves the field that the user
    /// is typing in unchanged.
    fn update_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(selection) = selection(cx) else {
            return;
        };
        let Some(drawn) = &selection.drawn else {
            return;
        };
        let is_new = self.shown.as_ref() != Some(&selection.id);
        let stale = self.fields.iter().flatten().filter_map(|field| {
            let text = (field.value.read)(&drawn.style);
            let input = field.input.read(cx);
            let is_typing = input.focus_handle(cx).is_focused(window) && !is_new;
            (!is_typing && *input.value() != text).then(|| (field.input.clone(), text))
        });
        let stale: Vec<_> = stale.collect();
        if is_new {
            self.shown = Some(selection.id.clone());
        }
        if !stale.is_empty() {
            window.defer(cx, move |window, cx| {
                for (input, text) in stale {
                    input.update(cx, |input, cx| input.set_value(text, window, cx));
                }
            });
        }
    }

    fn style(&self, drawn: &Drawn, window: &Window, cx: &App) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let rows = PROPERTIES
            .iter()
            .zip(&self.fields)
            .map(|(property, fields)| {
                let Property { name, editor } = property;
                let editor = match editor {
                    Editor::Texts(_) => {
                        let fields = fields
                            .iter()
                            .map(|field| text_field(field, drawn, window, cx));
                        div().flex().gap(px(4.)).children(fields)
                    }
                    Editor::Choice(choice) => choices(name(), choice, drawn, cx),
                };
                row(name(), cx)
                    .items_center()
                    .child(editor.flex_1().min_w_0())
            });
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(text::style())
                    .child(
                        Button::new("reset", text::style_reset())
                            .small()
                            .on_click(|_, window, cx| restore_style(window, cx)),
                    ),
            )
            .child(
                div()
                    .text_color(theme.text_tertiary)
                    .child(text::style_hint()),
            )
            .children(rows)
    }
}

impl Render for ElementPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_picking = is_picking(cx);
        self.update_fields(window, cx);
        let button = Button::new("pick", text::pick())
            .icon(IconName::MousePointerClick)
            .selected(is_picking)
            .on_click(move |_, window, cx| pick(!is_picking, window, cx));
        let hint = match selection(cx) {
            _ if is_picking => Some(text::picking()),
            Some(_) => None,
            None => Some(text::none()),
        };
        let muted = cx.theme().text_secondary;
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(div().flex().child(button))
            .children(hint.map(|hint| div().text_color(muted).child(hint)))
            .children(selection(cx).map(|selection| facts(selection, window, cx)))
            .children(drawn(cx).map(|drawn| self.style(drawn, window, cx)))
    }
}

fn drawn(cx: &App) -> Option<&Drawn> {
    selection(cx)?.drawn.as_ref()
}

/// What is known about the element, apart from its style.
fn facts(selection: &Selection, window: &Window, cx: &App) -> impl IntoElement + use<> {
    let fact = |name, value: String| row(name, cx).child(div().flex_1().min_w_0().child(value));
    let pair = |a: Pixels, b: Pixels, by| format!("{:.1}{by}{:.1}", a.as_f32(), b.as_f32());
    let places = selection.drawn.as_ref().map(|drawn| {
        let (at, size, content) = (drawn.bounds.origin, drawn.bounds.size, drawn.content_size);
        [
            fact(text::place(), pair(at.x, at.y, ", ")),
            fact(text::size(), pair(size.width, size.height, " × ")),
            fact(text::content(), pair(content.width, content.height, " × ")),
        ]
    });
    let path = selection.id.path.global_id.to_string();
    let extension = cx.global::<State>().extension.as_ref();
    let components = extension.map_or_else(Vec::new, |extension| {
        (extension.components)(selection, window, cx)
    });
    let muted = cx.theme().text_secondary;
    let components = (!components.is_empty()).then(|| {
        let components = components.into_iter().map(|component| {
            div()
                .child(component.name)
                .child(div().text_color(muted).child(component.place))
        });
        row(text::components(), cx).child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(4.))
                .children(components),
        )
    });
    let source = selection.source();
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .children(places.into_iter().flatten())
        .child(fact(text::source(), source.clone()))
        .children((!path.is_empty()).then(|| fact(text::path(), path)))
        .children(components)
        .child(
            div().flex().child(
                Button::new("copy-source", text::copy_source())
                    .small()
                    .icon(IconName::Copy)
                    .on_click(move |_, _, cx| clipboard::write(source.clone(), cx)),
            ),
        )
}

fn row(name: &'static str, cx: &App) -> Div {
    let name = div()
        .flex_none()
        .w(px(LABEL_WIDTH))
        .text_color(cx.theme().text_secondary)
        .child(name);
    div().flex().gap(px(8.)).child(name)
}

fn text_field(field: &Field, drawn: &Drawn, window: &Window, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let input = field.input.read(cx);
    let border = if !input.focus_handle(cx).is_focused(window) {
        transparent_black()
    } else if is_valid(field.value, &input.value(), &drawn.style) {
        theme.accent
    } else {
        theme.danger
    };
    let frame = div()
        .flex_1()
        .min_w_0()
        .h(px(24.))
        .px(px(6.))
        .flex()
        .items_center()
        .rounded(theme.radius_xs)
        .border_1()
        .border_color(border)
        .bg(theme.ink(0.07))
        .cursor_text();
    clipboard::serve(frame, &field.input, cx).child(Input::new(&field.input))
}

/// Whether the text can be written, or is what the field shows for a value that
/// cannot be written as text, such as a gradient.
fn is_valid(value: &TextValue, text: &str, style: &StyleRefinement) -> bool {
    (value.read)(style) == text || (value.write)(&mut style.clone(), text)
}

/// The options side by side. Clicking the current one removes the property.
fn choices(name: &'static str, choice: &'static Choice, drawn: &Drawn, cx: &App) -> Div {
    let theme = cx.theme();
    let current = (choice.read)(&drawn.style);
    let options = choice.names.iter().enumerate().map(|(index, option)| {
        let is_current = current == Some(index);
        div()
            .id(SharedString::from(format!("{name}/{option}")))
            .px(px(6.))
            .py(px(3.))
            .rounded(theme.radius_xs)
            .cursor_pointer()
            .text_color(if is_current {
                theme.text
            } else {
                theme.text_secondary
            })
            .when(is_current, |option| option.bg(theme.ink(0.14)))
            .hover(|option| option.bg(theme.hover))
            .child(*option)
            .on_click(move |_, window, cx| {
                let chosen = (!is_current).then_some(index);
                restyle(|style| (choice.write)(style, chosen), window, cx);
            })
    });
    div().flex().flex_wrap().gap(px(2.)).children(options)
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    use crate::tests::{open_window, step};

    #[gpui::test]
    fn a_field_edits_the_element_until_it_is_restored(cx: &mut TestAppContext) {
        let window = open_window(cx);
        let page = step(window, cx, |window, cx| {
            crate::open(crate::Page::Element, window, cx);
            window.record_inspector_tree(true);
            cx.new(|cx| ElementPage::new(window, cx))
        });
        step(window, cx, |window, cx| {
            let mut nodes = window.inspector_tree().iter();
            let element = nodes.find(|node| node.kind == "Div").expect("an element");
            window.inspect(element.id.clone(), cx);
        });
        let field = page.read_with(cx, |page, _| page.fields.iter().flatten().next().cloned());
        let field = field.expect("a text field");
        let shown = |cx: &mut App| (field.value.read)(&drawn(cx).expect("a drawn element").style);
        let original = step(window, cx, |_, cx| shown(cx));

        step(window, cx, |window, cx| {
            let typed =
                |input: &mut InputState, cx: &mut Context<_>| input.insert("33", window, cx);
            field.input.update(cx, typed);
        });
        assert_eq!(step(window, cx, |_, cx| shown(cx)), "33");
        step(window, cx, restore_style);
        assert_eq!(step(window, cx, |_, cx| shown(cx)), original);
        assert_ne!(original, "33");
    }
}
