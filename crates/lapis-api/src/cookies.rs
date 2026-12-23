//! The cookies the service handed out.
//!
//! Each one goes only where its path says: the token for refreshing a sign-in,
//! say, is of no business to an ordinary request. Domains do not matter: one
//! host sends them, and they go back to no other.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// Proves a sign-in.
pub const USER: &str = "MUSIC_U";
/// Stands for a device nobody is signed in on.
pub const VISITOR: &str = "MUSIC_A";

/// What belongs to the device and outlives a sign-in. Everything else goes with
/// the account, known or not.
const DEVICE: [&str; 1] = ["NMTID"];

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Cookie {
    name: String,
    value: String,
    path: String,
    /// Milliseconds since the epoch; `None` stays until it is replaced.
    expires: Option<i64>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Jar(Vec<Cookie>);

impl Jar {
    /// Takes in `Set-Cookie` lines. Tells whether anything changed.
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

    /// Appends `; name=value` for every cookie that belongs on a request to
    /// `path`.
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
        // Zero deletes, whatever `Expires` says.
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
        // The age counts, whatever the date says.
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
