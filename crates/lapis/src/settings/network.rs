//! The network connection: the proxy, how data is requested, and the signing
//! service.

use gpui::{App, AppContext as _, Context, Entity, Hsla, Window};

use super::item::{Group, Item, setting};
use super::{AnySection as _, Shows, proxy, signing};
use crate::text::settings_network as text;

pub struct Content {
    proxy: Entity<proxy::Content>,
    signing: Entity<signing::Content>,
}

impl Content {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let proxy = cx.new(|cx| proxy::Content::new(window, cx));
        let signing = cx.new(|cx| signing::Content::new(window, cx));
        cx.observe(&proxy, |_, _, cx| cx.notify()).detach();
        cx.observe(&signing, |_, _, cx| cx.notify()).detach();
        Self { proxy, signing }
    }
}

/// Requests that differ from those of the official client.
fn requests() -> Group {
    let mainland = Item::switch(
        "from-mainland",
        text::from_mainland(),
        setting!(service.from_mainland),
    )
    .hint(text::from_mainland_hint())
    .words(text::from_mainland_words());
    let compress = Item::switch("compress", text::compress(), setting!(service.compress))
        .hint(text::compress_hint())
        .words(text::compress_words());
    let pictures = Item::switch(
        "small-pictures",
        text::small_pictures(),
        setting!(service.small_pictures),
    )
    .hint(text::small_pictures_hint())
    .words(text::small_pictures_words());
    let recent = Item::switch(
        "trust-recent",
        text::trust_recent(),
        setting!(service.trust_recent),
    )
    .hint(text::trust_recent_hint())
    .words(text::trust_recent_words());
    Group::titled(text::requests())
        .note(text::requests_note())
        .item(mainland)
        .item(compress)
        .item(pictures)
        .item(recent)
}

impl Shows for Content {
    fn groups(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Group> {
        let mut groups = self.proxy.groups(window, cx);
        groups.push(requests());
        groups.extend(self.signing.groups(window, cx));
        groups
    }

    fn all_groups(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Group> {
        let mut groups = self.proxy.all_groups(window, cx);
        groups.push(requests());
        groups.extend(self.signing.all_groups(window, cx));
        groups
    }

    fn entered(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.signing.entered(window, cx);
    }

    fn news(&self, cx: &App) -> Option<(Hsla, &'static str)> {
        self.signing.news(cx)
    }
}
