use std::{fs::OpenOptions, mem::offset_of, os::windows::fs::OpenOptionsExt};

use windows_sys::Win32::{
    Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE},
    System::Ioctl::{
        IOCTL_STORAGE_GET_MEDIA_SERIAL_NUMBER, IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery,
        STORAGE_DEVICE_DESCRIPTOR, STORAGE_PROPERTY_QUERY, StorageDeviceProperty,
    },
};

use super::control;
use crate::derive::DiskSerial;

const DRIVES: u8 = 16;

/// `None` when no disk answers.
///
/// Only asks what any user may ask. With administrator rights a drive can also
/// be sent `IDENTIFY` directly, and the service's own client does that, but the
/// same serial can come out written differently. The identity is computed once
/// and kept, so a first start that happened to be elevated would fix it for
/// good to something other than what this machine normally gives.
pub fn disk_serial() -> Option<DiskSerial> {
    (0..DRIVES).find_map(storage_serial)
}

/// What the first drive that answers says, even if that is an empty serial.
fn storage_serial(drive: u8) -> Option<DiskSerial> {
    let device = OpenOptions::new()
        .access_mode(0)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(format!(r"\\.\PhysicalDrive{drive}"))
        .ok()?;
    let query = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceProperty,
        QueryType: PropertyStandardQuery,
        AdditionalParameters: [0],
    };
    let mut answer = [0; 4096];
    let length = control(
        &device,
        IOCTL_STORAGE_QUERY_PROPERTY,
        Some(&query),
        &mut answer,
    )?;
    let serial = descriptor_serial(&answer[..length]);
    if !serial.is_empty() {
        return Some(DiskSerial::Property(serial.to_vec()));
    }

    let mut answer = [0; 1024];
    let length = control::<()>(
        &device,
        IOCTL_STORAGE_GET_MEDIA_SERIAL_NUMBER,
        None,
        &mut answer,
    )
    .unwrap_or(0);
    // MEDIA_SERIAL_NUMBER_DATA: four 32-bit fields, then the text.
    let serial = answer[..length].get(16..).unwrap_or_default();
    Some(DiskSerial::Media(until_nul(serial).to_vec()))
}

/// The serial number in a storage device descriptor; empty when it has none.
fn descriptor_serial(descriptor: &[u8]) -> &[u8] {
    const OFFSET: usize = offset_of!(STORAGE_DEVICE_DESCRIPTOR, SerialNumberOffset);

    let offset = descriptor
        .get(OFFSET..)
        .and_then(|rest| rest.first_chunk())
        .map_or(0, |bytes| u32::from_ne_bytes(*bytes) as usize);
    // Zero says there is no serial; some drivers say it with an offset that
    // points nowhere.
    match offset {
        0 => &[],
        _ => until_nul(descriptor.get(offset..).unwrap_or_default()),
    }
}

fn until_nul(text: &[u8]) -> &[u8] {
    text.split(|byte| *byte == 0).next().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn descriptor(offset: u32) -> Vec<u8> {
        let mut bytes = vec![0; 40];
        bytes[24..28].copy_from_slice(&offset.to_ne_bytes());
        bytes.extend_from_slice(b"  SERIAL_1\0rest");
        bytes
    }

    #[test]
    fn descriptors_that_have_no_serial_or_a_broken_one() {
        assert_eq!(descriptor_serial(&descriptor(40)), b"  SERIAL_1");
        assert_eq!(descriptor_serial(&descriptor(51)), b"rest");
        for offset in [0, 55, 1000, u32::MAX] {
            assert_eq!(descriptor_serial(&descriptor(offset)), b"", "{offset}");
        }
        assert_eq!(descriptor_serial(&[0; 26]), b"");
    }
}
