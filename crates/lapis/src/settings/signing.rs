//! Who signs what is asked of the service. The address and the token are only
//! drafts until the user connects.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Context, Div, Entity, FontWeight, Hsla, IntoElement, SharedString,
    Subscription, Task, WeakEntity, Window, div, prelude::*, px, relative,
};
use gpui_base::input::InputEvent;
use lapis_api::{SignerKind, SigningStatus, SigningTrouble};
use lapis_model::{Error, ErrorKind};
use lapis_store::settings::{Secret, Signing};
use lapis_ui::format::Calendar;
use lapis_ui::{ActiveTheme, Icon, IconButton, IconName, InputState, Spinner, TextField};

use super::Shows;
use super::item::{Group, Item, setting};
use super::parts::{self, button};
use crate::app::outside::{self, Wanted};
use crate::data::days;
use crate::services::services;
use crate::text::{common, settings_signing as text};

/// When somebody was found who signs, and how long that took if the user waited
/// for it.
#[derive(Clone, Copy)]
struct Found {
    at: i64,
    took: Option<Duration>,
}

pub struct Content {
    url: Entity<InputState>,
    token: Entity<InputState>,
    is_token_shown: bool,
    /// What the settings say. What is in the fields may be something else.
    saved: Signing,
    status: SigningStatus,
    /// The user waits for what comes of it.
    is_asking: bool,
    found: Option<Found>,
    is_url_bad: bool,
    is_file_bad: bool,
    asking: Task<()>,
    choosing: Task<()>,
    _following: Task<()>,
    _watching: [Subscription; 3],
}

/// Whether requests could be sent there.
fn is_address(text: &str) -> bool {
    let host = ["http://", "https://"]
        .iter()
        .find_map(|start| text.strip_prefix(start));
    host.and_then(|host| host.chars().next())
        .is_some_and(|first| !first.is_whitespace() && first != '/')
}

fn is_library(path: &Path) -> bool {
    path.extension()
        .is_some_and(|it| it.eq_ignore_ascii_case("dll"))
}

