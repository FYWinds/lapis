use gpui::{
    AnyElement, App, Context, ElementId, Entity, Focusable as _, FontWeight, IntoElement, Render,
    Subscription, Window, WindowControlArea, div, prelude::*, px,
};
use gpui_base::{Presence, spring, transition};
use lapis_ui::metrics::{CAPSULE, FLOAT_GAP, NARROW, PAGE_LEFT, TOP_BAR};
use lapis_ui::{
    ActiveTheme, ButtonVariant, ComponentMeta, ComponentUse, Cover, CoverArt, Glass, GlassButton,
    Icon, IconButton, IconName, InputState, ScrollEdge, component_meta, motion, window_size,
};

use crate::messages;
use crate::search::SearchPanel;
use crate::services::services;
use crate::shell::account::AccountCapsule;
use crate::shell::navigator::{HEADLINE_COVER, Navigator};
use crate::text::{common, shell as text};

static META: ComponentMeta = component_meta!("TopBar");
static HEADLINE: ComponentMeta = component_meta!("CollapsedTitle");

/// Space for the three window buttons.
const END: f32 = 150.;
const GAP: f32 = 10.;
/// Minimum width of the search field, once there is no space for the title
/// either.
const LEAST: f32 = 120.;

/// The strip along the top of the window: a few glass capsules without a
/// background. Dragging it anywhere else moves the window.
pub struct TopBar {
    navigator: Entity<Navigator>,
    search: Entity<InputState>,
    panel: Entity<SearchPanel>,
    account: Entity<AccountCapsule>,
    _watching: [Subscription; 3],
}

impl TopBar {
    pub fn new(navigator: Entity<Navigator>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(text::search_hint()));
        let panel = cx.new(|cx| SearchPanel::new(&search, &navigator, window, cx));
        let network = services(cx).network.clone();
        let inbox = services(cx).inbox.clone();
        Self {
            search,
            panel,
            account: cx.new(AccountCapsule::new),
            _watching: [
                cx.observe(&navigator, |_, _, cx| cx.notify()),
                cx.observe(&network, |_, _, cx| cx.notify()),
                cx.observe(&inbox, |_, _, cx| cx.notify()),
            ],
            navigator,
        }
    }

    pub fn search_panel(&self) -> &Entity<SearchPanel> {
        &self.panel
    }

    pub fn focus_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.panel.update(cx, |panel, cx| panel.focus(window, cx));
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
                    .tooltip(text::back())
                    .disabled(!back)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.navigator.update(cx, |it, cx| it.go_back(cx));
                    })),
            )
            .child(
                IconButton::new("forward", IconName::ChevronRight)
                    .icon_size(px(18.))
                    .tooltip(text::forward())
                    .disabled(!forward)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.navigator.update(cx, |it, cx| it.go_forward(cx));
                    })),
            )
    }

    /// The page's title, once it has scrolled under the bar.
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
        let scroll = page.scroll.clone();
        let (icon, tip) = if headline.playing {
            (IconName::PauseFilled, common::pause())
        } else {
            (IconName::PlayFilled, common::play())
        };
        let play = headline.play.map(|play| {
            IconButton::new("headline-play", icon)
                .variant(ButtonVariant::Primary)
                .size(px(26.))
                .icon_size(px(12.))
                .tooltip(tip)
                .on_click(move |_, window, cx| play(window, cx))
        });
        // Many pages have no cover and stay at `Loading`.
        let bare = matches!(headline.cover, CoverArt::Loading);
        // Fully rounded to match the end of the capsule.
        let cover = (!bare).then(|| {
            Cover::new(headline.cover, px(HEADLINE_COVER)).radius(px(HEADLINE_COVER / 2.))
        });
        let mut capsule = div()
            .relative()
            .top(px(8. * (1. - raised)))
            .opacity(shown.progress)
            .occlude()
            .min_w_0()
            .max_w(px(340.))
            .h(px(CAPSULE))
            .px(px(5.))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(Glass::small(px(CAPSULE / 2.)).pane(cx))
            .child(
                div()
                    .id("headline")
                    .relative()
                    .min_w_0()
                    // Next to a focused search field there may be no space left.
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
        // Gives way before the search field does.
        capsule.style().flex_shrink = Some(100.);
        let title = headline.title;
        Some(
            ComponentUse::new(&HEADLINE)
                .text(|| title.text().clone())
                .tag(capsule)
                .into_any_element(),
        )
    }
}

/// Shows that there is no network, since cached pages look the same as fresh
/// ones. Clicking it retries immediately.
fn offline(cx: &App) -> Option<impl IntoElement + use<>> {
    if !services(cx).network.read(cx).is_offline() {
        return None;
    }
    let theme = cx.theme();
    let capsule = GlassButton::new("offline", px(CAPSULE / 2.))
        .h(px(CAPSULE))
        .px(px(12.))
        .flex()
        .items_center()
        .gap(px(6.))
        .text_color(theme.text_secondary)
        .child(Icon::new(IconName::WifiOff).color(theme.danger))
        .child(common::no_network())
        .on_click(|_, _, cx| {
            let answer = services(cx).ask(|it| it.refresh_account());
            cx.background_spawn(async move { drop(answer.await) })
                .detach();
        });
    Some(div().flex_none().occlude().child(capsule))
}

impl Render for TopBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scroll = self.navigator.read(cx).current().scroll.clone();
        let titled = scroll.is_titled();
        // A narrow window has no space for a wide search field next to the
        // page's title.
        let narrow = titled
            && window_size(window, cx).width < px(NARROW)
            && !self.search.read(cx).focus_handle(cx).is_focused(window);
        let width = spring(
            "search-width",
            if narrow { 130. } else { 300. },
            motion::quick(),
            window,
            cx,
        );
        let field = SearchPanel::draw_field(&self.panel, window, cx);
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
                    .child(div().min_w(px(LEAST)).occlude().w(px(width)).child(field))
                    .children(headline)
                    .child(div().flex_1())
                    .children(offline(cx))
                    .children(messages::button(cx))
                    .child(div().flex_none().occlude().child(self.account.clone())),
            );
        div()
            .child(ScrollEdge::new(under).headed(scroll.is_headed()))
            .child(ComponentUse::new(&META).tag(bar))
    }
}
