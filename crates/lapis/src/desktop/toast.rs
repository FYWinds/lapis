//! Silent system notifications with a cover and buttons, which gpui's own do
//! not support.

use std::{
    collections::HashMap,
    fmt::Write as _,
    path::Path,
    sync::{Mutex, PoisonError},
    time::Duration,
};

use async_channel::Sender;
use windows::{
    Data::Xml::Dom::XmlDocument,
    Foundation::{DateTime, IReference, PropertyValue, TypedEventHandler},
    UI::Notifications::{
        ToastActivatedEventArgs, ToastNotification, ToastNotificationManager, ToastNotifier,
    },
    core::{HSTRING, IInspectable, Interface as _, Ref, Result},
};
use windows_registry::CURRENT_USER;

use super::Event;

/// What was clicked in a notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    /// The song notification itself.
    Song,
    /// The download notification itself.
    Downloads,
    /// The notification with the result of a like itself.
    Liked,
    Like,
    Back,
    On,
}

impl Press {
    const ALL: [(Self, &str); 6] = [
        (Self::Song, "song"),
        (Self::Downloads, "downloads"),
        (Self::Liked, "liked"),
        (Self::Like, "like"),
        (Self::Back, "back"),
        (Self::On, "on"),
    ];

    pub fn name(self) -> &'static str {
        let all = Self::ALL.iter();
        let mut names = all.filter_map(|(press, name)| (*press == self).then_some(*name));
        names.next().unwrap_or_default()
    }

    fn named(name: &str) -> Option<Self> {
        let mut all = Self::ALL.iter();
        all.find(|(_, it)| *it == name).map(|(press, _)| *press)
    }
}

pub struct Toast<'a> {
    /// What a click on the notification means. A new notification replaces the
    /// previous one of the same kind.
    pub about: Press,
    pub title: &'a str,
    /// Omitted if empty.
    pub body: &'a str,
    /// A line below the body. Omitted if empty.
    pub note: &'a str,
    pub cover: Option<&'a Path>,
    pub buttons: &'a [(&'a str, Press)],
    /// How long it stays in the notification center.
    pub lasts: Duration,
}

/// Registers the name and icon of the program. The system does not show
/// notifications of unregistered programs, and normally an installer does this.
pub fn introduce(app_id: &str, icon: &Path) -> Result<()> {
    let key = CURRENT_USER.create(format!(r"Software\Classes\AppUserModelId\{app_id}"))?;
    key.set_string("DisplayName", "lapis")?;
    key.set_string("IconUri", icon.to_string_lossy())
}

/// Removes the registration made by [`introduce`].
pub fn forget(app_id: &str) -> Result<()> {
    let apps = CURRENT_USER.create(r"Software\Classes\AppUserModelId")?;
    match apps.open(app_id) {
        Ok(_) => apps.remove_tree(app_id),
        Err(_) => Ok(()),
    }
}

/// Shows notifications. Tests use one that does not reach the system.
pub trait Notifier: Send + Sync {
    fn show(&self, toast: &Toast) -> Result<()>;
}

pub struct Toasts {
    id: HSTRING,
    notifier: ToastNotifier,
    presses: Sender<Event>,
    /// Clicks are only reported while the notification object is alive.
    shown: Mutex<HashMap<&'static str, ToastNotification>>,
}

impl Toasts {
    /// The program has to be registered with [`introduce`] first.
    pub fn new(app_id: &str, presses: Sender<Event>) -> Result<Self> {
        let id = HSTRING::from(app_id);
        Ok(Self {
            notifier: ToastNotificationManager::CreateToastNotifierWithId(&id)?,
            id,
            presses,
            shown: Mutex::default(),
        })
    }
}

