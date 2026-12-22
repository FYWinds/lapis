//! The cookies the service handed out.
//!
//! Each one goes only where its path says: the token for refreshing a sign-in,
//! say, is of no business to an ordinary request.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// The host the cookies belong to.
const HOST: &str = "interfacepc.music.163.com";

/// Proves a sign-in.
pub const USER: &str = "MUSIC_U";
/// Stands for a device nobody is signed in on.
pub const VISITOR: &str = "MUSIC_A";

/// What a sign-in brings besides [`USER`], and what goes when it ends.
const SIGN_IN: [&str; 5] = [USER, "MUSIC_R_U", "MUSIC_A_T", "MUSIC_R_T", "__csrf"];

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

    pub fn has(&self, name: &str, now: i64) -> bool {
        self.0
            .iter()
            .any(|cookie| cookie.name == name && cookie.is_live(now))
    }

    pub fn remove(&mut self, name: &str) {
        self.0.retain(|cookie| cookie.name != name);
    }

    pub fn end_sign_in(&mut self) {
        self.0
            .retain(|cookie| !SIGN_IN.contains(&cookie.name.as_str()));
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
        } else if key.eq_ignore_ascii_case("domain") {
            let domain = value.trim_start_matches('.');
            let inside = HOST.strip_suffix(domain);
            if !inside.is_some_and(|rest| rest.is_empty() || rest.ends_with('.')) {
                return None;
            }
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
                "MUSIC_A_T=1; Max-Age=2147483647; Path=/eapi/feedback; Domain=.music.163.com",
            ],
            NOW,
        );
        assert_eq!(sent(&jar, "/eapi/user/playlist", NOW), "; MUSIC_U=u");
        assert_eq!(
            sent(&jar, "/eapi/login/token/refresh", NOW),
            "; MUSIC_U=u; MUSIC_R_U=r"
        );
        assert_eq!(sent(&jar, "/xeapi/login/token/refresh", NOW), "; MUSIC_U=u");
        assert_eq!(sent(&jar, "/eapi/feedbacks", NOW), "; MUSIC_U=u");
    }

    #[test]
    fn a_new_value_replaces_the_old_and_zero_age_deletes() {
        let mut jar = Jar::default();
        assert!(jar.absorb(["a=1; Path=/"], NOW));
        assert!(!jar.absorb(["a=1; Path=/"], NOW));
        assert!(jar.absorb(["a=2; Path=/"], NOW));
        assert_eq!(sent(&jar, "/x", NOW), "; a=2");
        assert!(jar.absorb(["a=; Max-Age=0; Path=/"], NOW));
        assert!(!jar.absorb(["MUSIC_SNS=; Max-Age=0; Path=/"], NOW));
        assert_eq!(sent(&jar, "/x", NOW), "");
    }

    #[test]
    fn cookies_expire() {
        let mut jar = Jar::default();
        jar.absorb(
            [
                "age=1; Max-Age=60",
                "date=1; Expires=Thu, 01 Jan 2026 00:00:00 GMT",
                "both=1; Max-Age=60; Expires=Thu, 01 Jan 1970 00:00:00 GMT",
            ],
            NOW,
        );
        assert_eq!(sent(&jar, "/", NOW), "; age=1; date=1; both=1");
        assert_eq!(sent(&jar, "/", NOW + 60_000), "; date=1");
        assert_eq!(sent(&jar, "/", 1_767_225_600_000), "");
    }

    #[test]
    fn cookies_for_other_hosts_are_refused() {
        let mut jar = Jar::default();
        for domain in [".163.net", "evilmusic.163.com", "pc.music.163.com"] {
            assert!(!jar.absorb([format!("a=1; Domain={domain}").as_str()], NOW));
        }
        assert!(jar.absorb(["a=1; Domain=163.com"], NOW));
    }
}
