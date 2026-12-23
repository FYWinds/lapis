//! The devices on which the account is signed in.

use std::sync::Arc;

use lapis_model::{Device, DeviceKey, DeviceKind, Devices, Error, ErrorKind, Membership, Result};
use serde::Deserialize;

use crate::{
    client::Client,
    params::Params,
    records::{
        devices::device_kind,
        json::{List, loose, moment, text},
    },
    transport::Request,
};

const SIGNED_IN: &str = "1";
/// The service requires a code from a text message.
const CODE_WANTED: i64 = 401;

#[derive(Deserialize)]
struct DevicesReply {
    data: DevicesRecord,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DevicesRecord {
    #[serde(default)]
    user_device_list: List<DeviceRecord>,
    #[serde(default, deserialize_with = "loose", rename = "userDeviceLimitInfoDTO")]
    limits: Limits,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Limits {
    #[serde(default, deserialize_with = "loose")]
    device_limit: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeviceRecord {
    device_key: Arc<str>,
    #[serde(default, deserialize_with = "loose")]
    device_name: Arc<str>,
    #[serde(default, deserialize_with = "loose")]
    login_place: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    region: Option<Arc<str>>,
    #[serde(default, deserialize_with = "moment")]
    last_active_time: Option<i64>,
    #[serde(default, deserialize_with = "loose")]
    status: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    if_login_device: bool,
    #[serde(default, deserialize_with = "loose")]
    login_type: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    os: Arc<str>,
    #[serde(default, deserialize_with = "loose")]
    hardware_type_code: Option<Arc<str>>,
}

impl DeviceRecord {
    /// The list also contains devices that have been signed out.
    fn is_signed_in(&self) -> bool {
        self.if_login_device
            || self
                .status
                .as_deref()
                .is_none_or(|status| status == SIGNED_IN)
    }

    fn into_device(self) -> Device {
        let kind = match device_kind(&self.os) {
            DeviceKind::Other if self.hardware_type_code.as_deref() == Some("mobile") => {
                DeviceKind::Phone
            }
            kind => kind,
        };
        Device {
            key: DeviceKey(self.device_key),
            name: self.device_name,
            kind,
            place: text(self.login_place).or(text(self.region)),
            last_active: self.last_active_time,
            signed_in_by: text(self.login_type),
            current: self.if_login_device,
        }
    }
}

impl Client {
    pub(super) async fn devices(self: Arc<Self>) -> Result<Devices> {
        let membership = self.signed_in()?.0.membership;
        let request = Request::new(
            "/api/middle/user/device/list",
            Params::default().with("excStatus", 9),
        );
        let data = self.ask::<DevicesReply>(&request).await?.data;
        let limit = match data.limits.device_limit {
            0 => match membership {
                Membership::None => 5,
                Membership::Vip => 8,
                Membership::Svip => 10,
            },
            limit => limit,
        };
        let list = data.user_device_list.usable(request.label())?;
        Ok(Devices {
            list: list
                .into_iter()
                .filter(DeviceRecord::is_signed_in)
                .map(DeviceRecord::into_device)
                .collect(),
            limit,
        })
    }

    pub(super) async fn remove_device(self: Arc<Self>, device: DeviceKey) -> Result<()> {
        if *device.0 == *self.state().device.identity.device_id {
            let detail = "this is the current device; sign out instead";
            return Err(Error::new(ErrorKind::Refused, detail));
        }
        let request = Request::new(
            "/api/middle/user/security/device/kickoff",
            Params::default().with("deviceKey", &*device.0),
        );
        self.change(request, &[(CODE_WANTED, ErrorKind::Verification)])
            .await
            .map(drop)
    }
}
