use gpui::{AnyView, Context, Entity, IntoElement, Render, Window, div, prelude::*, px};
use lapis_ui::{ActiveTheme, IconButton, IconName, Tabs};

use crate::element_page::ElementPage;
use crate::frames_page::FramesPage;
use crate::text::{element, frames};
use crate::{Page, State};

/// The contents of the panel: a tab for each page.
pub struct Panel {
    element: Entity<ElementPage>,
    frames: Entity<FramesPage>,
    extension: Option<AnyView>,
}

impl Panel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let extension = cx.global::<State>().extension.as_ref();
        let extension = extension.map(|extension| extension.page);
        Self {
            element: cx.new(|cx| ElementPage::new(window, cx)),
            frames: cx.new(|_| FramesPage::new()),
            extension: extension.map(|page| page(window, cx)),
        }
    }

    /// Call when a page is shown, or with `None` when the panel is closed.
    pub fn show(&mut self, page: Option<Page>, window: &mut Window, cx: &mut Context<Self>) {
        self.frames.update(cx, |frames, cx| {
            frames.watch(page == Some(Page::Frames), window, cx);
        });
        cx.notify();
    }
}

impl Render for Panel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let State {
            page, extension, ..
        } = cx.global();
        let content = match page {
            Page::Element => Some(self.element.clone().into()),
            Page::Frames => Some(self.frames.clone().into()),
            Page::Extension => self.extension.clone(),
        };
        let tabs = [
            Some((Page::Element, element::page().into())),
            Some((Page::Frames, frames::page().into())),
            extension
                .as_ref()
                .map(|extension| (Page::Extension, extension.title.clone())),
        ];
        let theme = cx.theme();
        let header = div()
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .px(px(12.))
            .pt(px(6.))
            .child(
                Tabs::new("pages", *page)
                    .items(tabs.into_iter().flatten())
                    .on_change(crate::open),
            )
            .child(
                IconButton::new("close", IconName::X)
                    .on_click(|_, window, cx| crate::close(window, cx)),
            );
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.sidebar)
            .border_l_1()
            .border_color(theme.border)
            .text_color(theme.text)
            .text_size(theme.text_small)
            .font(theme.font())
            .child(header)
            .child(
                div()
                    .id(("page", *page as usize))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(12.))
                    .children(content),
            )
    }
}
