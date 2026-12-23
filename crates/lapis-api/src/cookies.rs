//! Cookies issued by the service.
//!
//! Each cookie is only sent to its own path. For example, ordinary requests
//! must not contain the token for refreshing a session. Domains are
//! ignored because all cookies come from one service.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// Session cookie of a signed-in user.
pub const USER: &str = "MUSIC_U";
/// Cookie of a device that is registered without an account.
pub const VISITOR: &str = "MUSIC_A";

/// Cookies that belong to the device and are kept after signing out. All
/// others, including unknown ones, are removed with the account.
const DEVICE: [&str; 1] = ["NMTID"];

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Cookie {
    name: String,
    value: String,
    path: String,
    /// Milliseconds since the epoch, or `None` if the cookie does not expire.
    expires: Option<i64>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Jar(Vec<Cookie>);

impl Jar {
    /// Adds the cookies from `Set-Cookie` lines. Returns whether anything
    /// changed.
    pub fn absorb<'a>(&mut self, lines: impl IntoIterator<Item = &'a str>, now: i64) -> bool {
        let mut changed = false;
        for cookie in lines.into_iter().filter_map(|line| parse(line, now)) {
            let known = self
                .0
                .iter()
                .position(|old| old.name == cookie.name && old.path == cookie.path);
            let expired = !cookie.is_live(now);
            match known {
                Some(at) if expired => {
                    self.0.swap_remove(at);
                }
                Some(at) if self.0[at] != cookie => self.0[at] = cookie,
                None if !expired => self.0.push(cookie),
                _ => continue,
            }
            changed = true;
        }
        changed
    }

    /// Appends `; name=value` for every cookie that applies to `path`.
    pub fn write(&self, path: &str, now: i64, out: &mut String) {
        for cookie in &self.0 {
            if cookie.is_live(now) && covers(&cookie.path, path) {
                out.push_str("; ");
                out.push_str(&cookie.name);
                out.push('=');
                out.push_str(&cookie.value);
            }
        }
    }

    pub fn value(&self, name: &str, now: i64) -> Option<&str> {
        self.0
            .iter()
            .find(|cookie| cookie.name == name && cookie.is_live(now))
            .map(|cookie| cookie.value.as_str())
    }

    pub fn has(&self, name: &str, now: i64) -> bool {
        self.value(name, now).is_some()
    }

    pub fn remove(&mut self, name: &str) {
        self.0.retain(|cookie| cookie.name != name);
    }

    pub fn end_sign_in(&mut self) {
        self.0
            .retain(|cookie| DEVICE.contains(&cookie.name.as_str()));
    }
}

impl Cookie {
    fn is_live(&self, now: i64) -> bool {
        self.expires.is_none_or(|expires| expires > now)
    }
}

/// Milliseconds since the epoch.
pub fn now() -> i64 {
    millis(SystemTime::now())
}

fn millis(time: SystemTime) -> i64 {
    let since = time.duration_since(UNIX_EPOCH).unwrap_or(Duration::ZERO);
    i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
}

fn parse(line: &str, now: i64) -> Option<Cookie> {
    let mut parts = line.split(';');
    let (name, value) = parts.next()?.split_once('=')?;
    let mut cookie = Cookie {
        name: name.trim().to_owned(),
        value: value.trim().to_owned(),
        path: "/".to_owned(),
        expires: None,
    };
    let mut max_age = None;

    for part in parts {
        let (key, value) = part.split_once('=').unwrap_or((part, ""));
        let (key, value) = (key.trim(), value.trim());
        if key.eq_ignore_ascii_case("path") && value.starts_with('/') {
            cookie.path = value.to_owned();
        } else if key.eq_ignore_ascii_case("max-age") {
            max_age = value.parse::<i64>().ok();
        } else if key.eq_ignore_ascii_case("expires") {
            cookie.expires = httpdate::parse_http_date(value).ok().map(millis);
        }
    }
    if let Some(seconds) = max_age {
        // Takes precedence over `Expires`. Zero deletes the cookie.
        cookie.expires = Some(now.saturating_add(seconds.saturating_mul(1000)));
    }
    Some(cookie)
}

fn covers(prefix: &str, path: &str) -> bool {
    path.strip_prefix(prefix)
        .is_some_and(|rest| rest.is_empty() || prefix.ends_with('/') || rest.starts_with('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_766_000_000_000;

    fn sent(jar: &Jar, path: &str, now: i64) -> String {
        let mut out = String::new();
        jar.write(path, now, &mut out);
        out
    }

    #[test]
    fn cookies_go_only_where_their_path_says() {
        let mut jar = Jar::default();
        jar.absorb(
            [
                "MUSIC_U=u; Max-Age=15552000; Path=/; Domain=.music.163.com",
                "MUSIC_R_U=r; Max-Age=15552000; Path=/eapi/login/token/refresh; Domain=.music.163.com",
                "MUSIC_R_U=r; Max-Age=15552000; Path=/api/login/token/refresh; Domain=.music.163.com",
            ],
            NOW,
        );
        assert_eq!(sent(&jar, "/eapi/user/playlist", NOW), "; MUSIC_U=u");
        assert_eq!(
            sent(&jar, "/eapi/login/token/refresh", NOW),
            "; MUSIC_U=u; MUSIC_R_U=r"
        );
        assert_eq!(sent(&jar, "/xeapi/login/token/refresh", NOW), "; MUSIC_U=u");
        assert_eq!(
            sent(&jar, "/eapi/login/token/refreshed", NOW),
            "; MUSIC_U=u"
        );
    }

    #[test]
    fn cookies_are_replaced_and_end() {
        let mut jar = Jar::default();
        assert!(jar.absorb(["a=1"], NOW));
        assert!(!jar.absorb(["a=1"], NOW));
        // `Max-Age` takes precedence over `Expires`.
        let date = "Expires=Thu, 01 Jan 1970 00:00:00 GMT";
        jar.absorb([format!("a=2; Max-Age=60; {date}").as_str(), "b=1"], NOW);
        assert_eq!(sent(&jar, "/x", NOW), "; a=2; b=1");
        assert_eq!(sent(&jar, "/x", NOW + 60_000), "; b=1");
        assert!(jar.absorb(["b=; Max-Age=0"], NOW));
        jar.absorb(["c=1; Expires=Thu, 01 Jan 2026 00:00:00 GMT"], NOW);
        assert_eq!(sent(&jar, "/x", 1_767_225_600_000), "");
        assert_eq!(sent(&jar, "/x", NOW), "; a=2; c=1");
    }

    #[test]
    fn only_the_device_outlives_a_sign_in() {
        let mut jar = Jar::default();
        jar.absorb(["NMTID=n", "MUSIC_U=u", "__csrf=c", "something_new=s"], NOW);
        jar.end_sign_in();
        assert_eq!(sent(&jar, "/", NOW), "; NMTID=n");
    }
}
