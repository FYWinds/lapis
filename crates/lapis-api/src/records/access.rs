//! What an account may do with a song, worked out from the service's bit sets.

use lapis_model::{Access, Block, Playability, Quality, Tag};
use serde::{Deserialize, Deserializer};
use serde_json::value::RawValue;

use super::json::{anything, lax};

/// What the account may do with a song.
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
    /// Its album is sold ahead of it.
    #[serde(default, deserialize_with = "lax")]
    pub pre_sell: bool,
    /// In the user's cloud drive.
    #[serde(default, deserialize_with = "lax")]
    pub cs: bool,
    #[serde(default, deserialize_with = "lax")]
    pub maxbr: i64,
    pub max_br_level: Option<String>,
    /// What the account can hear, and what it can have as a file.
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
    /// Text or a number; what the numbers mean is not known, only that there is
    /// something.
    #[serde(default, deserialize_with = "anything")]
    pub free_limit_tag_type: Option<String>,
}

/// The privilege inside of a song. An unreadable one does not take the song
/// along, but it does not go unnoticed: without one a song counts as playable.
pub fn embedded<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Privilege>, D::Error> {
    let text = <&'de RawValue>::deserialize(deserializer)?.get();
    Ok(serde_json::from_str(text).unwrap_or_else(|_| {
        log::warn!("an unreadable privilege left out");
        None
    }))
}

const FLAG_EXCLUSIVE: i64 = 1 << 6;
const FLAG_TRIAL: i64 = 1 << 10;
const FLAG_DOWNLOAD_ONLY: i64 = 1 << 11;
/// From this bit on, nobody has said what they mean.
const FLAG_UNKNOWN: i64 = 1 << 22;

const FEE_MEMBERS: i64 = 1;
pub const FEE_ALBUM: i64 = 4;
/// The bits of `payed` that stand for having bought the song or its album. The
/// first one is also there for what comes with a membership.
const PAYED_FOR: i64 = 6;
const FEE_DOWNLOAD_ONLY: i64 = 16;
const FEE_MEMBERS_ONLY: i64 = 32;
const FEE_UNKNOWN: i64 = 64;

const REGION: i64 = -100;

/// A quality's name on the wire, and what tells that a song has it.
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

// The table is looked up by the number of the quality.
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

/// The quality to ask for when `wanted` is set. The plain ones are asked for as
/// they are, since the service steps down by itself; the special ones only for
/// songs that have them.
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

/// `privilege` is missing for songs the service said nothing about.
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

/// Whether the service's own client keeps this file only in its container.
/// Both are from the answer with the address, not from the song's privilege.
pub fn is_sealed(flag: i64, payed: i64) -> bool {
    flag & 4 != 0 && payed & PAYED_FOR == 0 || flag & 32 != 0
}

/// Whether an album is bought, going by its songs; `None` when it is not sold by
/// itself.
pub fn is_bought(songs: &[Privilege]) -> Option<bool> {
    let is_sold = songs.iter().any(|song| song.fee & FEE_ALBUM != 0);
    is_sold.then(|| songs.iter().any(|song| song.payed & PAYED_FOR != 0))
}

/// The first rule that applies decides.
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