impl Notifier for Toasts {
    fn show(&self, toast: &Toast) -> Result<()> {
        let document = XmlDocument::new()?;
        document.LoadXml(&HSTRING::from(xml(toast)))?;
        let notification = ToastNotification::CreateToastNotification(&document)?;
        let tag = toast.about.name();
        notification.SetTag(&HSTRING::from(tag))?;
        let end: IReference<DateTime> =
            PropertyValue::CreateDateTime(after(toast.lasts))?.cast()?;
        notification.SetExpirationTime(&end)?;
        let presses = self.presses.clone();
        notification.Activated(&TypedEventHandler::new(
            move |_, args: Ref<IInspectable>| {
                let args: ToastActivatedEventArgs = args.ok()?.cast()?;
                if let Some(press) = Press::named(&args.Arguments()?.to_string()) {
                    _ = presses.try_send(Event::Toast(press));
                }
                Ok(())
            },
        ))?;
        self.notifier.Show(&notification)?;
        let shown = self.shown.lock();
        let mut shown = shown.unwrap_or_else(PoisonError::into_inner);
        shown.insert(tag, notification);
        Ok(())
    }
}

impl Drop for Toasts {
    /// Clears the notifications, whose clicks could no longer be handled.
    fn drop(&mut self) {
        _ = ToastNotificationManager::History().and_then(|kept| kept.ClearWithId(&self.id));
    }
}

fn after(time: Duration) -> DateTime {
    /// Seconds from 1601, the epoch of `DateTime`, to 1970.
    const EPOCH: u64 = 11_644_473_600;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let ticks = (now + time + Duration::from_secs(EPOCH)).as_nanos() / 100;
    DateTime {
        UniversalTime: ticks as i64,
    }
}

fn xml(toast: &Toast) -> String {
    let mut xml = format!(
        r#"<toast launch="{}"><visual><binding template="ToastGeneric"><text>{}</text>"#,
        toast.about.name(),
        escape(toast.title),
    );
    // Writing to a string cannot fail.
    for line in [toast.body, toast.note] {
        if !line.is_empty() {
            _ = write!(xml, "<text>{}</text>", escape(line));
        }
    }
    if let Some(cover) = toast.cover {
        let place = r#"<image placement="appLogoOverride" src="file:///"#;
        _ = write!(xml, r#"{place}{}"/>"#, address(cover));
    }
    xml.push_str("</binding></visual><actions>");
    for (label, press) in toast.buttons {
        let (label, press) = (escape(label), press.name());
        _ = write!(xml, r#"<action content="{label}" arguments="{press}"/>"#);
    }
    xml.push_str(r#"</actions><audio silent="true"/></toast>"#);
    xml
}

/// Encodes a path for use in a URL.
fn address(path: &Path) -> String {
    let mut address = String::new();
    for byte in path.to_string_lossy().bytes() {
        match byte {
            b'\\' => address.push('/'),
            b'/' | b':' | b'.' | b'-' | b'_' => address.push(byte.into()),
            _ if byte.is_ascii_alphanumeric() => address.push(byte.into()),
            // Writing to a string cannot fail.
            _ => _ = write!(address, "%{byte:02X}"),
        }
    }
    address
}

fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            // Control characters are not allowed in XML.
            c if c.is_control() => escaped.push(' '),
            c => escaped.push(c),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_do_not_break_the_xml() {
        let toast = Toast {
            about: Press::Song,
            title: "Q&A <\"live\">\u{1}",
            body: "",
            note: "",
            cover: None,
            buttons: &[],
            lasts: Duration::ZERO,
        };
        let document = XmlDocument::new().unwrap();
        document.LoadXml(&HSTRING::from(xml(&toast))).unwrap();
        let text = document
            .GetElementsByTagName(&HSTRING::from("text"))
            .unwrap();
        assert_eq!(
            text.Item(0).unwrap().InnerText().unwrap(),
            "Q&A <\"live\"> "
        );
    }

    #[test]
    fn covers_are_found_in_any_folder() {
        let path = Path::new(r"C:\Users\a b\音乐 #1\100%.jpg");
        assert_eq!(
            address(path),
            "C:/Users/a%20b/%E9%9F%B3%E4%B9%90%20%231/100%25.jpg"
        );
    }
}
