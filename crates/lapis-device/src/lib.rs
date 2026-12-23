//! The information about the computer that a client sends to the service: the
//! device ([`Identity`]) and the Windows version ([`os_version`]).
//!
//! [`Identity::from_machine`] computes the same values as the official client on
//! this computer. [`Identity::random`] generates a random device for people who
//! do not want to reveal their own.
//!
//! The two are separate because they have different lifetimes. An identity must
//! stay the same, so it is created once and saved. The Windows version changes
//! with every upgrade, so a saved value would become outdated. The official
//! client reads it at every start.

mod derive;
mod system;

use std::fmt;

use serde::{Deserialize, Serialize};

pub use system::os_version;

/// The identity of a device.
///
/// Create it once, save it, and load it from then on. A new one can differ if a
/// network card, a disk or their order has changed, and a random one is always
/// different. The service treats a different identity as another device, and a
/// session belongs to the device on which it was started.
///
/// The Windows version is not included; see [`os_version`].
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Identity {
    /// 52 uppercase hex digits, or 40 on a machine without a network card.
    pub device_id: String,
    /// Four segments separated by `@@@`: the address of a network card, the serial
    /// number of a disk, an empty segment, and a digest of the first two and the
    /// model.
    pub client_sign: String,
    /// The model name of the machine. May be empty, and may contain spaces and any
    /// other characters chosen by the manufacturer.
    pub mode: String,
}

impl Identity {
    /// Derives the identity from this machine and the Windows user. Values that
    /// cannot be read are omitted or replaced as the format specifies.
    ///
    /// Queries drivers, which can take a while, so do not call it on the UI thread.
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

    /// Generates a random device in the same format, with one network card, one
    /// NVMe disk and no model name. Use it together with [`os_version`], like a
    /// real one.
    pub fn random() -> Self {
        let mut mac: derive::Mac = random_bytes();
        // Real cards have neither the multicast bit nor the "locally administered"
        // bit set.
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

/// Does not print the values, because they identify a person's computer and must
/// not appear in logs.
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

    #[test]
    fn random_identities_have_the_real_format() {
        // Several rounds, because a rule that rejects only some serial numbers
        // would rarely show in a single one.
        for _ in 0..100 {
            let identity = Identity::random();
            assert_eq!(identity.device_id.len(), 52);
            let segments: Vec<&str> = identity.client_sign.split("@@@").collect();
            let [mac, disk, "", uuid] = segments[..] else {
                panic!("{segments:?}");
            };
            assert_eq!(mac.replace(':', ""), identity.device_id[40..]);
            assert_eq!((disk.len(), uuid.len()), (40, 64));
        }
        assert_ne!(Identity::random(), Identity::random());
    }
}
