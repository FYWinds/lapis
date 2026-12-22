//! Shows what the identity of this machine looks like without showing it.

use lapis_device::{Identity, os_version};
use sha2::{Digest, Sha256};

fn main() {
    println!("machine");
    describe(&Identity::from_machine());
    println!("random");
    describe(&Identity::random());
    println!("both");
    line("os_version", &os_version());
}

fn describe(identity: &Identity) {
    line("device_id", &identity.device_id);
    line("client_sign", &identity.client_sign);
    for (index, segment) in identity.client_sign.split("@@@").enumerate() {
        line(&format!("  segment {}", index + 1), segment);
    }
    line("mode", &identity.mode);
}

fn line(name: &str, value: &str) {
    let digest = Sha256::digest(value);
    println!(
        "  {name:<14}{:>4} chars  {:<6}  {:02x}{:02x}{:02x}{:02x}",
        value.chars().count(),
        if value.is_empty() { "empty" } else { "filled" },
        digest[0],
        digest[1],
        digest[2],
        digest[3],
    );
}
