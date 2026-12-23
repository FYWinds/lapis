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

/// Returns `None` if no disk responds.
///
/// Only uses queries that any user may send. With administrator rights, a drive
/// also accepts `IDENTIFY` directly, which the official client uses, but this can
/// return the same serial number in a different form. The identity is computed
/// once and saved, so if the first start happened to be elevated, it would
/// permanently differ from what this machine normally returns.
pub fn disk_serial() -> Option<DiskSerial> {
    (0..DRIVES).find_map(storage_serial)
}

/// Returns the response of a drive, even if its serial number is empty.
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
    // MEDIA_SERIAL_NUMBER_DATA: four 32-bit fields, followed by the text.
    let serial = answer[..length].get(16..).unwrap_or_default();
    Some(DiskSerial::Media(until_nul(serial).to_vec()))
}

/// Returns the serial number from a storage device descriptor, or an empty slice.
fn descriptor_serial(descriptor: &[u8]) -> &[u8] {
    const OFFSET: usize = offset_of!(STORAGE_DEVICE_DESCRIPTOR, SerialNumberOffset);

    let offset = descriptor
        .get(OFFSET..)
        .and_then(|rest| rest.first_chunk())
        .map_or(0, |bytes| u32::from_ne_bytes(*bytes) as usize);
    // Zero means that there is no serial number. Some drivers use an offset beyond
    // the end instead.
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

    #[test]
    fn a_descriptor_may_point_nowhere() {
        let serial = |offset: u32| {
            let mut bytes = vec![0; 40];
            bytes[24..28].copy_from_slice(&offset.to_ne_bytes());
            bytes.extend_from_slice(b"  SERIAL_1\0rest");
            descriptor_serial(&bytes).to_vec()
        };
        assert_eq!(serial(40), b"  SERIAL_1");
        for offset in [0, 55, u32::MAX] {
            assert_eq!(serial(offset), b"", "{offset}");
        }
        assert_eq!(descriptor_serial(&[0; 26]), b"");
    }
}
