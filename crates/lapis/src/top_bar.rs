use gpui::{
    AnyElement, Context, ElementId, Entity, Focusable as _, FontWeight, IntoElement, Render,
    SharedString, Subscription, Window, WindowControlArea, div, prelude::*, px,
};
use gpui_base::{Presence, spring};
use lapis_model::Membership;
use lapis_ui::metrics::{CAPSULE, FLOAT_GAP, NARROW, PAGE_LEFT, TOP_BAR};
use lapis_ui::{
    ActiveTheme, AppearanceMode, Avatar, Badge, BadgeTone, ButtonVariant, ComponentMeta,
    ComponentUse, ConfirmDialog, Cover, DropdownMenu, Glass, GlassButton, IconButton, IconName,
    InputState, Menu, MenuItem, ScrollEdge, SearchField, component_meta, motion,
};

use crate::navigator::{self, HEADLINE_COVER, Navigator};
use crate::services::{self, services};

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
    leaving: bool,
    _watching: [Subscription; 2],
}

impl TopBar {
    pub fn new(navigator: Entity<Navigator>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let library = services(cx).library.clone();
        Self {
            search: cx.new(|cx| InputState::new(window, cx).placeholder("搜索音乐、歌手、歌单")),
            leaving: false,
            _watching: [
                cx.observe(&navigator, |_, _, cx| cx.notify()),
                cx.observe(&library, |_, _, cx| cx.notify()),
            ],
            navigator,
        }
    }

    pub fn focus_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.search
            .update(cx, |search, cx| search.focus(window, cx));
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
                motion::enter()
            } else {
                motion::exit()
            })
            .sample(window, cx);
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
        let capsule = div()
            .relative()
            .top(px(8. * (1. - shown.progress)))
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
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .cursor_pointer()
                    .on_click(cx.listener(move |_, _, _, cx| {
                        scroll.to_top();
                        cx.notify();
                    }))
                    .child(Cover::new(headline.cover, px(HEADLINE_COVER)).radius(theme.radius_sm))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .pr(px(6.))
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

    fn account(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let user = services(cx).library.read(cx).user().cloned();
        let theme = cx.theme();
        let capsule = GlassButton::new("account", px(CAPSULE / 2.))
            .h(px(CAPSULE))
            .pl(px(6.))
            .pr(px(12.))
            .flex()
            .items_center()
            .gap(px(8.))
            .text_color(theme.text_on_glass);
        let signed_in = user.is_some();
        let capsule = match user {
            Some(account) => {
                let name = SharedString::from(account.user.name.clone());
                capsule
                    .child(Avatar::new(px(24.)).name(name.clone()))
                    .child(div().max_w(px(96.)).truncate().child(name))
                    .children(
                        (account.membership != Membership::None)
                            .then(|| Badge::new("会员").tone(BadgeTone::Accent)),
                    )
            }
            None => capsule.child(Avatar::new(px(24.))).child("未登录"),
        };
        let this = cx.entity().downgrade();
        let menu =
            DropdownMenu::new("account-menu", capsule, move |_, cx| {
                let mode = cx.theme().mode;
                let modes = AppearanceMode::ALL
                    .iter()
                    .fold(Menu::new(), |menu, &choice| {
                        menu.item(
                            MenuItem::new(choice.name())
                                .chosen(choice == mode)
                                .on_select(move |_, cx| set_appearance(choice, cx)),
                        )
                    });
                let menu = Menu::new().item(
                    MenuItem::new("深浅色")
                        .icon(match mode {
                            AppearanceMode::System => IconName::Monitor,
                            AppearanceMode::Dark => IconName::Moon,
                            AppearanceMode::Light => IconName::Sun,
                        })
                        .submenu(modes),
                );
                if !signed_in {
                    return menu;
                }
                let this = this.clone();
                menu.separator()
                    .item(MenuItem::new("退出登录").icon(IconName::LogOut).on_select(
                        move |_, cx| {
                            let _ = this.update(cx, |this, cx| {
                                this.leaving = true;
                                cx.notify();
                            });
                        },
                    ))
            });
        div().flex_none().occlude().child(menu)
    }
}

#[cfg(feature = "devtools")]
fn set_appearance(mode: AppearanceMode, cx: &mut gpui::App) {
    lapis_devtools::set_appearance_mode(cx, mode);
}

#[cfg(not(feature = "devtools"))]
fn set_appearance(mode: AppearanceMode, cx: &mut gpui::App) {
    lapis_ui::set_appearance_mode(cx, mode);
}

/// Forgets the session and everything that came with it.
fn sign_out(cx: &mut gpui::App) {
    let answer = services(cx).backend.sign_out();
    cx.spawn(async move |cx| {
        // It is forgotten here even if the service was not told.
        let _ = answer.await;
        cx.update(|cx| {
            services::reload(cx);
            navigator::restart(cx);
        });
    })
    .detach();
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
        let (arrows, account) = (self.arrows(cx), self.account(cx));

        let this = cx.entity().downgrade();
        let close = this.clone();
        let dialog = ConfirmDialog::new("sign-out", self.leaving)
            .title("退出登录？")
            .description("设置留在这台电脑上，歌单和收藏下次登录还在。")
            .confirm_label("退出登录")
            .on_confirm(|_, cx| sign_out(cx))
            .on_close(move |_, cx| {
                let _ = close.update(cx, |this, cx| {
                    this.leaving = false;
                    cx.notify();
                });
            });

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
                            .child(SearchField::new("search", &self.search).glass()),
                    )
                    .children(headline)
                    .child(div().flex_1())
                    .child(account),
            );
        div()
            .child(ScrollEdge::new(under).headed(scroll.is_headed()))
            .child(ComponentUse::new(&META).tag(bar))
            .child(dialog)
    }
}
