//! Where else the made-up account is signed in.

#![cfg_attr(
    not(feature = "devtools"),
    allow(dead_code, reason = "only the development panel has them all")
)]

use std::{collections::HashSet, future};

use lapis_model::{
    Answer, Device, DeviceKey, DeviceKind, Devices, Error, ErrorKind, Membership, Result,
};

use super::backend::{after, now};

/// How asking for the devices goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Listing {
    #[default]
    Few,
    /// As many as there may be.
    Full,
    Loading,
    Fails,
    Offline,
    /// They can be seen, but removing one takes a text message.
    WantsCode,
    /// They can be seen, but not removed.
    Stays,
}

impl Listing {
    /// Identifier and name of each, for the development panel.
    #[cfg(feature = "devtools")]
    pub const ALL: [(Self, &str, &str); 7] = [
        (Self::Few, "few", "四台"),
        (Self::Full, "full", "满了"),
        (Self::Loading, "loading", "一直在加载"),
        (Self::Fails, "fails", "取不到"),
        (Self::Offline, "offline", "没有网络"),
        (Self::WantsCode, "code", "移除要短信验证"),
        (Self::Stays, "stays", "移除不掉"),
    ];
}

#[derive(Default)]
pub struct SignedIn {
    pub how: Listing,
    removed: HashSet<DeviceKey>,
}

const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;

fn all() -> Vec<Device> {
    let device = |key: &str, kind, name: &str, place: &str, by: &str, ago: i64| Device {
        key: DeviceKey(key.into()),
        name: name.into(),
        kind,
        place: (!place.is_empty()).then(|| place.into()),
        last_active: now() - ago,
        signed_in_by: (!by.is_empty()).then(|| by.into()),
        current: key == "here",
    };
    use DeviceKind::{Computer, Phone, Tablet};
    const CODE: &str = "扫码登录";
    const MESSAGE: &str = "手机验证码登录";
    vec![
        device("here", Computer, "书房的电脑", "浙江", CODE, 0),
        device("phone", Phone, "晚舟的手机", "浙江", MESSAGE, 3 * HOUR),
        device("work", Computer, "WORK-PC-0427", "上海", CODE, 2 * DAY),
        device(
            "car",
            Tablet,
            "车里的平板，名字起得特别长所以这里放不下，后面的就省略掉了，指上去能看到全部",
            "江苏",
            "",
            41 * DAY,
        ),
        device("mac", Computer, "剪片子用的笔记本", "浙江", CODE, 58 * DAY),
        device("old", Phone, "旧手机", "", MESSAGE, 130 * DAY),
        device("lounge", Tablet, "客厅的平板", "浙江", CODE, 166 * DAY),
        device("lab", Computer, "LAB-12", "北京", CODE, 203 * DAY),
        device("attic", Computer, "阁楼的旧电脑", "", CODE, 210 * DAY),
        device("spare", Phone, "备用机", "北京", MESSAGE, 240 * DAY),
    ]
}

fn failed(kind: ErrorKind) -> Error {
    Error::new(kind, "made up")
}

impl SignedIn {
    pub fn list(&self, membership: Membership) -> Answer<Devices> {
        let limit = match membership {
            Membership::None => 5,
            Membership::Vip => 8,
            Membership::Svip => 10,
        };
        let answer = match self.how {
            Listing::Loading => return Box::pin(future::pending()),
            Listing::Fails => Err(failed(ErrorKind::Server)),
            Listing::Offline => Err(failed(ErrorKind::Offline)),
            how => {
                let count = if how == Listing::Full {
                    limit as usize
                } else {
                    4
                };
                let mut list = all();
                list.truncate(count);
                list.retain(|device| !self.removed.contains(&device.key));
                Ok(Devices { list, limit })
            }
        };
        after(1_000, move || answer)
    }

    pub fn remove(&mut self, device: &DeviceKey) -> Answer<()> {
        let answer: Result<()> = match self.how {
            Listing::WantsCode => Err(failed(ErrorKind::Verification)),
            Listing::Stays => Err(failed(ErrorKind::Server)),
            _ => {
                self.removed.insert(device.clone());
                Ok(())
            }
        };
        after(500, move || answer)
    }
}
