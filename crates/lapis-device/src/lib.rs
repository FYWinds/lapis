//! What a client tells the service about the computer: which device it is
//! ([`Identity`]), and which Windows it runs ([`os_version`]).
//!
//! [`Identity::from_machine`] computes the same values the service's own client
//! would on this computer. [`Identity::random`] makes up a device instead, for
//! people who do not want theirs known.
//!
//! The two are apart because they live for different times. An identity has to
//! stay the same, so it is made once and saved. The Windows version changes
//! with every upgrade, so a saved one would go stale; the service's own client
//! asks for it at each start.

mod derive;
mod system;

use std::fmt;

use serde::{Deserialize, Serialize};

pub use system::os_version;

/// Which device this is.
///
/// Make one once, save it, and load it from then on. A second one differs as
/// soon as a network card, a disk or their order changed, and a random one
/// differs always; to the service that is another device, and a session belongs
/// to the device it was started on.
///
/// The Windows version is not part of it: see [`os_version`].
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Identity {
    /// 52 upper-case hex digits, or 40 on a machine without a network card.
    pub device_id: String,
    /// Four segments separated by `@@@`: the address of a network card, the
    /// serial number of a disk, nothing, and a digest of both and the model.
    pub client_sign: String,
    /// The model name of the machine; may be empty, and may contain spaces and
    /// any other character its maker put there.
    pub mode: String,
}

impl Identity {
    /// Derives the identity from this machine and the Windows user. What cannot
    /// be read is left out or replaced the way the format provides for.
    ///
    /// Asks drivers, so it can take a while: keep it off the interface thread.
    pub fn from_machine() -> Self {
        let bios = system::bios();
        let mac = derive::mac_segment(system::permanent_mac());
        let disk = system::disk_serial()
            .map(|serial| derive::disk_segment(&serial))
            .unwrap_or_default();
        let host = derive::host(
            bios.manufacturer.as_deref(),
            bios.product.as_deref(),
            system::is_laptop(),
        );
        let uuid = derive::device_uuid(&mac, &disk, &host);

        Self {
            device_id: derive::device_id(system::user_sid().as_deref(), system::first_mac()),
            client_sign: derive::client_sign([&mac, &disk, "", &uuid]),
            mode: bios.model,
        }
    }

    /// Makes up a device in the same format: one network card, one NVMe disk,
    /// no model name. [`os_version`] goes with it as with a real one.
    pub fn random() -> Self {
        let mut mac: derive::Mac = random_bytes();
        // Real cards have neither the group bit nor the "assigned locally" bit.
        mac[0] &= !0b11;
        let digits = u64::from_ne_bytes(random_bytes());
        let serial = format!(
            "{:04X}_{:04X}_{:04X}_{:04X}.",
            digits >> 48,
            digits >> 32 & 0xFFFF,
            digits >> 16 & 0xFFFF,
            digits & 0xFFFF
        );

        let segment = derive::mac_segment(Some(mac));
        let disk = derive::disk_segment(&derive::DiskSerial::Property(serial.into_bytes()));
        let uuid = derive::device_uuid_from(&random_bytes());
        Self {
            device_id: derive::device_id_from(&random_bytes(), Some(mac)),
            client_sign: derive::client_sign([&segment, &disk, "", &uuid]),
            mode: String::new(),
        }
    }
}

/// Says nothing about the values: they identify a person's computer and do not
/// belong in a log.
impl fmt::Debug for Identity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Identity").finish_non_exhaustive()
    }
}

fn random_bytes<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).expect("ProcessPrng, the source on Windows, never fails");
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_hex(text: &str, digits: &str) -> bool {
        text.chars().all(|c| digits.contains(c))
    }

    #[test]
    fn random_identities_have_the_real_format() {
        const UPPER: &str = "0123456789ABCDEF";
        const LOWER: &str = "0123456789abcdef";

        // Many, because a rule that rejects some serials would only show now
        // and then.
        for _ in 0..1000 {
            let identity = Identity::random();
            assert_eq!(identity.device_id.len(), 52);
            assert!(is_hex(&identity.device_id, UPPER));

            let segments: Vec<&str> = identity.client_sign.split("@@@").collect();
            let [mac, disk, board, uuid] = segments[..] else {
                panic!("{} segments", segments.len());
            };
            assert_eq!(mac.replace(':', ""), identity.device_id[40..]);
            assert_eq!(mac.len(), 17);
            assert_eq!(disk.len(), 40);
            assert!(is_hex(disk, UPPER));
            assert_eq!(board, "");
            assert_eq!(uuid.len(), 64);
            assert!(is_hex(uuid, LOWER));
        }
        assert_ne!(Identity::random(), Identity::random());
    }
}
