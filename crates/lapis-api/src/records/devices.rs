use lapis_model::DeviceKind;

/// The service identifies the type of a device by its operating system.
pub fn device_kind(system: &str) -> DeviceKind {
    match system.to_ascii_lowercase().as_str() {
        "pc" | "osx" | "mac" | "linux" | "web" => DeviceKind::Computer,
        "iphone" | "android" => DeviceKind::Phone,
        "ipad" => DeviceKind::Tablet,
        _ => DeviceKind::Other,
    }
}