/// Several marks can apply. What the user will notice first when playing wins:
/// an excerpt, then free for now, then what kind of payment it takes.
fn tag(p: &Privilege, is_member: bool) -> Option<Tag> {
    let trial = &p.free_trial_privilege;
    let limit = trial.free_limit_tag_type.as_deref();
    // The whole song may be tried.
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

/// The service names the best quality itself; its bit rate and flags do not
/// always agree with that name, so they only stand in for a missing one.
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
            ((320_000, 0, 8, 0, 0, false), Playable),
            ((0, 1024, 1, 0, 0, false), Playable),
            ((0, 0, 0, 0, -200, false), Blocked(NoCopyright)),
            ((0, 0, 0, 0, -100, false), Blocked(Region)),
            ((0, 0, 0, 0, -100, true), Blocked(NoCopyright)),
            ((0, 0, 1, 0, 0, false), Blocked(Payment)),
            ((0, 2048, 1, 0, 0, false), Blocked(DownloadOnly)),
            ((0, 0, 4, 1, 0, false), Blocked(DownloadOnly)),
            ((0, 0, 64, 0, 0, false), Blocked(Unsupported)),
            ((0, 0, 0, 0, 0, false), Blocked(Unknown)),
            // The order of the rules.
            ((0, 1 << 22, 16, 1, -200, true), Blocked(Unsupported)),
            ((0, 0, 1, 1, -200, false), Blocked(DownloadOnly)),
            ((0, 0, 1, 0, -200, false), Blocked(NoCopyright)),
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
            assert_eq!(access.greyed, st < 0, "{row:?}");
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
        assert_eq!(tag(&song(8, 0), false), None);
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
        let own_file = Privilege {
            cs: true,
            ..song(1, 1024)
        };
        assert_eq!(tag(&own_file, false), Some(Tag::Vip));
    }

    #[test]
    fn a_whole_song_on_trial_is_marked_by_its_kind() {
        let song = |flag, kind: Option<&str>| Privilege {
            flag,
            free_trial_privilege: FreeTrial {
                res_consumable: true,
                user_consumable: true,
                free_limit_tag_type: kind.map(str::to_owned),
            },
            ..Privilege::default()
        };
        assert_eq!(tag(&song(1024, None), false), Some(Tag::Trial));
        assert_eq!(tag(&song(0, None), false), Some(Tag::Vip));
        for kind in ["FREE_TAG", "VIP_AND_FREE_TAG"] {
            assert_eq!(tag(&song(1024, Some(kind)), false), Some(Tag::LimitedFree));
        }
    }

    #[test]
    fn the_best_quality_is_the_one_the_service_names() {
        let song = |name: Option<&str>, maxbr, flag| Privilege {
            max_br_level: name.map(str::to_owned),
            maxbr,
            flag,
            ..Privilege::default()
        };
        // Seen for real: the rate says less than the name.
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
        const DOLBY: i64 = 1 << 14;
        for (wanted, flags, asked) in [
            (HiRes, 0, HiRes),
            (Standard, MASTER, Standard),
            (JyMaster, MASTER | EFFECT, JyMaster),
            (JyMaster, EFFECT, JyEffect),
            (JyMaster, DOLBY, HiRes),
            (JyEffect, MASTER, HiRes),
            (Dolby, MASTER | EFFECT, JyMaster),
            (Sky, DOLBY | EFFECT, JyEffect),
            (Vivid, 0, HiRes),
        ] {
            assert_eq!(quality_to_ask(wanted, flags), asked, "{wanted:?} {flags:b}");
        }
    }

    #[test]
    fn quality_names_are_in_the_order_of_the_type() {
        for (at, (quality, name, _)) in QUALITIES.into_iter().enumerate() {
            assert_eq!(quality as usize, at);
            assert_eq!(quality_named(name), Some(quality));
        }
    }

    #[test]
    fn a_tag_of_another_type_does_not_spoil_the_record() {
        for (tag, read) in [
            ("3", Some("3")),
            ("null", None),
            (r#""FREE_TAG""#, Some("FREE_TAG")),
        ] {
            let text = format!(r#"{{"id":1,"freeTrialPrivilege":{{"freeLimitTagType":{tag}}}}}"#);
            let privilege: Privilege = serde_json::from_str(&text).expect("a privilege");
            assert_eq!(
                privilege
                    .free_trial_privilege
                    .free_limit_tag_type
                    .as_deref(),
                read
            );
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

    #[test]
    fn songs_only_this_service_has_are_marked() {
        for (flag, exclusive) in [(64, true), (64 | 4, true), (4, false)] {
            let privilege = Privilege {
                flag,
                ..Privilege::default()
            };
            assert_eq!(access(Some(&privilege), false).exclusive, exclusive);
        }
    }
}
