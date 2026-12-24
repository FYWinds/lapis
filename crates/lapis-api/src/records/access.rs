//! What an account may do with a song, derived from the service's bit sets.

use lapis_model::{Access, Block, Playability, Quality, Tag};
use serde::{Deserialize, Deserializer};
use serde_json::value::RawValue;

use super::json::{anything, lax};

/// What the account may do with a song, as sent by the service.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Privilege {
    pub id: u64,
    #[serde(default, deserialize_with = "lax")]
    pub fee: i64,
    #[serde(default, deserialize_with = "lax")]
    pub payed: i64,
    #[serde(default, deserialize_with = "lax")]
    pub st: i64,
    #[serde(default, deserialize_with = "lax")]
    pub pl: i64,
    #[serde(default, deserialize_with = "lax")]
    pub flag: i64,
    #[serde(default, deserialize_with = "lax")]
    pub toast: bool,
    /// The album is on sale before the song is released.
    #[serde(default, deserialize_with = "lax")]
    pub pre_sell: bool,
    /// In the user's cloud drive.
    #[serde(default, deserialize_with = "lax")]
    pub cs: bool,
    #[serde(default, deserialize_with = "lax")]
    pub maxbr: i64,
    pub max_br_level: Option<String>,
    /// The best quality the account can stream, and the best it can download.
    pub pl_level: Option<String>,
    pub dl_level: Option<String>,
    #[serde(default, deserialize_with = "lax")]
    pub free_trial_privilege: FreeTrial,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FreeTrial {
    #[serde(default, deserialize_with = "lax")]
    pub res_consumable: bool,
    #[serde(default, deserialize_with = "lax")]
    pub user_consumable: bool,
    /// Text or a number. The meaning of the numbers is unknown; only their
    /// presence matters.
    #[serde(default, deserialize_with = "anything")]
    pub free_limit_tag_type: Option<String>,
}

/// Reads the privilege inside a song. If it is unreadable, the song is kept,
/// but this is logged because a song without a privilege counts as playable.
pub fn embedded<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Privilege>, D::Error> {
    let text = <&'de RawValue>::deserialize(deserializer)?.get();
    Ok(serde_json::from_str(text).unwrap_or_else(|_| {
        log::warn!("skipped an unreadable privilege");
        None
    }))
}

const FLAG_EXCLUSIVE: i64 = 1 << 6;
const FLAG_TRIAL: i64 = 1 << 10;
const FLAG_DOWNLOAD_ONLY: i64 = 1 << 11;
/// The meaning of this bit and all higher ones is unknown.
const FLAG_UNKNOWN: i64 = 1 << 22;

const FEE_MEMBERS: i64 = 1;
pub const FEE_ALBUM: i64 = 4;
/// The bits of `payed` which mean that the song or its album was bought. The
/// lowest bit is not included, because a membership also sets it.
const PAYED_FOR: i64 = 6;
const FEE_DOWNLOAD_ONLY: i64 = 16;
const FEE_MEMBERS_ONLY: i64 = 32;
const FEE_UNKNOWN: i64 = 64;

const REGION: i64 = -100;

/// A quality's name in the protocol, and how to tell whether a song has it.
const QUALITIES: [(Quality, &str, Has); 10] = [
    (Quality::Standard, "standard", Has::Kbps(128)),
    (Quality::Higher, "higher", Has::Kbps(192)),
    (Quality::ExHigh, "exhigh", Has::Kbps(320)),
    (Quality::Lossless, "lossless", Has::Kbps(999)),
    (Quality::HiRes, "hires", Has::Flag(1 << 12)),
    (Quality::Dolby, "dolby", Has::Flag(1 << 14)),
    (Quality::JyEffect, "jyeffect", Has::Flag(1 << 17)),
    (Quality::JyMaster, "jymaster", Has::Flag(1 << 16)),
    (Quality::Sky, "sky", Has::Flag(1 << 18)),
    (Quality::Vivid, "vivid", Has::Flag(1 << 21)),
];

// The table is indexed by the quality's discriminant.
const _: () = {
    let mut at = 0;
    while at < QUALITIES.len() {
        assert!(QUALITIES[at].0 as usize == at);
        at += 1;
    }
};

#[derive(Clone, Copy)]
enum Has {
    Kbps(i64),
    Flag(i64),
}

pub fn quality_name(quality: Quality) -> &'static str {
    let (_, name, _) = QUALITIES[quality as usize];
    name
}

pub fn quality_named(name: &str) -> Option<Quality> {
    QUALITIES
        .iter()
        .find(|(_, known, _)| *known == name)
        .map(|(quality, ..)| *quality)
}

