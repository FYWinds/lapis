use gpui::{
    AnyElement, Context, ElementId, Entity, Focusable as _, FontWeight, IntoElement, KeyDownEvent,
    Render, Subscription, Window, WindowControlArea, div, prelude::*, px,
};
use gpui_base::{Presence, spring, transition};
use lapis_ui::metrics::{CAPSULE, FLOAT_GAP, NARROW, PAGE_LEFT, TOP_BAR};
use lapis_ui::{
    ActiveTheme, ButtonVariant, ComponentMeta, ComponentUse, Cover, CoverArt, Glass, IconButton,
    IconName, InputState, ScrollEdge, SearchField, component_meta, motion,
};

use crate::account::AccountCapsule;
use crate::navigator::{self, HEADLINE_COVER, Navigator};
use crate::route::Route;
use crate::search;

static META: ComponentMeta = component_meta!("TopBar");
static HEADLINE: ComponentMeta = component_meta!("CollapsedTitle");

/// Room for the three window buttons.
const END: f32 = 150.;
const GAP: f32 = 10.;

/// The strip along the window's top: a few capsules of glass and nothing
/// behind them. The rest of it moves the window.
pub struct TopBar {
    navigator: Entity<Navigator>,
    search: Entity<InputState>,
    account: Entity<AccountCapsule>,
    _watching: Subscription,
}

impl TopBar {
    pub fn new(navigator: Entity<Navigator>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("搜索音乐、歌手、歌单"));
        search::install(&search, cx);
        Self {
            search,
            account: cx.new(AccountCapsule::new),
            _watching: cx.observe(&navigator, |_, _, cx| cx.notify()),
            navigator,
        }
    }

    pub fn focus_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.search
            .update(cx, |search, cx| search.focus(window, cx));
    }

    /// Enter in the search field; Esc is the field's own.
    fn searching(&self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let search = self.search.read(cx);
        // An input method uses the same keys for itself.
        if event.keystroke.modifiers.modified() || search.is_composing() {
            return;
        }
        if event.keystroke.key == "enter" && !search.value().trim().is_empty() {
            navigator::go(Route::Search, cx);
            window.blur(cx);
            cx.stop_propagation();
        }
    }

    fn arrows(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let navigator = self.navigator.read(cx);
        let (back, forward) = (navigator.can_go_back(), navigator.can_go_forward());
        div()
            .relative()
            .flex_none()
            .occlude()
            .h(px(CAPSULE))
            .px(px(2.))
            .flex()
            .items_center()
            .child(Glass::small(px(CAPSULE / 2.)).pane(cx))
            .child(
                IconButton::new("back", IconName::ChevronLeft)
                    .icon_size(px(18.))
                    .tooltip("后退")
                    .disabled(!back)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.navigator.update(cx, |it, cx| it.go_back(cx));
                    })),
            )
            .child(
                IconButton::new("forward", IconName::ChevronRight)
                    .icon_size(px(18.))
                    .tooltip("前进")
                    .disabled(!forward)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.navigator.update(cx, |it, cx| it.go_forward(cx));
                    })),
            )
    }

    /// The page's title, once it has gone under the bar.
    fn headline(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let page = self.navigator.read(cx).current().clone();
        let titled = page.scroll.is_titled();
        let turns = self.navigator.read(cx).turns();
        let shown = Presence::new(ElementId::from(("headline", turns)), titled)
            .transition(if titled {
                motion::fade()
            } else {
                motion::exit()
            })
            .sample(window, cx);
        let raised = transition(
            ElementId::from(("headline-rise", turns)),
            if titled { 1. } else { 0. },
            motion::grow(),
            window,
            cx,
        );
        if !shown.should_render() {
            return None;
        }
        let headline = (page.headline)(window, cx)?;
        let theme = cx.theme();
        let scroll = page.scroll.clone();
        let (icon, tip) = if headline.playing {
            (IconName::PauseFilled, "暂停")
        } else {
            (IconName::PlayFilled, "播放")
        };
        let play = headline.play.map(|play| {
            IconButton::new("headline-play", icon)
                .variant(ButtonVariant::Primary)
                .size(px(26.))
                .icon_size(px(12.))
                .tooltip(tip)
                .on_click(move |_, window, cx| play(window, cx))
        });
        // Many pages have none, and never get one.
        let bare = matches!(headline.cover, CoverArt::Loading);
        let cover =
            (!bare).then(|| Cover::new(headline.cover, px(HEADLINE_COVER)).radius(theme.radius_sm));
        let capsule = div()
            .relative()
            .top(px(8. * (1. - raised)))
            .opacity(shown.progress)
            .occlude()
            .min_w_0()
            .max_w(px(340.))
            .h(px(CAPSULE))
            .pl(px(6.))
            .pr(px(5.))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(Glass::small(px(CAPSULE / 2.)).pane(cx))
            .child(
                div()
                    .id("headline")
                    .relative()
                    .min_w_0()
                    // Beside a focused search field there may be no room left.
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .cursor_pointer()
                    .on_click(cx.listener(move |_, _, _, cx| {
                        scroll.to_top();
                        cx.notify();
                    }))
                    .children(cover)
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .pr(px(6.))
                            .when(bare, |title| title.pl(px(8.)))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(headline.title.clone()),
                    ),
            )
            .children(play);
        let title = headline.title;
        Some(
            ComponentUse::new(&HEADLINE)
                .text(|| title)
                .tag(capsule)
                .into_any_element(),
        )
    }
}

impl Render for TopBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scroll = self.navigator.read(cx).current().scroll.clone();
        let titled = scroll.is_titled();
        // Next to a page's title a narrow window has no room for a wide field.
        let narrow = titled
            && window.viewport_size().width < px(NARROW)
            && !self.search.read(cx).focus_handle(cx).is_focused(window);
        let width = spring(
            "search-width",
            if narrow { 176. } else { 300. },
            motion::quick(),
            window,
            cx,
        );
        let headline = self.headline(window, cx);
        let arrows = self.arrows(cx);

        let under = scroll.is_under();
        let bar = div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(TOP_BAR))
            .child(
                div()
                    .id("drag")
                    .absolute()
                    .inset_0()
                    .window_control_area(WindowControlArea::Drag),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .pl(px(PAGE_LEFT + FLOAT_GAP + 4.))
                    .pr(px(END))
                    .flex()
                    .items_center()
                    .gap(px(GAP))
                    .child(arrows)
                    .child(
                        div()
                            .flex_none()
                            .occlude()
                            .w(px(width))
                            .capture_key_down(cx.listener(|this, event, window, cx| {
                                this.searching(event, window, cx);
                            }))
                            .child(SearchField::new("search", &self.search).glass()),
                    )
                    .children(headline)
                    .child(div().flex_1())
                    .child(div().flex_none().occlude().child(self.account.clone())),
            );
        div()
            .child(ScrollEdge::new(under).headed(scroll.is_headed()))
            .child(ComponentUse::new(&META).tag(bar))
    }
}
