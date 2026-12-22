//! The list of sound outputs of Windows, and word of its changes. cpal has a
//! list as well, but it panics when a device disappears while it is read.

use windows::{
    Win32::{
        Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
        Foundation::PROPERTYKEY,
        Media::Audio::{
            DEVICE_STATE, DEVICE_STATE_ACTIVE, EDataFlow, ERole, IMMDevice, IMMDeviceEnumerator,
            IMMNotificationClient, IMMNotificationClient_Impl, MMDeviceEnumerator, eConsole,
            eRender,
        },
        System::Com::{
            CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
            STGM_READ, StructuredStorage::PropVariantToStringAlloc,
        },
    },
    core::{PCWSTR, PWSTR, Result, implement},
};

use super::{Device, DeviceId};

pub(super) struct Endpoints {
    enumerator: IMMDeviceEnumerator,
    client: Option<IMMNotificationClient>,
}

impl Endpoints {
    pub fn new() -> Result<Self> {
        // SAFETY: plain COM calls. Initializing twice, or after somebody else
        // did, is harmless, so the result does not matter; if there is no COM
        // the next call says so.
        let enumerator = unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?
        };
        Ok(Self {
            enumerator,
            client: None,
        })
    }

    pub fn list(&self) -> Result<Vec<Device>> {
        // SAFETY: calls on an interface that is alive.
        let (collection, count, default) = unsafe {
            let collection = self
                .enumerator
                .EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
            let default = self.enumerator.GetDefaultAudioEndpoint(eRender, eConsole);
            (collection.clone(), collection.GetCount()?, default)
        };
        let default = default.and_then(|device| id(&device)).ok();
        // One that goes away in the meantime is left out.
        let describe = |index| -> Result<Device> {
            // SAFETY: as above; the index is checked by the call.
            let device = unsafe { collection.Item(index)? };
            let id = id(&device)?;
            Ok(Device {
                is_default: default.as_ref() == Some(&id),
                name: name(&device)?.into(),
                id: DeviceId(id.into()),
            })
        };
        Ok((0..count)
            .filter_map(|index| describe(index).ok())
            .collect())
    }

    pub fn watch(&mut self, changed: Box<dyn Fn() + Send + Sync>) -> Result<()> {
        self.unwatch();
        let client: IMMNotificationClient = Watcher { changed }.into();
        // SAFETY: the client is kept until it is unregistered.
        unsafe {
            self.enumerator
                .RegisterEndpointNotificationCallback(&client)?;
        }
        self.client = Some(client);
        Ok(())
    }

    fn unwatch(&mut self) {
        if let Some(client) = self.client.take() {
            // SAFETY: it was registered with this enumerator.
            unsafe {
                let _ = self
                    .enumerator
                    .UnregisterEndpointNotificationCallback(&client);
            }
        }
    }
}

impl Drop for Endpoints {
    fn drop(&mut self) {
        self.unwatch();
    }
}

fn id(device: &IMMDevice) -> Result<String> {
    // SAFETY: the string is ours, and `take` frees it.
    unsafe { device.GetId().map(|id| take(id)) }
}

fn name(device: &IMMDevice) -> Result<String> {
    // SAFETY: as above; the variant is freed when it is dropped.
    unsafe {
        let value = device
            .OpenPropertyStore(STGM_READ)?
            .GetValue(&PKEY_Device_FriendlyName)?;
        PropVariantToStringAlloc(&value).map(|name| take(name))
    }
}

/// # Safety
///
/// `text` must be a string from the COM allocator, not used afterwards.
unsafe fn take(text: PWSTR) -> String {
    // SAFETY: promised by the caller.
    unsafe {
        let copy = String::from_utf16_lossy(text.as_wide());
        CoTaskMemFree(Some(text.as_ptr().cast()));
        copy
    }
}

#[implement(IMMNotificationClient)]
struct Watcher {
    changed: Box<dyn Fn() + Send + Sync>,
}

impl IMMNotificationClient_Impl for Watcher_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> Result<()> {
        (self.changed)();
        Ok(())
    }

    fn OnDeviceAdded(&self, _: &PCWSTR) -> Result<()> {
        (self.changed)();
        Ok(())
    }

    fn OnDeviceRemoved(&self, _: &PCWSTR) -> Result<()> {
        (self.changed)();
        Ok(())
    }

    fn OnDefaultDeviceChanged(&self, flow: EDataFlow, role: ERole, _: &PCWSTR) -> Result<()> {
        if flow == eRender && role == eConsole {
            (self.changed)();
        }
        Ok(())
    }

    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> Result<()> {
        Ok(())
    }
}
