//! The first start: a welcome, then four steps with one choice each, all of
//! which can be skipped. What is chosen counts at once, as it does in the
//! settings, from where the whole of it can be gone through again.

mod choices;
mod folders;
mod look;
mod pictures;
mod preview;
mod record;
mod stone;

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, BoxShadow, ClickEvent, Context, Div, Effect, Entity, EventEmitter, FontWeight,
    Global, IntoElement, Pixels, Render, RenderImage, SharedString, Size, Subscription, Task,
    WeakEntity, Window, black, div, point, prelude::*, px, relative, with_effect,
};
use gpui_base::{Easing, Transition};
use lapis_model::Account;
use lapis_store::Settings;
use lapis_store::settings::Home;
use lapis_ui::metrics::{LOW, TOP_BAR};
use lapis_ui::{
    ActiveTheme, ArcLight, Button, ButtonVariant, ComponentMeta, ComponentUse, Icon, IconName,
    Takeover, component_meta, focus, focus_ring, motion,
};

use self::folders::Folders;
use self::pictures::Pictures;
use self::preview::Preview;
use crate::account::avatar;
use crate::login::{self, CodeLogin, SignedIn};
use crate::navigator;
use crate::route::Route;
use crate::services::services;
use crate::settings;

static META: ComponentMeta = component_meta!("Onboarding");

/// How long the old words take to go when one goes on, and the new to come.
const OUT: Duration = Duration::from_millis(130);
const IN: Duration = Duration::from_millis(440);
/// What stands beside the words comes this much later, and so on.
const APART: Duration = Duration::from_millis(40);
/// The words of the first page rise one after the other.
const RISE: Duration = Duration::from_millis(800);
const RISE_AFTER: u64 = 260;
const RISE_APART: u64 = 90;
/// From the last click to the application.
const LEAVES: Duration = Duration::from_millis(280);
const WORDS_LEAVE: Duration = Duration::from_millis(180);
/// How long the whole window takes to change from one to the other.
const FADES: Duration = Duration::from_millis(180);

/// How high a line of words is, by their size.
const LINE: f32 = 1.4;

fn timed(length: Duration, easing: Easing) -> Transition {
    Transition::new(motion::paced(length)).easing(easing)
}

/// Changes the settings. Who goes by them hears of it.
fn change(cx: &App, change: impl FnOnce(&mut Settings)) {
    services(cx).engine.preferences().update(change);
}

/// As they are now. What the interface was told may be a moment older.
fn now(cx: &App) -> Arc<Settings> {
    services(cx).engine.preferences().get()
}

struct Installed(WeakEntity<Onboarding>);

impl Global for Installed {}

/// Goes through it once more, with everything as it is now.
#[allow(dead_code, reason = "the settings that lead here come later")]
pub fn open_again(cx: &mut App) {
    settings::close(cx);
    with_layer(cx, |this, window, cx| this.open(true, window, cx));
}

/// Whether it has the window now.
pub fn is_open(cx: &App) -> bool {
    let layer = cx.try_global::<Installed>().and_then(|it| it.0.upgrade());
    layer.is_some_and(|layer| layer.read(cx).tour.is_some())
}

/// Does something in the main window that nobody would see now: as soon as
/// this is over, or at once.
pub fn after(cx: &mut App, then: impl FnOnce(&mut App) + 'static) {
    let layer = cx.try_global::<Installed>().and_then(|it| it.0.upgrade());
    match layer.filter(|layer| layer.read(cx).tour.is_some()) {
        Some(layer) => layer.update(cx, |this, _| this.after.push(Box::new(then))),
        None => then(cx),
    }
}

fn with_layer(
    cx: &mut App,
    then: impl FnOnce(&mut Onboarding, &mut Window, &mut Context<Onboarding>) + 'static,
) {
    navigator::in_window(cx, |window, cx| {
        let layer = cx.try_global::<Installed>().map(|it| it.0.clone());
        if let Some(layer) = layer {
            let _ = layer.update(cx, |this, cx| then(this, window, cx));
        }
    });
}

