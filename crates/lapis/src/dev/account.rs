//! Who is signed in, how signing in goes, and how it ends.

use gpui::App;
use lapis_devtools::Choice;
use lapis_model::Membership;

use super::{Named, deeds, has_services, made_up};
use crate::{
    engine::Change,
    fixtures::{Listing, Phone, Signer, ways_to_end},
    services,
};

pub fn offer(cx: &mut App) {
    lapis_devtools::offer(
        cx,
        Choice::of(
            "phone",
            "登录时手机怎么做",
            &Phone::ALL,
            |cx| made_up(cx).phone(),
            |phone, cx| made_up(cx).set_phone(phone),
        )
        .note("从下一张二维码开始"),
    );
    const LEVELS: [Named<Membership>; 3] = [
        (Membership::None, "none", "不是会员"),
        (Membership::Vip, "vip", "VIP"),
        (Membership::Svip, "svip", "SVIP"),
    ];
    lapis_devtools::offer(
        cx,
        Choice::of(
            "membership",
            "账号的会员",
            &LEVELS,
            |cx| {
                let account = made_up(cx).me();
                account.map_or(Membership::Vip, |account| account.membership)
            },
            |level, cx| {
                made_up(cx).set_membership(level);
                if let (true, Some(account)) = (has_services(cx), made_up(cx).me()) {
                    services::change_account(Change::Refreshed(account), cx);
                }
            },
        ),
    );
    let lasts = std::iter::once((None, "lasts", "没有失效"));
    let ends = (0..).zip(ways_to_end());
    let ends = ends.map(|(at, (id, name, _))| (Some(at), id, name));
    deeds(
        "session",
        "登录失效",
        "点一下就发生",
        &lasts.chain(ends).collect::<Vec<_>>(),
        |at, cx| {
            let way = at.and_then(|at| ways_to_end().into_iter().nth(at));
            if let Some((.., end)) = way {
                made_up(cx).end_session(end);
            }
        },
        cx,
    );
    lapis_devtools::offer(
        cx,
        Choice::of(
            "sign-out",
            "退出登录时",
            &[
                (false, "clean", "清掉保存的登录"),
                (true, "stays", "清不掉"),
            ],
            |cx| made_up(cx).session_stays(),
            |stays, cx| made_up(cx).set_session_stays(stays),
        ),
    );
    lapis_devtools::offer(
        cx,
        Choice::of(
            "signer",
            "签名服务",
            &Signer::ALL,
            |cx| made_up(cx).signer().signer(),
            |signer, cx| made_up(cx).signer().set_signer(signer),
        )
        .note("从下一次连接开始"),
    );
    lapis_devtools::offer(
        cx,
        Choice::of(
            "devices",
            "登录的设备",
            &Listing::ALL,
            |cx| made_up(cx).listing(),
            |how, cx| made_up(cx).set_listing(how),
        )
        .note("从下一次开始"),
    );
}
