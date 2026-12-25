use std::collections::HashSet;
use std::ops::Range;

use gpui::{
    App, Context, ElementId, Entity, InspectorElementId, InspectorNode, IntoElement,
    ListHorizontalSizingBehavior, Render, ScrollStrategy, UniformListScrollHandle, Window, div,
    prelude::*, px, uniform_list,
};
use lapis_ui::{ActiveTheme, Icon, IconName};

use crate::{is_picking, selection};

const ROW_HEIGHT: f32 = 22.;
const INDENT: f32 = 7.;

/// The page with all elements of the window.
#[derive(Default)]
pub struct TreePage {
    /// The elements whose children are hidden.
    folded: HashSet<InspectorElementId>,
    scroll: UniformListScrollHandle,
    /// The selected element that the list was scrolled to.
    revealed: Option<InspectorElementId>,
}

/// An element that is not inside a folded one.
struct Row {
    /// Its place in the tree.
    index: usize,
    is_parent: bool,
    is_folded: bool,
}

impl TreePage {
    fn rows(&self, tree: &[InspectorNode]) -> Vec<Row> {
        let mut rows = Vec::with_capacity(tree.len());
        let mut folded_depth = None;
        for (index, node) in tree.iter().enumerate() {
            if folded_depth.is_some_and(|depth| node.depth > depth) {
                continue;
            }
            let next = tree.get(index + 1);
            let is_folded = node.id.as_ref().is_some_and(|id| self.folded.contains(id));
            folded_depth = is_folded.then_some(node.depth);
            rows.push(Row {
                index,
                is_parent: next.is_some_and(|next| next.depth > node.depth),
                is_folded,
            });
        }
        rows
    }

    /// Unfolds everything around a newly selected element. Returns its place in
    /// the tree, or `None` if it was revealed before or is not in the tree.
    fn reveal(&mut self, selected: &InspectorElementId, tree: &[InspectorNode]) -> Option<usize> {
        if self.revealed.as_ref() == Some(selected) {
            return None;
        }
        let is_selected = |node: &InspectorNode| node.id.as_ref() == Some(selected);
        let index = tree.iter().position(is_selected)?;
        self.revealed = Some(selected.clone());
        let mut depth = tree[index].depth;
        for node in tree[..index].iter().rev() {
            if node.depth < depth {
                depth = node.depth;
                if let Some(id) = &node.id {
                    self.folded.remove(id);
                }
            }
        }
        Some(index)
    }

    fn toggle(&mut self, id: &InspectorElementId, cx: &mut Context<Self>) {
        if !self.folded.remove(id) {
            self.folded.insert(id.clone());
        }
        cx.notify();
    }
}

impl Render for TreePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tree = window.inspector_tree();
        // While picking, the selection changes with every move of the mouse.
        let selected = selection(cx).filter(|_| !is_picking(cx));
        if selected.is_none() {
            self.revealed = None;
        }
        let revealed = selected.and_then(|selected| self.reveal(&selected.id, tree));
        let rows = self.rows(tree);
        if let Some(revealed) = revealed
            && let Some(place) = rows.iter().position(|row| row.index == revealed)
        {
            self.scroll.scroll_to_item(place, ScrollStrategy::Center);
        }
        let count = rows.len();
        // The deepest row is about the widest.
        let deepest = (0..count).max_by_key(|place| tree[rows[*place].index].depth);
        let page = cx.entity();
        let draw = move |places: Range<usize>, window: &mut Window, cx: &mut App| {
            let tree = window.inspector_tree();
            let rows = places.map(|place| {
                let row = &rows[place];
                draw_row(row, &tree[row.index], &page, cx)
            });
            rows.collect::<Vec<_>>()
        };
        let list = uniform_list("tree", count, draw)
            .track_scroll(&self.scroll)
            .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
            .with_width_from_item(deepest)
            .size_full();
        div()
            .id("tree-page")
            .size_full()
            .on_hover(|is_hovered, window, _| {
                if !is_hovered {
                    window.highlight_in_inspector(None);
                }
            })
            .child(list)
    }
}

/// Only elements with an ID can be selected and folded. Others, such as text,
/// have no style of their own.
fn draw_row(
    row: &Row,
    node: &InspectorNode,
    page: &Entity<TreePage>,
    cx: &App,
) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let is_selected = node.id.is_some() && node.id.as_ref() == selection(cx).map(|it| &it.id);
    let arrow = if row.is_folded {
        IconName::ChevronRight
    } else {
        IconName::ChevronDown
    };
    let fold = node.id.clone().filter(|_| row.is_parent).map(|id| {
        let page = page.clone();
        div()
            .id("fold")
            .size_full()
            .flex()
            .items_center()
            .child(Icon::new(arrow).size(px(12.)).color(theme.text_tertiary))
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                page.update(cx, |page, cx| page.toggle(&id, cx));
            })
    });
    let name = node.element_id.as_ref();
    // The number of a view says nothing.
    let name = name.filter(|id| !matches!(id, ElementId::View(_)));
    let bounds = node.bounds;
    let size = format!(
        "{:.0} × {:.0}",
        bounds.size.width.as_f32(),
        bounds.size.height.as_f32()
    );
    div()
        .id(row.index)
        .h(px(ROW_HEIGHT))
        .min_w_full()
        .pl(px(INDENT * node.depth as f32))
        .pr(px(8.))
        .flex()
        .items_center()
        .gap(px(6.))
        .whitespace_nowrap()
        .rounded(theme.radius_xs)
        .when(is_selected, |row| row.bg(theme.accent_soft))
        .when(!is_selected, |row| row.hover(|row| row.bg(theme.hover)))
        .child(div().flex_none().w(px(12.)).h_full().children(fold))
        .child(node.kind)
        .children(name.map(|name| div().text_color(theme.accent).child(name.to_string())))
        .child(div().text_color(theme.text_tertiary).child(size))
        .on_mouse_move(move |_, window, _| window.highlight_in_inspector(Some(bounds)))
        .when_some(node.id.clone(), |row, id| {
            let page = page.clone();
            row.on_click(move |_, window, cx| {
                // The row is visible, so there is no need to scroll to it.
                page.update(cx, |page, _| page.revealed = Some(id.clone()));
                window.inspect(Some(id.clone()), cx);
            })
        })
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    use crate::tests::{open_window, step};

    #[gpui::test]
    fn a_selected_element_is_not_inside_a_folded_one(cx: &mut TestAppContext) {
        let window = open_window(cx);
        step(window, cx, |window, cx| {
            crate::open(crate::Page::Tree, window, cx)
        });
        let tree = step(window, cx, |window, _| window.inspector_tree().to_vec());

        // The view and three elements inside each other.
        let ids: Vec<_> = tree.iter().map(|node| node.id.clone()).collect();
        let [Some(view), Some(outer), Some(_), Some(inner)] = &ids[..] else {
            panic!("{tree:?}");
        };
        let mut page = TreePage::default();
        let shown = |page: &TreePage| page.rows(&tree).len();
        page.folded = HashSet::from([outer.clone(), inner.clone()]);
        assert_eq!(shown(&page), 2);
        assert_eq!(page.reveal(outer, &tree), Some(1));
        assert_eq!(shown(&page), 2);

        assert_eq!(page.reveal(inner, &tree), Some(3));
        assert_eq!(page.reveal(inner, &tree), None);
        assert_eq!(page.folded, HashSet::from([inner.clone()]));

        // Folds stay as they are if the selected element is gone.
        page.folded.insert(view.clone());
        assert_eq!(page.reveal(outer, &tree[..1]), None);
        assert_eq!(shown(&page), 1);
    }
}