/// The quality to request when `wanted` is set. The normal qualities are
/// requested as they are, because the service falls back by itself. The special
/// ones are only requested for songs that have them.
pub fn quality_to_ask(wanted: Quality, flags: i64) -> Quality {
    use Quality::*;

    let choices: &[Quality] = match wanted {
        Standard | Higher | ExHigh | Lossless | HiRes => return wanted,
        Dolby => &[Dolby, Vivid, Sky, JyMaster, JyEffect],
        Vivid => &[Vivid, Sky, JyMaster, JyEffect],
        Sky => &[Sky, JyMaster, JyEffect],
        JyMaster => &[JyMaster, JyEffect],
        JyEffect => &[JyEffect],
    };
    choices
        .iter()
        .copied()
        .find(|&quality| match QUALITIES[quality as usize].2 {
            Has::Flag(flag) => flags & flag != 0,
            Has::Kbps(_) => false,
        })
        .unwrap_or(HiRes)
}

/// Whether [`quality_to_ask`] depends on the song.
pub fn is_special(quality: Quality) -> bool {
    quality > Quality::HiRes
}

/// `privilege` is `None` for songs without information from the service.
pub fn access(privilege: Option<&Privilege>, is_member: bool) -> Access {
    let Some(privilege) = privilege else {
        return Access::FREE;
    };
    Access {
        play: playability(privilege),
        stand_in: None,
        greyed: privilege.st < 0,
        tag: tag(privilege, is_member),
        exclusive: privilege.flag & FLAG_EXCLUSIVE != 0,
        best: best(privilege),
        hears: privilege.pl_level.as_deref().and_then(quality_named),
        keeps: privilege.dl_level.as_deref().and_then(quality_named),
    }
}

/// Whether the official client only stores this file in its container format.
/// Both values are from the answer with the URL, not from the song's privilege.
pub fn is_sealed(flag: i64, payed: i64) -> bool {
    flag & 4 != 0 && payed & PAYED_FOR == 0 || flag & 32 != 0
}

/// Whether an album was bought, judging by its songs. `None` if it is not sold
/// separately.
pub fn is_bought(songs: &[Privilege]) -> Option<bool> {
    let is_sold = songs.iter().any(|song| song.fee & FEE_ALBUM != 0);
    is_sold.then(|| songs.iter().any(|song| song.payed & PAYED_FOR != 0))
}

/// The first matching rule applies.
fn playability(p: &Privilege) -> Playability {
    let block = if p.pl > 0 || p.flag & FLAG_TRIAL != 0 {
        return Playability::Playable;
    } else if p.pre_sell {
        Block::Unreleased
    } else if p.fee >= FEE_UNKNOWN || p.flag >= FLAG_UNKNOWN {
        Block::Unsupported
    } else if p.fee & FEE_DOWNLOAD_ONLY != 0 || p.flag & FLAG_DOWNLOAD_ONLY != 0 || p.payed != 0 {
        Block::DownloadOnly
    } else if p.st == REGION && !p.toast {
        Block::Region
    } else if p.st < 0 {
        Block::NoCopyright
    } else if p.fee != 0 {
        Block::Payment
    } else {
        Block::Unknown
    };
    Playability::Blocked(block)
}

/// Several tags can apply. The one the user notices first during playback wins:
/// a preview clip, then free for a limited time, then the required payment.
fn tag(p: &Privilege, is_member: bool) -> Option<Tag> {
    let trial = &p.free_trial_privilege;
    let limit = trial.free_limit_tag_type.as_deref();
    // The whole song can be tried.
    let whole = trial.res_consumable && trial.user_consumable;

    let excerpt = p.flag & FLAG_TRIAL != 0
        && p.payed == 0
        && !p.cs
        && if whole {
            limit.is_none()
        } else {
            (p.fee & FEE_MEMBERS != 0 && !is_member) || p.fee & FEE_ALBUM != 0
        };
    let limited_free = whole && matches!(limit, Some("VIP_AND_FREE_TAG" | "FREE_TAG"));
    let vip = if whole {
        matches!(limit, Some("VIP_AND_FREE_TAG") | None)
    } else {
        p.fee & (FEE_MEMBERS | FEE_DOWNLOAD_ONLY | FEE_MEMBERS_ONLY) != 0
    };

    if excerpt {
        Some(Tag::Trial)
    } else if limited_free {
        Some(Tag::LimitedFree)
    } else if vip {
        Some(Tag::Vip)
    } else if p.fee & FEE_ALBUM != 0 {
        Some(Tag::Paid)
    } else {
        None
    }
}

