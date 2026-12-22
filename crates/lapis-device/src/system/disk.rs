use std::{fs::OpenOptions, mem::offset_of, os::windows::fs::OpenOptionsExt};

use windows_sys::Win32::{
    Storage::{
        FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE},
        IscsiDisc::{IOCTL_SCSI_MINIPORT, SRB_IO_CONTROL},
    },
    System::Ioctl::{
        DRIVERSTATUS, ID_CMD, IDENTIFY_BUFFER_SIZE, IDEREGS, IOCTL_STORAGE_GET_MEDIA_SERIAL_NUMBER,
        IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery, SENDCMDINPARAMS, SENDCMDOUTPARAMS,
        SMART_RCV_DRIVE_DATA, STORAGE_DEVICE_DESCRIPTOR, STORAGE_PROPERTY_QUERY,
        StorageDeviceProperty,
    },
};

use super::{control, is_elevated};
use crate::derive::{DiskSerial, IdentifyData, identified_serial};

const DRIVES: u8 = 16;
const SCSI_PORTS: u8 = 16;
/// Each port of the miniport interface has a master and a slave.
const DRIVES_PER_PORT: u8 = 2;

/// Of the miniport interface; not in the Windows metadata.
const IOCTL_SCSI_MINIPORT_IDENTIFY: u32 = 0x001B_0501;

/// `None` when no disk answers.
pub fn disk_serial() -> Option<DiskSerial> {
    let identified = is_elevated().then(|| {
        identified_serial((0..DRIVES).filter_map(identify_by_smart))
            .or_else(|| identified_serial(scsi_identify_answers()))
    });
    identified
        .flatten()
        .or_else(|| (0..DRIVES).find_map(storage_serial))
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

const IDENTIFY_ANSWER: usize = size_of::<SENDCMDOUTPARAMS>() + IDENTIFY_BUFFER_SIZE as usize;

fn identify_command(drive: u8) -> SENDCMDINPARAMS {
    SENDCMDINPARAMS {
        cBufferSize: IDENTIFY_BUFFER_SIZE,
        irDriveRegs: IDEREGS {
            bSectorCountReg: 1,
            bSectorNumberReg: 1,
            bDriveHeadReg: 0xA0 | (drive & 1) << 4,
            bCommandReg: ID_CMD as u8,
            ..Default::default()
        },
        bDriveNumber: drive,
        bReserved: [0; 3],
        dwReserved: [0; 4],
        bBuffer: [0],
    }
}

/// The sector in a `SENDCMDOUTPARAMS`, unless the drive reported an error. A
/// driver that ignored the command leaves it blank.
fn identify_data(answer: &[u8]) -> Option<IdentifyData> {
    const ERROR: usize =
        offset_of!(SENDCMDOUTPARAMS, DriverStatus) + offset_of!(DRIVERSTATUS, bDriverError);
    const DATA: usize = offset_of!(SENDCMDOUTPARAMS, bBuffer);

    let data = answer.get(DATA..)?.first_chunk()?;
    (answer[ERROR] == 0 && *data != [0; 512]).then_some(*data)
}

fn open_read_write(path: String) -> Option<std::fs::File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(path)
        .ok()
}

fn identify_by_smart(drive: u8) -> Option<IdentifyData> {
    let device = open_read_write(format!(r"\\.\PhysicalDrive{drive}"))?;
    let mut answer = [0; IDENTIFY_ANSWER];
    let length = control(
        &device,
        SMART_RCV_DRIVE_DATA,
        Some(&identify_command(drive)),
        &mut answer,
    )?;
    identify_data(&answer[..length])
}

fn scsi_identify_answers() -> impl Iterator<Item = IdentifyData> {
    (0..SCSI_PORTS)
        .filter_map(|port| open_read_write(format!(r"\\.\Scsi{port}:")))
        .flat_map(|port| {
            (0..DRIVES_PER_PORT).filter_map(move |drive| identify_by_miniport(&port, drive))
        })
}

fn identify_by_miniport(port: &std::fs::File, drive: u8) -> Option<IdentifyData> {
    #[repr(C, packed)]
    struct Request {
        header: SRB_IO_CONTROL,
        command: SENDCMDINPARAMS,
    }
    const HEADER: usize = size_of::<SRB_IO_CONTROL>();

    let request = Request {
        header: SRB_IO_CONTROL {
            HeaderLength: HEADER as u32,
            Signature: *b"SCSIDISK",
            Timeout: 10_000,
            ControlCode: IOCTL_SCSI_MINIPORT_IDENTIFY,
            ReturnCode: 0,
            Length: IDENTIFY_ANSWER as u32,
        },
        command: identify_command(drive),
    };
    let mut answer = [0; HEADER + IDENTIFY_ANSWER];
    let length = control(port, IOCTL_SCSI_MINIPORT, Some(&request), &mut answer)?;
    identify_data(answer[..length].get(HEADER..)?)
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

    #[test]
    fn identify_answers() {
        let mut answer = vec![0; IDENTIFY_ANSWER];
        assert_eq!(identify_data(&answer), None);
        answer[16] = 7;
        assert_eq!(identify_data(&answer).map(|data| data[0]), Some(7));
        assert!(identify_data(&answer[..528]).is_some());
        assert_eq!(identify_data(&answer[..527]), None);
        answer[4] = 1;
        assert_eq!(identify_data(&answer), None);
    }
}
