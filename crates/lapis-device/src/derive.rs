//! How the identity is computed from what the machine reports. Nothing here
//! touches the system.

use md5::Md5;
use sha1::{Digest, Sha1};

/// A 6-byte hardware address.
pub type Mac = [u8; 6];

/// The sector a drive answers `IDENTIFY DEVICE` with.
pub type IdentifyData = [u8; 512];

/// A drive's serial number together with where it came from, because the source
/// decides how it is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiskSerial {
    /// From `IDENTIFY`. Empty when a drive answered without a usable serial.
    Identify(Vec<u8>),
    /// From the storage property query.
    Property(Vec<u8>),
    /// From the media serial number query.
    Media(Vec<u8>),
}

const UPPER: &[u8; 16] = b"0123456789ABCDEF";
const LOWER: &[u8; 16] = b"0123456789abcdef";

// The service expects these bytes whatever the code page of the system is, so
// they are spelled out in GBK.
const HOST_PREFIX: &[u8] = b"\xD6\xF7\xBB\xFA:";
const DESKTOP: &[u8] = b"\xCC\xA8\xCA\xBD\xB5\xE7\xC4\xD4";
const LAPTOP: &[u8] = b"\xB1\xCA\xBC\xC7\xB1\xBE\xB5\xE7\xC4\xD4";

fn push_hex(out: &mut String, bytes: &[u8], digits: &[u8; 16]) {
    out.reserve(bytes.len() * 2);
    for byte in bytes {
        out.push(char::from(digits[usize::from(byte >> 4)]));
        out.push(char::from(digits[usize::from(byte & 0xF)]));
    }
}

pub fn device_id(sid: Option<&str>, adapter: Option<Mac>) -> String {
    let head = Sha1::digest(sid.unwrap_or("neteasecloudmusic"));
    device_id_from(&head.into(), adapter)
}

pub fn device_id_from(head: &[u8; 20], adapter: Option<Mac>) -> String {
    let mut id = String::with_capacity(52);
    push_hex(&mut id, head, UPPER);
    if let Some(mac) = adapter {
        push_hex(&mut id, &mac, UPPER);
    }
    id
}

/// Joins the four segments. An empty segment still gets its separator, except
/// that nothing separates an empty beginning from what follows.
pub fn client_sign(segments: [&str; 4]) -> String {
    let mut sign = String::with_capacity(segments.iter().map(|s| s.len() + 3).sum());
    for segment in segments {
        if !sign.is_empty() {
            sign.push_str("@@@");
        }
        sign.push_str(segment);
    }
    sign
}

/// Whether an address can stand for a network card.
pub fn is_usable(mac: &Mac) -> bool {
    *mac != [0xFF; 6] && mac[..5] != [0; 5]
}

pub fn mac_segment(mac: Option<Mac>) -> String {
    let mut segment = String::with_capacity(17);
    for byte in mac.iter().flatten() {
        if !segment.is_empty() {
            segment.push(':');
        }
        push_hex(&mut segment, &[*byte], UPPER);
    }
    segment
}

pub fn disk_segment(serial: &DiskSerial) -> String {
    match serial {
        // Not encoded, so bytes that cannot be sent make it unusable.
        DiskSerial::Identify(raw) => std::str::from_utf8(raw)
            .ok()
            .filter(|s| s.bytes().all(|b| matches!(b, b' '..=b'~')))
            .map(filter_serial)
            .unwrap_or_default(),
        DiskSerial::Property(raw) => match unswap_hex(raw) {
            Some(serial) => filter_serial(&encode_serial(&serial)),
            None => filter_serial(&encode_serial(raw)),
        },
        DiskSerial::Media(raw) => filter_serial(&encode_serial(raw)),
    }
}

fn is_plain(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b' ' | b'-')
}

/// Older drivers report the serial as hex digits with each pair of bytes
/// swapped. `None` when `raw` is not written that way.
fn unswap_hex(raw: &[u8]) -> Option<Vec<u8>> {
    let half = raw.len() / 2;
    let digit = |at: usize| {
        raw.get(at)
            .and_then(|b| char::from(*b).to_digit(16))
            .unwrap_or(0) as u8
    };
    let decoded: Vec<u8> = (0..raw.len())
        .step_by(4)
        .flat_map(|group| [group + 2, group])
        .map(|at| digit(at) << 4 | digit(at + 1))
        .filter(|byte| *byte != 0)
        .collect();
    let plain = half > 0 && decoded.get(..half)?.iter().copied().all(is_plain);
    plain.then_some(decoded)
}

