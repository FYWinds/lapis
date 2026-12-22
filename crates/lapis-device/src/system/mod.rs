//! Reads the machine. Every function answers with what it could get; nothing
//! here fails loudly, because each value has a defined way to be missing.

mod disk;
mod network;

use std::{
    fs::File,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{null, null_mut},
};

use windows_registry::LOCAL_MACHINE;
use windows_sys::{
    Wdk::System::SystemServices::RtlGetVersion,
    Win32::{
        Devices::DeviceAndDriverInstallation::{
            DIGCF_ALLCLASSES, DIGCF_PRESENT, SP_DEVINFO_DATA, SPDRP_HARDWAREID,
            SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW,
            SetupDiGetDeviceRegistryPropertyW,
        },
        Foundation::{
            ERROR_INSUFFICIENT_BUFFER, GetLastError, INVALID_HANDLE_VALUE, LocalFree,
            STATUS_SUCCESS,
        },
        Globalization::{CP_ACP, WideCharToMultiByte},
        Security::{
            Authorization::ConvertSidToStringSidW, GetTokenInformation, TOKEN_ELEVATION,
            TOKEN_INFORMATION_CLASS, TOKEN_QUERY, TOKEN_USER, TokenElevation, TokenUser,
        },
        System::{
            IO::DeviceIoControl,
            SystemInformation::{GetProductInfo, OSVERSIONINFOW},
            Threading::{GetCurrentProcess, OpenProcessToken},
        },
    },
};

pub use disk::disk_serial;
pub use network::{first_mac, permanent_mac};

/// What the firmware calls this machine.
pub struct Bios {
    /// In the code page of the system, like `product`.
    pub manufacturer: Option<Vec<u8>>,
    pub product: Option<Vec<u8>>,
    /// The product name as text; empty when there is none.
    pub model: String,
}

pub fn bios() -> Bios {
    let key = LOCAL_MACHINE.open(r"HARDWARE\DESCRIPTION\System\BIOS").ok();
    let read = |name| {
        key.as_ref()
            .and_then(|key| key.get_string(name).ok())
            .unwrap_or_default()
    };
    let code_page = system_code_page();
    let model = read("SystemProductName");
    Bios {
        manufacturer: to_code_page(&read("SystemManufacturer"), code_page),
        product: to_code_page(&model, code_page),
        model,
    }
}

/// The code page Windows was set up with. `CP_ACP` can be something else: a
/// program may choose UTF-8 for itself in its manifest.
fn system_code_page() -> u32 {
    LOCAL_MACHINE
        .open(r"SYSTEM\CurrentControlSet\Control\Nls\CodePage")
        .and_then(|key| key.get_string("ACP"))
        .ok()
        .and_then(|page| page.parse().ok())
        .unwrap_or(CP_ACP)
}

/// `None` for empty text.
fn to_code_page(text: &str, code_page: u32) -> Option<Vec<u8>> {
    let wide: Vec<u16> = text.encode_utf16().collect();
    // No code page Windows can be set up with takes more than four bytes.
    let mut bytes = vec![0; wide.len() * 4];
    // SAFETY: both buffers are passed with their own lengths.
    let written = unsafe {
        WideCharToMultiByte(
            code_page,
            0,
            wide.as_ptr(),
            wide.len() as i32,
            bytes.as_mut_ptr(),
            bytes.len() as i32,
            null(),
            null_mut(),
        )
    };
    bytes.truncate(usize::try_from(written).unwrap_or(0));
    (!bytes.is_empty()).then_some(bytes)
}

/// The Windows user this process runs as, as `S-1-…`.
pub fn user_sid() -> Option<String> {
    // SAFETY: a TOKEN_USER is what TokenUser answers with.
    let user = unsafe { token_information::<TOKEN_USER>(TokenUser) }?;
    let mut text = null_mut();
    // SAFETY: the SID lies in the buffer that `user` keeps alive.
    if unsafe { ConvertSidToStringSidW(user.get().User.Sid, &mut text) } == 0 {
        return None;
    }
    // SAFETY: on success `text` is a NUL-terminated string to be freed with
    // LocalFree, and it is not used afterwards.
    unsafe {
        let length = (0..).take_while(|at| *text.add(*at) != 0).count();
        let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, length));
        LocalFree(text.cast());
        Some(sid)
    }
}

/// Whether this process has administrator rights right now.
fn is_elevated() -> bool {
    // SAFETY: a TOKEN_ELEVATION is what TokenElevation answers with.
    unsafe { token_information::<TOKEN_ELEVATION>(TokenElevation) }
        .is_some_and(|elevation| elevation.get().TokenIsElevated != 0)
}

/// An answer about the process token, with whatever it points to behind it.
struct TokenInformation<T> {
    buffer: Vec<u64>,
    kind: std::marker::PhantomData<T>,
}

impl<T> TokenInformation<T> {
    fn get(&self) -> &T {
        // SAFETY: `token_information` only builds this from an answer that
        // holds a T; u64 is at least as aligned as any of them.
        unsafe { &*self.buffer.as_ptr().cast() }
    }
}