type Later = Box<dyn FnOnce(&mut App)>;

/// Lies over everything else, and is nothing most of the time.
pub struct Onboarding {
    tour: Option<(Entity<Tour>, Subscription)>,
    after: Vec<Later>,
}

impl Onboarding {
    /// It is there from the first frame on if nobody has seen it yet.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.set_global(Installed(cx.weak_entity()));
        let mut this = Self {
            tour: None,
            after: Vec::new(),
        };
        if !now(cx).remembered.welcomed {
            this.open(false, window, cx);
        }
        this
    }

    fn open(&mut self, again: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.tour.is_some() {
            return;
        }
        ArcLight::prepare(window, cx);
        let tour = cx.new(|cx| Tour::new(again, cx));
        let gone = cx.subscribe(&tour, |this, _, _: &Gone, cx| {
            this.tour = None;
            for then in this.after.drain(..) {
                cx.defer(then);
            }
            cx.notify();
        });
        self.tour = Some((tour, gone));
        cx.notify();
    }
}

impl Render for Onboarding {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .absolute()
            .children(self.tour.as_ref().map(|(tour, _)| tour.clone()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Welcome,
    Login,
    Look,
    Record,
    Local,
}

impl Step {
    /// Those that have a name at the top.
    const NAMED: [(Self, &str); 4] = [
        (Self::Login, "登录"),
        (Self::Look, "外观"),
        (Self::Record, "播放记录"),
        (Self::Local, "本地音乐"),
    ];

    fn before(self) -> Self {
        match self {
            Self::Welcome | Self::Login => Self::Welcome,
            Self::Look => Self::Login,
            Self::Record => Self::Look,
            Self::Local => Self::Record,
        }
    }

    /// `None` after the last one.
    fn next(self) -> Option<Self> {
        match self {
            Self::Welcome => Some(Self::Login),
            Self::Login => Some(Self::Look),
            Self::Look => Some(Self::Record),
            Self::Record => Some(Self::Local),
            Self::Local => None,
        }
    }
}

/// Where everything is, by the size of the window.
#[derive(Clone, Copy)]
struct Place {
    width: f32,
    height: f32,
    left: f32,
    /// How wide the words are.
    words: f32,
}

impl Place {
    fn new(window: Size<Pixels>) -> Self {
        let (width, height) = (window.width.as_f32(), window.height.as_f32());
        Self {
            width,
            height,
            left: 0.05 * width,
            words: (0.36 * width).clamp(340., 460.),
        }
    }

    /// Too low for three rows of pictures.
    fn is_low(self) -> bool {
        self.height <= LOW
    }

    /// How wide what stands beside the words may be.
    fn stage(self) -> f32 {
        0.49 * self.width
    }
}

/// From one step to another.
#[derive(Clone, Copy)]
struct Turn {
    forward: bool,
    /// The new one is coming; until then the old one goes.
    comes: bool,
    since: Instant,
}

/// What the step for the account is about.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Whose {
    /// Whoever is signed in stays.
    Kept,
    /// Nobody is, and the code is there.
    Wanted,
    /// Somebody of this name is, and may be replaced by whoever scans the code.
    Changing(SharedString),
}

/// The layer that held this may let go of it.
struct Gone;

/// One time through.
struct Tour {
    /// Not the first time.
    again: bool,
    step: Step,
    /// The one on screen. It is still the last one for a moment.
    shown: Step,
    turn: Option<Turn>,
    turning: Task<()>,
    /// When it was drawn for the first time.
    came: Option<Instant>,
    /// When it was over, and when the application began to show.
    left: Option<Instant>,
    closed: Option<Instant>,
    home: Home,
    stone: Option<(Arc<RenderImage>, Instant)>,
    pictures: Option<Pictures>,
    code: Entity<CodeLogin>,
    account: Whose,
    preview: Preview,
    folders: Folders,
    _watching: [Subscription; 4],
    _loading: [Task<()>; 3],
}

impl EventEmitter<Gone> for Tour {}

impl Tour {
    fn new(again: bool, cx: &mut Context<Self>) -> Self {
        let code = cx.new(|_| CodeLogin::new());
        let (library, settings) = {
            let services = services(cx);
            (services.library.clone(), services.settings.clone())
        };
        let stone = cx.background_spawn(async { stone::load() });
        let pictures = cx.background_spawn(async { Pictures::draw() });
        let mut changed = services(cx).engine.watch_local();
        cx.on_release(|this, cx| this.let_go(cx)).detach();
        Self {
            again,
            step: Step::Welcome,
            shown: Step::Welcome,
            turn: None,
            turning: Task::ready(()),
            came: None,
            left: None,
            closed: None,
            home: now(cx).appearance.home,
            stone: None,
            pictures: None,
            account: Whose::Kept,
            preview: Preview::new(),
            folders: Folders::new(cx),
            _watching: [
                cx.observe(&settings, |_, _, cx| cx.notify()),
                cx.observe(&library, |this, _, cx| this.account_changed(cx)),
                cx.observe(&code, |_, _, cx| cx.notify()),
                cx.subscribe(&code, |this, _, _: &SignedIn, cx| {
                    if this.step == Step::Login {
                        this.go(Step::Look, cx);
                    }
                }),
            ],
            _loading: [
                cx.spawn(async move |this, cx| {
                    let stone = stone.await;
                    let _ = this.update(cx, |this, cx| {
                        this.stone = stone.map(|stone| (stone, Instant::now()));
                        cx.notify();
                    });
                }),
                cx.spawn(async move |this, cx| {
                    let pictures = pictures.await;
                    let _ = this.update(cx, |this, cx| {
                        this.pictures = Some(pictures);
                        cx.notify();
                    });
                }),
                cx.spawn(async move |this, cx| {
                    let follow = |this: &mut Self, cx: &mut Context<Self>| {
                        this.folders.follow(cx);
                        cx.notify();
                    };
                    while changed.changed().await && this.update(cx, follow).is_ok() {}
                }),
            ],
            code,
        }
    }

