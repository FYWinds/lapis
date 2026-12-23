//! Checks that the identity of this machine has the right format. Prints only the
//! results, because even a short digest would allow someone to find the hardware
//! address by brute force.

use lapis_device::{Identity, os_version};

fn main() {
    let machine = Identity::from_machine();
    println!("machine");
    describe(&machine);
    verdict("same again", Identity::from_machine() == machine);
    println!("random");
    describe(&Identity::random());
    println!("both");
    verdict("os_version", is_os_version(&os_version()));
}

fn describe(identity: &Identity) {
    let id = &identity.device_id;
    verdict(
        "device_id",
        matches!(id.len(), 40 | 52) && id.bytes().all(is_upper_hex),
    );

    // Split from the end, because an empty first segment has no separator.
    let mut segments = identity.client_sign.rsplit("@@@");
    let mut segment = || segments.next().unwrap_or_default();
    let (uuid, board, disk, mac) = (segment(), segment(), segment(), segment());
    optional("segment 1", mac, |mac| {
        mac.len() == 17
            && mac
                .split(':')
                .all(|byte| byte.len() == 2 && byte.bytes().all(is_upper_hex))
    });
    optional("segment 2", disk, |disk| {
        (6..=79).contains(&disk.len())
            && disk
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'-'))
    });
    verdict("segment 3", board.is_empty());
    optional("segment 4", uuid, |uuid| {
        uuid.len() == 64
            && uuid
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    });
    verdict("no segment 5", segments.next().is_none());
    optional("mode", &identity.mode, |_| true);
}

fn is_upper_hex(byte: u8) -> bool {
    byte.is_ascii_digit() || matches!(byte, b'A'..=b'F')
}

fn is_os_version(text: &str) -> bool {
    text.strip_prefix("Microsoft-Windows-")
        .and_then(|rest| rest.strip_suffix("-64bit"))
        .and_then(|rest| rest.rsplit_once("-build-"))
        .is_some_and(|(_, build)| build.parse::<u32>().is_ok())
}

/// Checks a value that the machine may not have.
fn optional(name: &str, value: &str, is_valid: impl Fn(&str) -> bool) {
    if value.is_empty() {
        println!("  {name:<14}missing");
    } else {
        verdict(name, is_valid(value));
    }
}

fn verdict(name: &str, ok: bool) {
    println!("  {name:<14}{}", if ok { "ok" } else { "WRONG" });
}
