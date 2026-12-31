//! The sound quality of playback and downloads. The available qualities depend on
//! the membership of the account.

use gpui::App;
use lapis_model::{Membership, Quality};
use lapis_ui::SelectOption;

use super::item::{Field, Item, setting};
use super::parts;
use crate::playing::now;
use crate::playing::playback::QUALITIES;
use crate::services::services;
use crate::text::{Say, settings_playback, settings_storage};

/// The membership a quality requires, or its bit rate, for the list of
/// qualities.
pub fn detail(quality: Quality) -> &'static str {
    match (quality, now::needs(quality)) {
        (_, Membership::Vip) => "VIP",
        (_, Membership::Svip) => "SVIP",
        (Quality::Standard, _) => "128 kbps",
        (Quality::Higher, _) => "192 kbps",
        _ => "320 kbps",
    }
}

/// The hint to show if the chosen quality requires a higher membership than the
/// account has: `svip` if it requires SVIP, otherwise `member`.
fn too_good(quality: Quality, (member, svip): (Say, Say), cx: &App) -> Option<&'static str> {
    let needs = now::needs(quality);
    (needs > now::membership(cx)).then(|| match needs {
        Membership::Svip => svip(),
        _ => member(),
    })
}

fn pick(id: &'static str, label: &'static str, field: Field<Quality>, cx: &App) -> Item {
    let has = now::membership(cx);
    let choices = QUALITIES.map(|quality| {
        let option = SelectOption::new(now::quality_name(quality))
            .detail(detail(quality))
            .disabled(now::needs(quality) > has);
        (quality, option)
    });
    Item::pick(id, label, field, 190., choices)
}

pub fn online(cx: &App) -> Item {
    use settings_playback as text;

    let quality = parts::now(cx).sound.quality;
    let hints: (Say, Say) = (text::online_hint_no_member, text::online_hint_no_svip);
    let hint = too_good(quality, hints, cx).unwrap_or_else(|| {
        let is_member = now::membership(cx) > Membership::None;
        match services(cx).library.read(cx).user() {
            _ if is_member => "",
            Some(_) => text::online_hint_better(),
            None => text::online_hint_signed_out(),
        }
    });
    let field = setting!(sound.quality);
    pick("quality-online", text::online(), field, cx)
        .hint(hint)
        .words(text::online_words())
}

pub fn downloads(cx: &App) -> Item {
    use settings_storage as text;

    let quality = parts::now(cx).downloads.quality;
    let hints: (Say, Say) = (text::quality_hint_no_member, text::quality_hint_no_svip);
    let field = setting!(downloads.quality);
    pick("quality-downloads", text::quality(), field, cx)
        .hint(too_good(quality, hints, cx).unwrap_or_default())
        .words(text::quality_words())
}