    /// The pictures take room on the graphics card until they are given up.
    fn let_go(&mut self, cx: &mut App) {
        let stone = self.stone.take().map(|(stone, _)| stone);
        let pictures = self.pictures.take().map(Pictures::into_all);
        for picture in stone.into_iter().chain(pictures.into_iter().flatten()) {
            cx.drop_image(picture, None);
        }
    }

    fn user(cx: &App) -> Option<&Account> {
        services(cx).library.read(cx).user()
    }

    fn go(&mut self, step: Step, cx: &mut Context<Self>) {
        if step == self.step || self.left.is_some() {
            return;
        }
        let forward = step as usize > self.step as usize;
        self.step = step;
        let turn = move |comes| Turn {
            forward,
            comes,
            since: Instant::now(),
        };
        self.turn = Some(turn(false));
        let length = if cx.reduce_motion() {
            Duration::ZERO
        } else {
            motion::paced(OUT)
        };
        self.turning = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(length).await;
            let _ = this.update(cx, |this, cx| {
                this.turn = Some(turn(true));
                this.shown = step;
                this.arrive(cx);
                cx.notify();
            });
        });
        cx.notify();
    }

    fn arrive(&mut self, cx: &mut Context<Self>) {
        self.account = Whose::Kept;
        self.code.update(cx, |code, _| code.stop());
        if self.shown == Step::Login && Self::user(cx).is_none() {
            self.ask_for(Whose::Wanted, cx);
        }
    }

    fn ask_for(&mut self, account: Whose, cx: &mut Context<Self>) {
        self.code.update(cx, |code, cx| match account {
            Whose::Kept => code.stop(),
            Whose::Wanted | Whose::Changing(_) => code.start(cx),
        });
        self.account = account;
        cx.notify();
    }

    /// Somebody was signed in, here or not, or no longer is.
    fn account_changed(&mut self, cx: &mut Context<Self>) {
        if self.shown == Step::Login && self.account != Whose::Wanted && Self::user(cx).is_none() {
            self.ask_for(Whose::Wanted, cx);
        }
        cx.notify();
    }

    fn go_on(&mut self, cx: &mut Context<Self>) {
        // Whoever changes their mind about the account stays on the step.
        if self.shown == Step::Login
            && matches!(self.account, Whose::Changing(_))
            && !self.code.read(cx).is_done()
        {
            return self.ask_for(Whose::Kept, cx);
        }
        match self.step.next() {
            Some(next) => self.go(next, cx),
            None => self.finish(cx),
        }
    }

    /// The words go, the stone comes towards the user, and the application is
    /// behind it.
    fn finish(&mut self, cx: &mut Context<Self>) {
        if self.left.is_some() {
            return;
        }
        self.left = Some(Instant::now());
        change(cx, |settings| settings.remembered.welcomed = true);
        // Again, one comes back to where one was, unless there is something
        // new to see.
        if !self.again || now(cx).appearance.home != self.home {
            let is_there = navigator::installed(cx)
                .is_some_and(|it| it.read(cx).current().route == Route::Home);
            if !is_there {
                navigator::go(Route::Home, cx);
            }
        }
        self.close(LEAVES, cx);
    }

    /// Only possible the second time. What was changed stays.
    fn quit(&mut self, cx: &mut Context<Self>) {
        if self.again && self.left.is_none() {
            self.left = Some(Instant::now());
            self.close(Duration::ZERO, cx);
        }
    }

    fn close(&mut self, wait: Duration, cx: &mut Context<Self>) {
        self.code.update(cx, |code, _| code.stop());
        let (wait, fades) = if cx.reduce_motion() {
            (Duration::ZERO, Duration::ZERO)
        } else {
            (motion::paced(wait), motion::paced(FADES))
        };
        self.turning = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |this, cx| {
                this.closed = Some(Instant::now());
                cx.notify();
            });
            cx.background_executor().timer(fades).await;
            let _ = this.update(cx, |_, cx| cx.emit(Gone));
        });
        cx.notify();
    }

    // What it looks like.

    /// Lays something in place that changes with the step, on its way there or
    /// away. `order` is which of them it is.
    fn moving(
        &self,
        part: Div,
        order: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(turn) = self.turn else {
            return part.into_any_element();
        };
        let side = if turn.forward { 1. } else { -1. };
        let (opacity, off) = if turn.comes {
            let since = turn.since + motion::paced(APART * order);
            let come = motion::since(since, IN, motion::EMPHASIZED_OUT, window, cx);
            (come, 26. * side * (1. - come))
        } else {
            let gone = motion::since(turn.since, OUT, Easing::Linear, window, cx);
            (1. - gone, -14. * side * gone)
        };
        if opacity >= 1. && off == 0. {
            return part.into_any_element();
        }
        let effect = Effect::new()
            .opacity(opacity)
            .translate(point(px(off), px(0.)));
        with_effect(part, effect).into_any_element()
    }

    /// Rises to its place on the first page. `order` is which of them it is.
    fn rising(
        &self,
        part: Div,
        order: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let after = Duration::from_millis(RISE_AFTER + order * RISE_APART);
        let since = self.came.unwrap_or_else(Instant::now) + motion::paced(after);
        let come = motion::since(since, RISE, motion::EMPHASIZED_OUT, window, cx);
        if come >= 1. {
            return part.into_any_element();
        }
        let effect = Effect::new()
            .opacity(come)
            .translate(point(px(0.), px(18. * (1. - come))));
        with_effect(part, effect).into_any_element()
    }

    fn top(
        &self,
        place: Place,
        opacity: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let is_first = self.step == Step::Welcome;
        let shown = gpui_base::transition(
            "top",
            if is_first { 0. } else { 1. },
            motion::enter(),
            window,
            cx,
        );
        let names = Step::NAMED.map(|(step, name)| self.name(step, name, window, cx));
        let theme = cx.theme();
        let logo = div()
            .size(px(26.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(theme.radius_md)
            .bg(theme.accent)
            .child(
                Icon::new(IconName::AudioLines)
                    .size(px(15.))
                    .color(theme.on_accent),
            );
        let top = div()
            .absolute()
            .left(px(place.left))
            .top_0()
            .h(px(TOP_BAR))
            .flex()
            .items_center()
            .gap(px(9.))
            .opacity(shown * opacity)
            .child(logo)
            .child(
                div()
                    .text_size(theme.text_of(14.))
                    .font_weight(FontWeight::BOLD)
                    .child("lapis"),
            )
            .child(div().ml(px(22.)).flex().children(names));
        (shown > 0.).then_some(top)
    }

    fn name(
        &self,
        step: Step,
        name: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let handle = window
            .use_keyed_state(("step-focus", step as usize), cx, |_, cx| cx.focus_handle())
            .read(cx)
            .clone()
            .tab_stop(true);
        let ring = focus_ring(&handle, px(14.), window, cx);
        let is_now = step == self.step;
        let is_done = (step as usize) < self.step as usize;
        let theme = cx.theme();
        let color = if is_now {
            theme.text
        } else if is_done {
            theme.text_secondary
        } else {
            theme.text_tertiary
        };
        let (lit, hover) = (theme.text, theme.hover);
        div()
            .id(("step", step as usize))
            .relative()
            .h(px(28.))
            .px(px(10.))
            .flex()
            .items_center()
            .rounded_full()
            .cursor_pointer()
            // Over the part of the title bar that moves the window.
            .occlude()
            .text_size(theme.text_small)
            .text_color(color)
            .when(is_now, |name| name.font_weight(FontWeight::SEMIBOLD))
            .hover(move |style| style.text_color(lit).bg(hover))
            .track_focus(&handle)
            .key_context(focus::PRESSED)
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.go(step, cx)))
            .child(name)
            .children(ring)
    }

    /// The words of the step.
    fn words(
        &mut self,
        place: Place,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        match self.shown {
            Step::Welcome => self.welcome(place, window, cx),
            Step::Login => self.login_words(cx),
            Step::Look => self.look_words(place, window, cx),
            Step::Record => self.record_words(window, cx),
            Step::Local => self.local_words(place, window, cx),
        }
    }

    /// What stands beside them, over the stone.
    fn stage(
        &mut self,
        place: Place,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        match self.shown {
            Step::Welcome => None,
            Step::Login => Some(self.login_stage(window, cx)),
            Step::Look => Some(self.look_stage(place, window, cx)),
            Step::Record => Some(self.record_stage(place, window, cx)),
            Step::Local => Some(self.local_stage(place, window, cx)),
        }
    }

    fn welcome(
        &self,
        place: Place,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme();
        let size = (0.09 * place.width).clamp(76., 132.);
        // The letters stand closer together than the font has them.
        let name = div()
            .ml(px(-4.))
            .mb(px(2.))
            .flex()
            .font_family("Segoe UI Variable Display")
            .text_size(px(size))
            .line_height(relative(1.1))
            .font_weight(FontWeight::BOLD)
            .children(
                ["l", "a", "p", "i", "s"]
                    .map(|letter| div().flex_none().mr(px(-0.045 * size)).child(letter)),
            );
        let line = div()
            .mt(px(14.))
            .text_size(theme.text_of((0.016 * place.width).clamp(16., 21.)))
            .line_height(relative(1.65))
            .text_color(theme.text_secondary)
            .child("在电脑上听网易云音乐");
        let start = Button::new("start", "开始")
            .large()
            .icon_after(IconName::ArrowRight)
            .variant(ButtonVariant::Primary)
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.go_on(cx)));
        let skip = (!self.again).then(|| {
            Button::new("skip-all", "直接进去")
                .large()
                .variant(ButtonVariant::Ghost)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.finish(cx)))
        });
        let buttons = div()
            .mt(px(34.))
            .flex()
            .gap(px(8.))
            .child(start)
            .children(skip);
        vec![
            self.rising(name, 0, window, cx),
            self.rising(line, 1, window, cx),
            self.rising(buttons, 2, window, cx),
        ]
    }

    fn login_words(&self, cx: &App) -> Vec<AnyElement> {
        let user = Self::user(cx).map(|account| SharedString::from(account.user.name.clone()));
        match (&self.account, user) {
            (Whose::Changing(user), _) => {
                let words = format!("用另一个账号扫码。登录成功后才会换，之前还是 {user}。");
                vec![title("换个账号", cx), text(words, cx)]
            }
            (Whose::Kept, Some(user)) => {
                let words = if self.again {
                    "现在登录的就是这个账号。"
                } else {
                    "你的歌单、收藏和喜欢的歌会出现在 lapis 里。"
                };
                vec![title(format!("你好，{user}"), cx), text(words, cx)]
            }
            _ => vec![
                title("登录", cx),
                text(
                    "用网易云音乐的账号。登录后，你的歌单、收藏和喜欢的歌会出现在这里。",
                    cx,
                ),
                aside("不登录也能搜索、听歌、看排行榜，放本地音乐。", cx),
            ],
        }
    }

    fn login_stage(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let user = Self::user(cx).filter(|_| self.account == Whose::Kept);
        let content = match user.map(|account| account.user.clone()) {
            Some(user) => {
                let picture = avatar(&user, 92., window, cx);
                let name = SharedString::from(user.name);
                let whose = Whose::Changing(name.clone());
                let change = login::link(
                    "change-account",
                    "换个账号",
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.ask_for(whose.clone(), cx);
                    }),
                    window,
                    cx,
                );
                div()
                    .max_w(px(244.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(8.))
                    .child(picture)
                    .child(
                        div()
                            .mt(px(8.))
                            .max_w_full()
                            .truncate()
                            .text_size(cx.theme().text_section)
                            .font_weight(FontWeight::BOLD)
                            .child(name),
                    )
                    .child(change)
                    .into_any_element()
            }
            None => div()
                .pt(px(22.))
                .child(self.code.clone())
                .into_any_element(),
        };
        card(cx)
            .w(px(292.))
            .h(px(330.))
            .flex()
            .items_center()
            .justify_center()
            .child(content)
            .into_any_element()
    }

    fn foot(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (label, goes_on) = match self.shown {
            Step::Welcome => {
                let theme = cx.theme();
                let words = div()
                    .flex()
                    .flex_col()
                    .text_size(theme.text_small)
                    .line_height(relative(1.7))
                    .text_color(theme.text_tertiary)
                    .child("第三方开源客户端，和网易云音乐官方没有关系。")
                    .child("歌曲来自网易云，能听什么由你的账号决定。");
                return self.rising(words, 3, window, cx);
            }
            Step::Login if self.code.read(cx).is_done() && self.account != Whose::Kept => {
                ("下一步", true)
            }
            Step::Login => match self.account {
                Whose::Wanted => ("先不登录", false),
                Whose::Changing(_) => ("不换了", false),
                Whose::Kept => ("下一步", true),
            },
            Step::Look | Step::Record => ("下一步", true),
            Step::Local if self.again => ("完成", true),
            Step::Local if self.folders.is_empty() => ("跳过，进入 lapis", false),
            Step::Local => ("进入 lapis", true),
        };
        let back = Button::new("previous", "上一步")
            .icon(IconName::ChevronLeft)
            .variant(ButtonVariant::Ghost)
            .muted()
            .min_width(px(88.))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.go(this.step.before(), cx);
            }));
        let on = Button::new("next", label)
            .variant(if goes_on {
                ButtonVariant::Primary
            } else {
                ButtonVariant::Secondary
            })
            .min_width(px(88.))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.go_on(cx)));
        div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .child(div().ml(px(-12.)).child(back))
            .child(on)
            .into_any_element()
    }
}