fn encode_serial(serial: &[u8]) -> String {
    if serial.iter().copied().all(is_plain) {
        return serial.iter().copied().map(char::from).collect();
    }
    let mut hex = String::new();
    push_hex(&mut hex, serial, UPPER);
    hex
}

/// Trims an ASCII serial number and drops the ones that identify nothing.
fn filter_serial(serial: &str) -> String {
    const PLACEHOLDERS: [&str; 5] = ["unknow", "oem", "o.e.m", "invalid", "diy"];

    let serial = serial.trim();
    let serial = if serial.len() >= 80 {
        &serial[..79]
    } else {
        serial
    };
    if serial.len() < 6 || serial.bytes().all(|b| b.is_ascii_digit()) {
        return String::new();
    }
    let lower = serial.to_ascii_lowercase();
    if PLACEHOLDERS.iter().any(|word| lower.contains(word)) {
        return String::new();
    }
    serial.to_owned()
}

/// The first usable serial among the drives that answered `IDENTIFY`; `None`
/// when none answered at all.
pub fn identified_serial(answers: impl IntoIterator<Item = IdentifyData>) -> Option<DiskSerial> {
    let mut answered = false;
    for data in answers {
        answered = true;
        if let Some(serial) = identify_serial(&data) {
            return Some(DiskSerial::Identify(serial));
        }
    }
    answered.then(|| DiskSerial::Identify(Vec::new()))
}

/// Words 10 to 19, the first character of each in its high byte.
fn identify_serial(data: &IdentifyData) -> Option<Vec<u8>> {
    let mut serial: Vec<u8> = data[20..40]
        .as_chunks::<2>()
        .0
        .iter()
        .flat_map(|[low, high]| [*high, *low])
        .collect();
    if !serial[0].is_ascii_alphanumeric() && !serial[19].is_ascii_alphanumeric() {
        return None;
    }
    if let Some(end) = serial.iter().position(|b| *b == 0) {
        serial.truncate(end);
    }
    Some(serial)
}

/// The description of the machine that goes into the last segment. Names are in
/// the code page of the system.
pub fn host(manufacturer: Option<&[u8]>, product: Option<&[u8]>, laptop: bool) -> Vec<u8> {
    let Some(product) = product else {
        return Vec::new();
    };
    let mut host = HOST_PREFIX.to_vec();
    if let Some(manufacturer) = manufacturer {
        host.extend_from_slice(manufacturer);
        host.push(b' ');
    }
    host.extend_from_slice(product);
    host.push(b' ');
    host.extend_from_slice(if laptop { LAPTOP } else { DESKTOP });
    host
}

pub fn device_uuid(mac: &str, disk: &str, host: &[u8]) -> String {
    if mac.is_empty() && disk.is_empty() {
        return String::new();
    }
    let digest = Md5::new()
        .chain_update(mac)
        .chain_update(disk)
        .chain_update(host)
        .finalize();
    device_uuid_from(&digest.into())
}

pub fn device_uuid_from(digest: &[u8; 16]) -> String {
    let mut uuid = String::with_capacity(64);
    push_hex(&mut uuid, digest, LOWER);
    let check = Md5::digest(&uuid);
    push_hex(&mut uuid, &check, LOWER);
    uuid
}