impl Content {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let saved = parts::now(cx).signing.clone();
        let url = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("https://")
                .default_value(saved.url.as_deref().unwrap_or_default().to_owned())
        });
        let token = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .default_value(saved.token.text().unwrap_or_default().to_owned())
        });
        let services = services(cx);
        let settings = services.settings.clone();
        let mut watch = services.engine.watch_signing();
        let status = services.engine.signing();
        let following =
            cx.spawn(
                async move |this, cx| {
                    while watch.changed().await && this.update(cx, Self::follow).is_ok() {}
                },
            );
        let typed = |this: &mut Self,
                     input: Entity<InputState>,
                     event: &InputEvent,
                     cx: &mut Context<Self>| {
            match event {
                InputEvent::Change if input == this.url => this.is_url_bad = false,
                InputEvent::PressEnter { .. } if this.is_changed(cx) => this.connect(cx),
                _ => {}
            }
            cx.notify();
        };
        let watching = [
            cx.subscribe(&url, typed),
            cx.subscribe(&token, typed),
            cx.observe_in(&settings, window, |this, _, window, cx| {
                // What is on its way there comes from here.
                if !this.is_asking {
                    this.take_saved(window, cx);
                }
            }),
        ];
        Self {
            url,
            token,
            is_token_shown: false,
            saved,
            status,
            is_asking: false,
            found: None,
            is_url_bad: false,
            is_file_bad: false,
            asking: Task::ready(()),
            choosing: Task::ready(()),
            _following: following,
            _watching: watching,
        }
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let status = services(cx).engine.signing();
        let before = std::mem::replace(&mut self.status, status);
        let works = |status| matches!(status, SigningStatus::Working(_));
        if works(status) && !works(before) && !self.is_asking {
            self.found = Some(Found {
                at: days::stamp(),
                took: None,
            });
        }
        cx.notify();
    }

    /// The settings were changed elsewhere: the fields follow.
    fn take_saved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let saved = parts::now(cx).signing.clone();
        if saved == self.saved {
            return;
        }
        let before = std::mem::replace(&mut self.saved, saved);
        if before.url != self.saved.url {
            let url = self.saved.url.as_deref().unwrap_or_default().to_owned();
            self.url
                .update(cx, |state, cx| state.set_value(url, window, cx));
        }
        if before.token != self.saved.token {
            let token = self.saved.token.text().unwrap_or_default().to_owned();
            self.token
                .update(cx, |state, cx| state.set_value(token, window, cx));
        }
        cx.notify();
    }

    fn drafted_url(&self, cx: &App) -> Option<Arc<str>> {
        let url = self.url.read(cx).value();
        let url = url.trim();
        (!url.is_empty()).then(|| url.into())
    }

    fn is_token_changed(&self, cx: &App) -> bool {
        *self.token.read(cx).value() != *self.saved.token.text().unwrap_or_default()
    }

    /// The fields say something else than what is used.
    fn is_changed(&self, cx: &App) -> bool {
        self.drafted_url(cx) != self.saved.url || self.is_token_changed(cx)
    }

    /// Goes by the fields from now on, or tries the same once more.
    fn connect(&mut self, cx: &mut Context<Self>) {
        let url = self.drafted_url(cx);
        if url.as_deref().is_some_and(|url| !is_address(url)) {
            self.is_url_bad = true;
            return cx.notify();
        }
        let token = if self.is_token_changed(cx) {
            Secret::new(self.token.read(cx).value().to_string())
        } else {
            self.saved.token.clone()
        };
        let wanted = Signing {
            url,
            token,
            ..self.saved.clone()
        };
        self.go_by(wanted, cx);
    }

    fn go_by(&mut self, wanted: Signing, cx: &mut Context<Self>) {
        let is_same = wanted == self.saved;
        self.saved = wanted.clone();
        self.is_asking = true;
        cx.notify();
        let engine = services(cx).engine.weak();
        let begun = Instant::now();
        let answer = cx.background_spawn(async move {
            let answer = {
                let closed = || Error::new(ErrorKind::Closed, "the engine is gone");
                let engine = engine.upgrade().ok_or_else(closed)?;
                if is_same {
                    engine.retry_signing()
                } else {
                    engine.set_signing(wanted)
                }
            };
            answer.await
        });
        self.asking = cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let took = begun.elapsed();
            let _ = this.update(cx, |this, cx| {
                this.is_asking = false;
                this.follow(cx);
                match answer {
                    Ok(SigningStatus::Working(_)) => {
                        this.found = Some(Found {
                            at: days::stamp(),
                            took: Some(took),
                        });
                    }
                    Ok(_) => {}
                    Err(error) => log::warn!("nobody can be asked to sign: {error}"),
                }
            });
        });
    }

    fn choose_file(&mut self, cx: &mut Context<Self>) {
        self.is_file_bad = false;
        cx.notify();
        let chosen = outside::choose(Wanted::File, text::extension_use(), cx);
        self.choosing = cx.spawn(async move |this, cx| {
            let Some(path) = chosen.await.pop() else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if !is_library(&path) {
                    this.is_file_bad = true;
                    return cx.notify();
                }
                let wanted = Signing {
                    extension: Some(path),
                    ..this.saved.clone()
                };
                this.go_by(wanted, cx);
            });
        });
    }

    /// The outcome of the last attempt.
    fn card(&self, cx: &App) -> Card {
        let theme = cx.theme();
        let quiet = theme.text_secondary;
        let is_changed = self.is_changed(cx);
        let has_url = self.drafted_url(cx).is_some();
        if self.is_asking || self.status == SigningStatus::Connecting {
            return Card {
                icon: None,
                color: quiet,
                title: text::connecting().into(),
                words: String::new(),
                button: Some((common::try_again(), false)),
            };
        }
        if is_changed {
            let (title, label) = if has_url {
                (text::changed(), text::changed_connect())
            } else {
                (text::cleared(), text::cleared_stop())
            };
            return Card {
                icon: Some(IconName::Plug),
                color: quiet,
                title: title.into(),
                words: String::new(),
                button: Some((label, true)),
            };
        }
        let ago = |at| Calendar::now().ago(at);
        match self.status {
            SigningStatus::Working(kind) => {
                let words = match self.found {
                    None => text::connected_at_start().to_owned(),
                    Some(Found { at, took: None }) => text::connected_at(ago(at)),
                    Some(Found {
                        at,
                        took: Some(took),
                    }) => text::connected_at_took(ago(at), took.as_millis()),
                };
                let is_library = kind == SignerKind::Library;
                Card {
                    icon: Some(IconName::CircleCheck),
                    color: theme.success,
                    title: if is_library {
                        text::library_works().into()
                    } else {
                        text::connected().into()
                    },
                    words: if is_library { String::new() } else { words },
                    button: (!is_library).then_some((common::try_again(), true)),
                }
            }
            SigningStatus::Degraded {
                trouble,
                since,
                probing,
            } => {
                let since = jiff::Timestamp::try_from(since).unwrap_or_default();
                let ago = ago(since.as_millisecond());
                let next = if probing {
                    text::tries_again()
                } else {
                    text::try_yourself()
                };
                let (title, words) = match trouble {
                    SigningTrouble::Unreachable => {
                        (text::unreachable(), text::unreachable_tried(ago, next))
                    }
                    SigningTrouble::WrongToken => {
                        (text::wrong_token(), text::wrong_token_tried(ago))
                    }
                    SigningTrouble::Unsuitable if self.saved.extension.is_some() => {
                        (text::unsuitable(), text::unsuitable_tried_file(ago))
                    }
                    SigningTrouble::Unsuitable => {
                        (text::unsuitable(), text::unsuitable_tried_url(ago))
                    }
                    SigningTrouble::Failed => {
                        (text::broken_off(), text::broken_off_tried(ago, next))
                    }
                    SigningTrouble::NoKey | SigningTrouble::Paused | SigningTrouble::TurnedDown => {
                        (text::not_taken(), text::not_taken_tried(ago, next))
                    }
                };
                Card {
                    icon: Some(IconName::TriangleAlert),
                    color: theme.gold,
                    title: title.into(),
                    words,
                    button: Some((common::try_again(), true)),
                }
            }
            SigningStatus::NotSetUp | SigningStatus::Connecting => Card {
                icon: Some(IconName::Unplug),
                color: quiet,
                title: text::not_set_up().into(),
                words: text::not_set_up_hint().to_owned(),
                button: Some((common::try_again(), false)),
            },
        }
    }
}