fn title(text: impl Into<SharedString>, cx: &App) -> AnyElement {
    div()
        .flex_none()
        .mb(px(8.))
        .text_size(cx.theme().text_display)
        .line_height(relative(1.3))
        .font_weight(FontWeight::BOLD)
        .child(text.into())
        .into_any_element()
}

fn text(words: impl Into<SharedString>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    div()
        .flex_none()
        .max_w(px(380.))
        .text_size(theme.text_of(14.))
        .line_height(relative(1.65))
        .text_color(theme.text_secondary)
        .child(words.into())
        .into_any_element()
}

/// Less important than what is above it.
fn aside(text: &'static str, cx: &App) -> AnyElement {
    let theme = cx.theme();
    div()
        .flex_none()
        .mt(px(14.))
        .max_w(px(380.))
        .text_size(theme.text_small)
        .line_height(relative(1.65))
        .text_color(theme.text_tertiary)
        .child(text)
        .into_any_element()
}

/// Something that floats over the stone.
fn card(cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex_none()
        .rounded(theme.radius_xl)
        .bg(theme.raised)
        .border_1()
        .border_color(theme.border)
        .shadow(vec![BoxShadow {
            color: black().opacity(0.55),
            offset: point(px(0.), px(30.)),
            blur_radius: px(35.),
            spread_radius: px(-18.),
            inset: false,
        }])
}