/// # Safety
///
/// `T` must be the structure Windows documents for `class`.
unsafe fn token_information<T>(class: TOKEN_INFORMATION_CLASS) -> Option<TokenInformation<T>> {
    const { assert!(align_of::<T>() <= align_of::<u64>()) };

    let mut token = null_mut();
    // SAFETY: on success `token` is an open handle that nothing else owns.
    let token = unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        OwnedHandle::from_raw_handle(token)
    };
    let mut length = 0;
    // SAFETY: with no buffer it only tells the length.
    unsafe { GetTokenInformation(token.as_raw_handle(), class, null_mut(), 0, &mut length) };
    if (length as usize) < size_of::<T>() {
        return None;
    }
    let mut buffer = vec![0u64; (length as usize).div_ceil(8)];
    // SAFETY: the buffer holds at least `length` bytes.
    let ok = unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            class,
            buffer.as_mut_ptr().cast(),
            length,
            &mut length,
        )
    };
    (ok != 0).then_some(TokenInformation {
        buffer,
        kind: std::marker::PhantomData,
    })
}

/// Whether there is a battery slot, which is what tells a laptop here.
pub fn is_laptop() -> bool {
    const BATTERY: &str = r"ACPI\ACPI0003";

    // SAFETY: no class and no enumerator means all present devices.
    let devices = unsafe {
        SetupDiGetClassDevsW(null(), null(), null_mut(), DIGCF_PRESENT | DIGCF_ALLCLASSES)
    };
    if devices == INVALID_HANDLE_VALUE as isize {
        return false;
    }
    let mut device = SP_DEVINFO_DATA {
        cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
        ..Default::default()
    };
    let mut ids = vec![0u16; 1024];
    let mut found = false;
    let mut index = 0;
    // SAFETY: `devices` is open, and `device` says its own size.
    while !found && unsafe { SetupDiEnumDeviceInfo(devices, index, &mut device) } != 0 {
        index += 1;
        // A list of strings; the first one is the most specific.
        if let Some(length) = hardware_ids(devices, &device, &mut ids) {
            let first = ids[..length].split(|unit| *unit == 0).next();
            found =
                first.is_some_and(|id| String::from_utf16_lossy(id).eq_ignore_ascii_case(BATTERY));
        }
    }
    // SAFETY: opened above and not used afterwards.
    unsafe { SetupDiDestroyDeviceInfoList(devices) };
    found
}

/// Fills `ids` with the hardware ids of a device, growing it when they do not
/// fit, and answers how much of it they take.
fn hardware_ids(devices: isize, device: &SP_DEVINFO_DATA, ids: &mut Vec<u16>) -> Option<usize> {
    loop {
        let mut needed = 0;
        // SAFETY: the buffer is passed with its size in bytes.
        let ok = unsafe {
            SetupDiGetDeviceRegistryPropertyW(
                devices,
                device,
                SPDRP_HARDWAREID,
                null_mut(),
                ids.as_mut_ptr().cast(),
                (ids.len() * 2) as u32,
                &mut needed,
            )
        };
        let needed = (needed as usize).div_ceil(2);
        if ok != 0 {
            return Some(needed.min(ids.len()));
        }
        // SAFETY: only reads the thread's last error.
        if unsafe { GetLastError() } != ERROR_INSUFFICIENT_BUFFER || needed <= ids.len() {
            return None;
        }
        ids.resize(needed, 0);
    }
}

/// The Windows version, edition and build, as the `osver` field wants them;
/// empty when Windows does not say.
///
/// Ask at every start and do not save it: Windows gets upgraded. It goes with
/// a derived [`Identity`](crate::Identity) and with a random one.
pub fn os_version() -> String {
    let mut version = OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    let mut product = 0;
    // SAFETY: both only write to what they are given. Unlike GetVersionEx,
    // RtlGetVersion does not depend on the manifest.
    unsafe {
        if RtlGetVersion(&mut version) != STATUS_SUCCESS {
            return String::new();
        }
        GetProductInfo(
            version.dwMajorVersion,
            version.dwMinorVersion,
            0,
            0,
            &mut product,
        );
    }
    crate::derive::osver(version.dwMajorVersion, version.dwBuildNumber, product)
}

/// Sends a control code to a device and answers how many bytes came back.
/// `input` must be a plain structure without padding.
fn control<T>(device: &File, code: u32, input: Option<&T>, output: &mut [u8]) -> Option<usize> {
    let mut returned = 0;
    // SAFETY: both buffers are passed with their own sizes, and the call is
    // synchronous, so they outlive it.
    let ok = unsafe {
        DeviceIoControl(
            device.as_raw_handle(),
            code,
            input.map_or(null(), |input| std::ptr::from_ref(input).cast()),
            input.map_or(0, |_| size_of::<T>() as u32),
            output.as_mut_ptr().cast(),
            output.len() as u32,
            &mut returned,
            null_mut(),
        )
    };
    (ok != 0).then_some((returned as usize).min(output.len()))
}
