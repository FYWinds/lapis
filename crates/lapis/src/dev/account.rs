//! Options for the account, signing in and the end of a session.

use gpui::App;
use lapis_devtools::Choice;
use lapis_fixtures::{Listing, Phone, Signer, ways_to_end};
use lapis_model::Membership;

use super::{Named, deeds, has_services, made_up};
use crate::engine::Change;

pub fn offer(cx: &mut App) {
    lapis_devtools::offer(
        cx,
        Choice::of(
            "phone",
            "扫码登录的过程",
            &Phone::ALL,
            |cx| made_up(cx).phone(),
            |phone, cx| made_up(cx).set_phone(phone),
        )
        .note("从下一个二维码起生效"),
    );
    const LEVELS: [Named<Membership>; 3] = [
        (Membership::None, "none", "非会员"),
        (Membership::Vip, "vip", "VIP"),
        (Membership::Svip, "svip", "SVIP"),
    ];
    lapis_devtools::offer(
        cx,
        Choice::of(
            "membership",
            "会员类型",
            &LEVELS,
            |cx| {
                let account = made_up(cx).me();
                account.map_or(Membership::Vip, |account| account.membership)
            },
            |level, cx| {
                made_up(cx).set_membership(level);
                if let (true, Some(account)) = (has_services(cx), made_up(cx).me()) {
                    crate::app::session::change(Change::Refreshed(account), cx);
                }
            },
        ),
    );
    let lasts = std::iter::once((None, "lasts", "不操作"));
    let ends = (0..).zip(ways_to_end());
    let ends = ends.map(|(at, (id, name, _))| (Some(at), id, name));
    deeds(
        "session",
        "登录失效",
        "选择后立即失效",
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
                (false, "clean", "清除保存的登录信息"),
                (true, "stays", "登录信息清除失败"),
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
        .note("从下一次连接起生效"),
    );
    lapis_devtools::offer(
        cx,
        Choice::of(
            "devices",
            "登录设备列表",
            &Listing::ALL,
            |cx| made_up(cx).listing(),
            |how, cx| made_up(cx).set_listing(how),
        )
        .note("从下一次加载或操作起生效"),
    );
}