/// The service names the best quality itself. The bit rate and flags do not
/// always match that name, so they are only used if it is missing.
fn best(p: &Privilege) -> Option<Quality> {
    if let Some(name) = p.max_br_level.as_deref() {
        return quality_named(name);
    }
    QUALITIES
        .iter()
        .rev()
        .find(|(_, _, has)| match has {
            Has::Kbps(rate) => p.maxbr > (rate - 1) * 1000,
            Has::Flag(flag) => p.flag & flag != 0,
        })
        .map(|(quality, ..)| *quality)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playability_matches_the_reference() {
        use Block::*;
        use Playability::*;

        let rows = [
            // pl, flag, fee, payed, st, toast
            ((0, 1024, 1, 0, 0, false), Playable),
            ((0, 0, 0, 0, -100, false), Blocked(Region)),
            ((0, 0, 0, 0, -100, true), Blocked(NoCopyright)),
            ((0, 0, 1, 0, 0, false), Blocked(Payment)),
            ((0, 2048, 1, 0, 0, false), Blocked(DownloadOnly)),
            ((0, 0, 64, 0, 0, false), Blocked(Unsupported)),
            // Several rules match; the first one applies.
            ((0, 1 << 22, 16, 1, -200, true), Blocked(Unsupported)),
            ((0, 0, 1, 1, -200, false), Blocked(DownloadOnly)),
            ((320_000, 1 << 22, 64, 1, -200, true), Playable),
        ];
        for (row @ (pl, flag, fee, payed, st, toast), expected) in rows {
            let privilege = Privilege {
                pl,
                flag,
                fee,
                payed,
                st,
                toast,
                ..Privilege::default()
            };
            let access = access(Some(&privilege), false);
            assert_eq!(access.play, expected, "{row:?}");
        }
        assert_eq!(access(None, false), Access::FREE);
        for (pl, expected) in [(0, Blocked(Unreleased)), (320_000, Playable)] {
            let text = format!(r#"{{"id":1,"fee":4,"st":-200,"pl":{pl},"preSell":true}}"#);
            let privilege: Privilege = serde_json::from_str(&text).expect("a privilege");
            assert_eq!(access(Some(&privilege), false).play, expected);
        }
    }

    #[test]
    fn what_a_membership_brings_is_not_bought() {
        let songs = |parts: &[(i64, i64)]| -> Vec<_> {
            let song = |&(fee, payed)| Privilege {
                fee,
                payed,
                ..Privilege::default()
            };
            parts.iter().map(song).collect()
        };
        assert_eq!(is_bought(&songs(&[(1, 1), (8, 0)])), None);
        assert_eq!(is_bought(&songs(&[(4, 0), (4, 1)])), Some(false));
        assert_eq!(is_bought(&songs(&[(4, 0), (4, 4)])), Some(true));
    }

    #[test]
    fn tags_depend_on_the_song_and_the_account() {
        let song = |fee, flag| Privilege {
            fee,
            flag,
            ..Privilege::default()
        };
        assert_eq!(tag(&song(0, 0), false), None);
        assert_eq!(tag(&song(1, 0), false), Some(Tag::Vip));
        assert_eq!(tag(&song(1, 1024), false), Some(Tag::Trial));
        assert_eq!(tag(&song(1, 1024), true), Some(Tag::Vip));
        assert_eq!(tag(&song(4, 1024), true), Some(Tag::Trial));
        assert_eq!(tag(&song(4, 0), true), Some(Tag::Paid));

        let bought = Privilege {
            payed: 1,
            ..song(4, 1024)
        };
        assert_eq!(tag(&bought, false), Some(Tag::Paid));
        // The whole song can be tried.
        let whole = Privilege {
            free_trial_privilege: FreeTrial {
                res_consumable: true,
                user_consumable: true,
                free_limit_tag_type: Some("FREE_TAG".to_owned()),
            },
            ..song(1, 1024)
        };
        assert_eq!(tag(&whole, false), Some(Tag::LimitedFree));
    }

    #[test]
    fn the_best_quality_is_the_one_the_service_names() {
        let song = |name: Option<&str>, maxbr, flag| Privilege {
            max_br_level: name.map(str::to_owned),
            maxbr,
            flag,
            ..Privilege::default()
        };
        // The bit rate can indicate a lower quality than the name.
        assert_eq!(
            best(&song(Some("lossless"), 900_000, 0)),
            Some(Quality::Lossless)
        );
        assert_eq!(best(&song(Some("none"), 999_000, 0)), None);
        // The rate is rounded up to whole kbps.
        assert_eq!(best(&song(None, 319_001, 0)), Some(Quality::ExHigh));
        assert_eq!(best(&song(None, 319_000, 0)), Some(Quality::Higher));
        assert_eq!(best(&song(None, 999_000, 1 << 12)), Some(Quality::HiRes));
        assert_eq!(best(&song(None, 0, 0)), None);
    }

    #[test]
    fn special_qualities_fall_back_along_their_order() {
        use Quality::*;

        const EFFECT: i64 = 1 << 17;
        const MASTER: i64 = 1 << 16;
        for (wanted, flags, asked) in [
            (Standard, MASTER, Standard),
            (JyMaster, EFFECT, JyEffect),
            (JyEffect, MASTER, HiRes),
            (Dolby, MASTER | EFFECT, JyMaster),
        ] {
            assert_eq!(quality_to_ask(wanted, flags), asked, "{wanted:?} {flags:b}");
        }
    }

    #[test]
    fn bought_files_are_sealed_only_when_all_are() {
        for (flag, payed, sealed) in [
            (0, 0, false),
            (4, 0, true),
            (4, 1, true),
            (4, 2, false),
            (4, 4, false),
            (32, 4, true),
        ] {
            assert_eq!(is_sealed(flag, payed), sealed, "{flag} {payed}");
        }
    }
}
