use std::{
    ffi::{CStr, c_void},
    fs::OpenOptions,
    net::Ipv4Addr,
    os::windows::fs::OpenOptionsExt,
    ptr::null,
};

use windows_registry::LOCAL_MACHINE;
use windows_sys::Win32::{
    Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_SUCCESS},
    NetworkManagement::{
        IpHelper::{
            GAA_FLAG_INCLUDE_PREFIX, GetAdaptersAddresses, GetAdaptersInfo,
            IP_ADAPTER_ADDRESSES_LH, IP_ADAPTER_INFO, MIB_IF_TYPE_ETHERNET,
        },
        Ndis::OID_802_3_PERMANENT_ADDRESS,
    },
    Networking::WinSock::{AF_INET, WSACleanup, WSADATA, WSAStartup, gethostbyname, gethostname},
    Storage::FileSystem::FILE_SHARE_READ,
};

use super::control;
use crate::derive::{Mac, is_usable};

/// Queries a statistic from a network driver. Not included in the Windows
/// metadata.
const IOCTL_NDIS_QUERY_GLOBAL_STATS: u32 = 0x0017_0002;

/// The address of the first adapter with a 6-byte address, including virtual ones.
pub fn first_mac() -> Option<Mac> {
    let adapters = adapter_list(|buffer, size| {
        // SAFETY: the buffer is `size` bytes long.
        unsafe {
            GetAdaptersAddresses(
                AF_INET.into(),
                GAA_FLAG_INCLUDE_PREFIX,
                null(),
                buffer.cast(),
                size,
            )
        }
    })?;
    // SAFETY: the list starts at the beginning of the buffer, which outlives
    // it, and each `Next` is null or the next element.
    unsafe {
        let first = adapters.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>().as_ref();
        std::iter::successors(first, |adapter| adapter.Next.as_ref())
            .find(|adapter| adapter.PhysicalAddressLength == 6)
            .and_then(|adapter| adapter.PhysicalAddress.first_chunk().copied())
    }
}

/// The permanent address of the first physical network card. The fallback is the
/// adapter that has the address to which this computer's name resolves.
pub fn permanent_mac() -> Option<Mac> {
    first_card_mac()
        .filter(is_usable)
        .or_else(|| own_address_mac().filter(is_usable))
}

fn first_card_mac() -> Option<Mac> {
    let cards = LOCAL_MACHINE
        .open(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\NetworkCards")
        .ok()?;
    cards.keys().ok()?.find_map(|name| {
        let card = cards.open(name).ok()?;
        let description = card
            .get_string("Description")
            .unwrap_or_default()
            .to_lowercase();
        if description.contains("virtual") || description.contains("1394") {
            return None;
        }
        query_permanent_mac(&card.get_string("ServiceName").ok()?)
    })
}

fn query_permanent_mac(service: &str) -> Option<Mac> {
    let device = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(format!(r"\\.\{service}"))
        .ok()?;
    let mut answer = [0; 256];
    let length = control(
        &device,
        IOCTL_NDIS_QUERY_GLOBAL_STATS,
        Some(&OID_802_3_PERMANENT_ADDRESS),
        &mut answer,
    )?;
    answer[..length].first_chunk().copied()
}

fn own_address_mac() -> Option<Mac> {
    let own = own_address()?;
    let adapters = adapter_list(|buffer, size| {
        // SAFETY: the buffer is `size` bytes long.
        unsafe { GetAdaptersInfo(buffer.cast(), size) }
    })?;
    // SAFETY: as in `first_mac`; the strings in an adapter are NUL-terminated.
    unsafe {
        let first = adapters.as_ptr().cast::<IP_ADAPTER_INFO>().as_ref();
        let adapter = std::iter::successors(first, |adapter| adapter.Next.as_ref()).find(|a| {
            let address = CStr::from_ptr(a.IpAddressList.IpAddress.String.as_ptr());
            a.Type == MIB_IF_TYPE_ETHERNET
                && address.to_str().ok().and_then(|ip| ip.parse().ok()) == Some(own)
        })?;
        CStr::from_ptr(adapter.AdapterName.as_ptr())
            .to_str()
            .ok()
            .and_then(query_permanent_mac)
            .or_else(|| adapter.Address.first_chunk().copied())
    }
}

/// The first IPv4 address that this computer's name resolves to.
fn own_address() -> Option<Ipv4Addr> {
    struct WinSock;

    impl Drop for WinSock {
        fn drop(&mut self) {
            // SAFETY: only created after a successful WSAStartup.
            unsafe { WSACleanup() };
        }
    }

    // SAFETY: all zeroes is a valid WSADATA, and the call fills it.
    let started = unsafe { WSAStartup(0x0202, &mut std::mem::zeroed::<WSADATA>()) };
    if started != 0 {
        return None;
    }
    let _winsock = WinSock;

    let mut name = [0u8; 256];
    // SAFETY: the buffer is passed with its length. The result belongs to WinSock
    // and stays valid until the next call on this thread; its address list ends
    // with a null pointer.
    unsafe {
        if gethostname(name.as_mut_ptr(), name.len() as i32) != 0 {
            return None;
        }
        let host = gethostbyname(name.as_ptr()).as_ref()?;
        if host.h_addrtype as u16 != AF_INET || host.h_length != 4 {
            return None;
        }
        let first = host.h_addr_list.as_ref()?.cast::<[u8; 4]>();
        first.as_ref().map(|bytes| Ipv4Addr::from(*bytes))
    }
}

/// Calls a function that fills a buffer with a linked list and reports the
/// required size. The buffer consists of u64 for the alignment.
fn adapter_list(mut fill: impl FnMut(*mut c_void, &mut u32) -> u32) -> Option<Vec<u64>> {
    let mut size = 16 * 1024;
    loop {
        let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
        match fill(buffer.as_mut_ptr().cast(), &mut size) {
            ERROR_SUCCESS => return Some(buffer),
            // Adapters can appear between two calls, so this may repeat.
            ERROR_BUFFER_OVERFLOW => {}
            _ => return None,
        }
    }
}