struct Card {
    /// Something is being done without one.
    icon: Option<IconName>,
    color: Hsla,
    title: SharedString,
    words: String,
    /// What the button says, and whether it can be pressed.
    button: Option<(&'static str, bool)>,
}

impl Card {
    fn draw(self, this: WeakEntity<Content>, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let is_quiet = self.color == theme.text_secondary;
        let sign = match self.icon {
            Some(icon) => Icon::new(icon)
                .size(px(22.))
                .color(self.color)
                .into_any_element(),
            None => Spinner::new(px(20.), self.color).into_any_element(),
        };
        div()
            .flex()
            .items_center()
            .gap(px(14.))
            .child(
                div()
                    .flex_none()
                    .size(px(44.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(if is_quiet {
                        theme.ink(0.06)
                    } else {
                        self.color.opacity(0.14)
                    })
                    .child(sign),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .line_height(relative(1.4))
                    .child(
                        div()
                            .text_size(theme.text_emphasis)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.title),
                    )
                    .when(!self.words.is_empty(), |text| {
                        text.child(
                            div()
                                .text_size(theme.text_small)
                                .text_color(theme.text_tertiary)
                                .child(self.words),
                        )
                    }),
            )
            .children(self.button.map(|(label, is_on)| {
                button("signing-connect", label, move |_, cx| {
                    let _ = this.update(cx, |this, cx| this.connect(cx));
                })
                .disabled(!is_on)
            }))
            .into_any_element()
    }
}

/// Something to fill in, with its name above it.
fn field(
    label: &'static str,
    control: impl IntoElement,
    note: Option<SharedString>,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .line_height(relative(1.4))
        .child(
            div()
                .text_size(theme.text_small)
                .text_color(theme.text_secondary)
                .child(label),
        )
        .child(control)
        .children(note.map(|note| {
            div()
                .text_size(theme.text_small)
                .text_color(theme.text_tertiary)
                .child(note)
        }))
}

impl Shows for Content {
    fn groups(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Vec<Group> {
        let (card, this) = (self.card(cx), cx.weak_entity());
        let state = Item::block("signing-state", text::state(), move |_, cx| {
            card.draw(this, cx)
        })
        .words(text::state_words());

        let (input, is_bad) = (self.url.clone(), self.is_url_bad);
        let url = Item::block("signing-url", text::url(), move |_, cx| {
            let input = TextField::new("signing-url", &input)
                .icon(IconName::Server)
                .clears()
                .error(is_bad.then(text::url_bad));
            let note = (!is_bad).then(|| text::url_note().into());
            field(text::url(), input, note, cx)
        })
        .words(text::url_words())
        .of(setting!(signing.url));

        let (input, is_shown) = (self.token.clone(), self.is_token_shown);
        let is_lost = self.saved.token.is_unreadable() && !self.is_token_changed(cx);
        let this = cx.weak_entity();
        let token = Item::block("signing-token", text::token(), move |_, cx| {
            let (icon, tip) = if is_shown {
                (IconName::EyeOff, text::token_hide())
            } else {
                (IconName::Eye, text::token_show())
            };
            let see = IconButton::new("signing-see", icon)
                .icon_size(px(16.))
                .tooltip(tip)
                .on_click(move |_, window, cx| {
                    let _ = this.update(cx, |this, cx| {
                        this.is_token_shown = !this.is_token_shown;
                        let is_masked = !this.is_token_shown;
                        this.token
                            .update(cx, |state, cx| state.set_masked(is_masked, window, cx));
                        cx.notify();
                    });
                });
            let input = TextField::new("signing-token", &input)
                .icon(IconName::Key)
                .error(is_lost.then(text::token_unreadable));
            let line = div()
                .flex()
                .gap(px(6.))
                .child(div().flex_1().min_w_0().child(input))
                .child(see);
            field(text::token(), line, None, cx)
        })
        .words(text::token_words())
        .of(setting!(signing.token));

        let file = self.saved.extension.clone();
        let has_file = file.is_some();
        let this = cx.weak_entity();
        let extension = Item::row("signing-extension", text::extension(), move |_, _| {
            let choose = {
                let this = this.clone();
                let label = if has_file {
                    text::extension_change()
                } else {
                    text::extension_choose()
                };
                button("signing-file", label, move |_, cx| {
                    let _ = this.update(cx, |this, cx| this.choose_file(cx));
                })
            };
            let drop = IconButton::new("signing-no-file", IconName::X)
                .size(px(28.))
                .icon_size(px(14.))
                .tooltip(text::extension_drop())
                .on_click(move |_, _, cx| {
                    let _ = this.update(cx, |this, cx| {
                        this.is_file_bad = false;
                        let wanted = Signing {
                            extension: None,
                            ..this.saved.clone()
                        };
                        this.go_by(wanted, cx);
                    });
                });
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(8.))
                .children(has_file.then_some(drop))
                .child(choose)
        })
        .hint(match &file {
            Some(file) => file.display().to_string(),
            None => text::extension_hint().to_owned(),
        })
        .bad(self.is_file_bad.then(text::extension_bad))
        .words(text::extension_words());

        vec![
            Group::new().item(state),
            Group::new().item(url).item(token),
            Group::new().item(extension),
        ]
    }

    fn entered(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.is_file_bad = false;
        self.follow(cx);
    }

    fn news(&self, cx: &App) -> Option<(Hsla, &'static str)> {
        let is_down = matches!(self.status, SigningStatus::Degraded { .. });
        (is_down && !self.is_asking).then(|| (cx.theme().gold, text::down()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_has_a_scheme_and_a_host() {
        for good in ["http://127.0.0.1:7410", "https://sign.example/base"] {
            assert!(is_address(good), "{good}");
        }
        for bad in [
            "127.0.0.1:7410",
            "ftp://a",
            "https://",
            "http:// a",
            "https:///a",
        ] {
            assert!(!is_address(bad), "{bad}");
        }
    }

    #[test]
    fn only_libraries_can_be_an_extension() {
        assert!(is_library(Path::new(r"C:\ext\LAPIS_SIGN.DLL")));
        assert!(!is_library(Path::new(r"C:\ext\lapis_sign.dll.txt")));
        assert!(!is_library(Path::new(r"C:\ext\dll")));
    }
}