/// `product` is what `GetProductInfo` answers. An edition without a word of its
/// own leaves its place between the hyphens empty.
///
/// Versions before 10, service packs and 32-bit systems have forms too, but
/// this client does not run there.
pub fn osver(major: u32, build: u32, product: u32) -> String {
    let version = match (major, build) {
        (11.., _) => "Newest",
        (_, 22000..) => "11",
        _ => "10",
    };
    let edition = match product {
        0x01 => "Ultimate-Edition",
        0x02 => "Home-Basic-Edition",
        0x03 => "Home-Premium-Edition",
        0x04 | 0x0A => "Enterprise-Edition",
        0x06 => "Business-Edition",
        0x07 => "Standard-Edition",
        0x08 => "Datacenter-Edition",
        0x09 => "Small-Business-Server",
        0x0B => "Starter-Edition",
        0x0C => "Datacenter-Edition-core-installation",
        0x0D => "Standard-Edition-core-installation",
        0x0E => "Enterprise-Edition-core-installation",
        0x0F => "Enterprise-Edition-for-Itanium-based-Systems",
        0x11 => "Web-Server-Edition",
        0x12 => "Cluster-Server-Edition",
        0x19 => "Small-Business-Server-Premium-Edition",
        0x30 => "Professional",
        0x62 => "Home-N",
        0x63 => "Home-China",
        0x64 => "Home-Single-Language",
        0x65 => "Home",
        _ => "",
    };
    format!("Microsoft-Windows-{version}-{edition}-build-{build}-64bit")
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAC: Mac = [0x02, 0x00, 0x5E, 0x10, 0x20, 0x30];
    const DISK: &str = "414243445F303132335F343536375F383945462E";
    const DESKTOP_UUID: &str = "6116313405201e02dc1f6663a36ecc4f7bc47910c6fe436394f3a3e7dd7615c9";

    fn property(raw: &str) -> String {
        disk_segment(&DiskSerial::Property(raw.into()))
    }

    fn acme(laptop: bool) -> Vec<u8> {
        host(Some(b"ACME Corp."), Some(b"Model X1"), laptop)
    }

    /// The sector of a drive with this serial, padded with spaces.
    fn identify(serial: &[u8]) -> IdentifyData {
        let mut text = [b' '; 20];
        text[..serial.len()].copy_from_slice(serial);
        let mut data = [0; 512];
        for (at, byte) in text.into_iter().enumerate() {
            data[20 + (at ^ 1)] = byte;
        }
        data
    }

    #[test]
    fn device_id_vectors() {
        assert_eq!(
            device_id(
                Some("S-1-5-21-1111111111-2222222222-3333333333-1001"),
                Some(MAC)
            ),
            "E2048BEADFBAA3CD2FEF85EE2D697D4427614B0C02005E102030"
        );
        assert_eq!(
            device_id(None, Some(MAC)),
            "13DBD0ECE2A75A61C2C270B9182697750C61268F02005E102030"
        );
        assert_eq!(
            device_id(None, None),
            "13DBD0ECE2A75A61C2C270B9182697750C61268F"
        );
    }

    #[test]
    fn disk_vectors() {
        assert_eq!(property("ABCD_0123_4567_89EF."), DISK);
        assert_eq!(
            property("E000_1111_2222_3333_4444_5555_6666_7777."),
            "453030305F313131315F323232325F333333335F343434345F353535355F363636365F373737372"
        );
        assert_eq!(property("     WD-WX11A123456"), "WD-WX11A123456");
        assert_eq!(property("4457572D31584131323134333635"), "WD-WX11A123456");
        assert_eq!(property("1234567890"), "");
    }

    #[test]
    fn only_property_serials_are_unswapped() {
        let swapped = "4457572D31584131323134333635";
        assert_eq!(disk_segment(&DiskSerial::Media(swapped.into())), swapped);
        assert_eq!(disk_segment(&DiskSerial::Identify(swapped.into())), swapped);
    }

    #[test]
    fn odd_serials_do_not_break_unswapping() {
        for length in 0..9 {
            let raw = "4457572D3".as_bytes()[..length].to_vec();
            disk_segment(&DiskSerial::Property(raw));
        }
        // Not text at all: written as hex.
        assert_eq!(
            disk_segment(&DiskSerial::Property(vec![0xFF, 0x80, 0x01])),
            "FF8001"
        );
    }

    #[test]
    fn filter_drops_what_identifies_nothing() {
        let without_spaces = |s: &str| filter_serial(&s.replace(' ', ""));
        assert_eq!(without_spaces("To be filled by O.E.M."), "");
        assert_eq!(without_spaces("PF 12AB CD"), "PF12ABCD");
        assert_eq!(filter_serial(""), "");

        assert_eq!(filter_serial(" AB123 "), "");
        assert_eq!(filter_serial("AB1234"), "AB1234");
        for placeholder in ["Unknown", "OEM-1234", "INVALID", "xxDIYxx"] {
            assert_eq!(filter_serial(placeholder), "", "{placeholder}");
        }

        assert_eq!(filter_serial(&"A".repeat(79)).len(), 79);
        assert_eq!(filter_serial(&"A".repeat(80)).len(), 79);
        // Cut first: what is left here is only digits.
        assert_eq!(filter_serial(&format!("{}A", "1".repeat(79))), "");
    }

    #[test]
    fn identify_serials() {
        let blank = identify(b"");
        let usable = identify(b"WD_1234.X");
        assert_eq!(identified_serial([]), None);
        assert_eq!(
            identified_serial([blank]),
            Some(DiskSerial::Identify(Vec::new()))
        );
        // Stays as it is, unlike a serial from the property query.
        let serial = identified_serial([blank, usable]).unwrap();
        assert_eq!(disk_segment(&serial), "WD_1234.X");

        // Right-aligned: accepted by its last character.
        let serial = identified_serial([identify(b"           WD1234567")]).unwrap();
        assert_eq!(disk_segment(&serial), "WD1234567");

        let serial = identified_serial([identify(b"WD12345\0\0\0")]).unwrap();
        assert_eq!(disk_segment(&serial), "WD12345");

        let serial = identified_serial([identify(b"WD\x01\xFF12345")]).unwrap();
        assert_eq!(disk_segment(&serial), "");
    }

    #[test]
    fn device_uuid_vectors() {
        assert_eq!(
            acme(false),
            b"\xd6\xf7\xbb\xfa\x3a\x41\x43\x4d\x45\x20\x43\x6f\x72\x70\x2e\x20\
              \x4d\x6f\x64\x65\x6c\x20\x58\x31\x20\xcc\xa8\xca\xbd\xb5\xe7\xc4\xd4"
        );
        let mac = mac_segment(Some(MAC));
        assert_eq!(device_uuid(&mac, DISK, &acme(false)), DESKTOP_UUID);
        assert_eq!(
            device_uuid(&mac, DISK, &acme(true)),
            "8c888855b7366007baab550726f74979dc3eb2923c7626b4eba2999b31a0c229"
        );
        assert_eq!(device_uuid("", "", &acme(false)), "");
    }

    #[test]
    fn host_without_names() {
        assert_eq!(host(Some(b"ACME Corp."), None, false), b"");
        assert_eq!(
            host(None, Some(b"X1"), false),
            b"\xD6\xF7\xBB\xFA:X1 \xCC\xA8\xCA\xBD\xB5\xE7\xC4\xD4"
        );
    }

    #[test]
    fn client_sign_vectors() {
        let mac = mac_segment(Some(MAC));
        assert_eq!(
            client_sign([&mac, DISK, "", DESKTOP_UUID]),
            "02:00:5E:10:20:30@@@414243445F303132335F343536375F383945462E@@@@@@\
             6116313405201e02dc1f6663a36ecc4f7bc47910c6fe436394f3a3e7dd7615c9"
        );
        assert_eq!(
            client_sign([&mac, DISK, "PF12ABCD", DESKTOP_UUID]),
            "02:00:5E:10:20:30@@@414243445F303132335F343536375F383945462E@@@PF12ABCD@@@\
             6116313405201e02dc1f6663a36ecc4f7bc47910c6fe436394f3a3e7dd7615c9"
        );
        let uuid = device_uuid("", DISK, &acme(false));
        assert_eq!(
            client_sign(["", DISK, "", &uuid]),
            "414243445F303132335F343536375F383945462E@@@@@@\
             94d9964427a1a7d5cbbdb131f03764b843eac8ed8fed99e96c90c451c23a640d"
        );
        assert_eq!(client_sign(["", "", "", ""]), "");
    }

    #[test]
    fn osver_vectors() {
        for (major, build, product, expected) in [
            (10, 22000, 0x63, "11-Home-China-build-22000"),
            (10, 21999, 0x04, "10-Enterprise-Edition-build-21999"),
            (10, 22631, 0x79, "11--build-22631"),
            (10, 26100, 0x30, "11-Professional-build-26100"),
            (11, 20000, 0x65, "Newest-Home-build-20000"),
        ] {
            assert_eq!(
                osver(major, build, product),
                format!("Microsoft-Windows-{expected}-64bit")
            );
        }
    }

    #[test]
    fn unusable_addresses() {
        assert!(is_usable(&MAC));
        assert!(!is_usable(&[0xFF; 6]));
        assert!(!is_usable(&[0, 0, 0, 0, 0, 1]));
        assert!(is_usable(&[0, 0, 0, 0, 1, 0]));
        assert!(is_usable(&[2, 0, 0, 0, 0, 0]));
    }
}