impl Render for Tour {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let place = Place::new(window.viewport_size());
        let came = *self.came.get_or_insert_with(Instant::now);
        // The first time there is nothing before it that it could fade in over.
        let mut opacity = if self.again {
            motion::since(came, FADES, Easing::EaseOut, window, cx)
        } else {
            1.
        };
        if let Some(closed) = self.closed {
            opacity *= 1. - motion::since(closed, FADES, Easing::EaseOut, window, cx);
        }
        let words_left = self.left.map_or(0., |left| {
            motion::since(left, WORDS_LEAVE, Easing::EaseOut, window, cx)
        });

        let stone = self.stone.as_ref().map(|(stone, since)| {
            let way = (self.step as usize, Step::NAMED.len());
            stone::draw(stone, *since, self.left, way, place, window, cx)
        });
        let words = self.words(place, window, cx);
        let words = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .justify_center()
            .children(words);
        let words = self.moving(words, 0, window, cx);
        let stage = self.stage(place, window, cx).map(|stage| {
            let stage = div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(stage);
            self.moving(stage, 1, window, cx)
        });
        let foot = self.foot(window, cx);
        let foot = div()
            .flex_none()
            .h(px(92.))
            .pb(px(28.))
            .flex()
            .items_center()
            .child(foot);
        let foot = self.moving(foot, 2, window, cx);
        let top = self.top(place, 1. - words_left, window, cx);
        let quit = self.again.then(|| {
            div()
                .absolute()
                .top(px(16.))
                .right(px(148.))
                .occlude()
                .child(
                    Button::new("quit", "退出")
                        .small()
                        .variant(ButtonVariant::Ghost)
                        .muted()
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.quit(cx))),
                )
        });

        let this = cx.weak_entity();
        let takeover = Takeover::new("onboarding", self.closed.is_none(), "欢迎使用 lapis")
            .opacity(opacity)
            .on_escape(move |_, cx| {
                let _ = this.update(cx, |this, cx| this.quit(cx));
            })
            .children(stone)
            .children(top)
            .children(quit)
            .child(
                div()
                    .absolute()
                    .left(px(place.left))
                    .top(px(TOP_BAR))
                    .bottom_0()
                    .w(px(place.words))
                    .flex()
                    .flex_col()
                    .line_height(relative(LINE))
                    .opacity(1. - words_left)
                    .child(words)
                    .child(foot),
            )
            .children(stage.map(|stage| {
                div()
                    .absolute()
                    .left(px(0.46 * place.width))
                    .top(px(TOP_BAR))
                    .bottom(px(28.))
                    .w(px(place.stage()))
                    .line_height(relative(LINE))
                    .opacity(1. - words_left)
                    .child(stage)
            }));
        let (step, again) = (self.step, self.again);
        ComponentUse::new(&META)
            .props(|| format!("step={step:?} again={again}"))
            .tag(takeover)
    }
}
