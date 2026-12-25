//! Returns unused memory to the system.

use std::ptr;

use windows_sys::Win32::System::Memory::{HeapOptimizeResources, HeapSetInformation};

/// Frees the pages that the heaps of this process keep for later allocations.
/// They keep a lot after a burst of work, such as creating the renderer.
pub fn give_back() {
    // `HEAP_OPTIMIZE_RESOURCES_INFORMATION`, which the crate does not define:
    // the version of the structure, and no flags.
    let options = [1u32, 0];
    // SAFETY: `options` has the size and layout of that structure. A null heap
    // stands for all heaps of the process.
    let done = unsafe {
        HeapSetInformation(
            ptr::null_mut(),
            HeapOptimizeResources,
            options.as_ptr().cast(),
            size_of_val(&options),
        )
    };
    if done == 0 {
        log::warn!(
            "cannot free unused memory: {}",
            std::io::Error::last_os_error()
        );
    }
}
