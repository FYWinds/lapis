//! The way out: which proxy requests go through, and the clients that take it.

use std::{
    fmt, io,
    sync::Arc,
    time::{Duration, Instant},
};

use hyper_util::client::proxy::matcher::Matcher;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};

use crate::{client::Tuning, playback::Post};

/// How often the system is asked at most whether its proxy is another one.
const LOOK_AGAIN: Duration = Duration::from_secs(5);

/// How requests to the music service leave this machine. Those to a sign
/// service never go through a proxy.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Proxy {
    /// Whatever Windows is set to, also when that changes.
    #[default]
    System,
    None,
    Custom(ProxyServer),
}

#[derive(Clone, PartialEq, Eq)]
pub struct ProxyServer {
    protocol: ProxyProtocol,
    /// With the port.
    address: Arc<str>,
    /// Name and password.
    login: Option<(Arc<str>, Arc<str>)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyProtocol {
    Http,
    /// Names of hosts are looked up by the proxy.
    Socks5,
}

impl ProxyServer {
    /// `None` when that is no host or no port. A `user` is what makes it one
    /// that wants a login.
    pub fn new(
        protocol: ProxyProtocol,
        host: &str,
        port: u16,
        user: Option<&str>,
        password: Option<&str>,
    ) -> Option<Self> {
        let host = host.trim();
        // People write addresses of the newer kind without brackets.
        let host = if host.contains(':') && !host.starts_with('[') {
            format!("[{host}]")
        } else {
            host.to_owned()
        };
        let address = format!("{host}:{port}");
        let url = reqwest::Url::parse(&format!("http://{address}/")).ok()?;
        // Anything else that was in there would have ended up elsewhere.
        let is_host = !host.is_empty()
            && !host.contains(['/', '\\', '@', '?', '#', '%'])
            && !host.contains(char::is_whitespace)
            && url.host_str().is_some_and(|host| host.is_ascii());
        let user = user.filter(|user| !user.is_empty());
        (is_host && port != 0).then(|| Self {
            protocol,
            address: format!("{}:{port}", url.host_str().unwrap_or(&host)).into(),
            login: user.map(|user| (user.into(), password.unwrap_or_default().into())),
        })
    }

    /// In the form everybody understands who makes connections.
    pub fn url(&self) -> String {
        let scheme = match self.protocol {
            ProxyProtocol::Http => "http",
            ProxyProtocol::Socks5 => "socks5h",
        };
        let part = |text| utf8_percent_encode(text, NON_ALPHANUMERIC);
        match &self.login {
            Some((user, password)) => {
                format!(
                    "{scheme}://{}:{}@{}",
                    part(user),
                    part(password),
                    self.address
                )
            }
            None => format!("{scheme}://{}", self.address),
        }
    }
}

impl fmt::Debug for ProxyServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProxyServer")
            .field("protocol", &self.protocol)
            .field("address", &self.address)
            .finish_non_exhaustive()
    }
}

/// The clients for everything that leaves the machine, all of them on the same
/// way. Whoever is using them when another way is chosen goes on using them.
pub struct Lines {
    /// For the service itself.
    pub http: reqwest::Client,
    /// For the hosts that serve files. Without a limit on silence, which
    /// must not count while nobody is reading.
    pub files: reqwest::Client,
    /// For what was played.
    pub logs: Post,
}

impl Lines {
    fn new(proxy: &Proxy, matcher: &Matcher, tuning: &Tuning) -> io::Result<Self> {
        let custom = match proxy {
            Proxy::Custom(server) => {
                Some(reqwest::Proxy::all(server.url()).map_err(io::Error::other)?)
            }
            Proxy::System | Proxy::None => None,
        };
        let builder = || {
            let builder = reqwest::Client::builder()
                .connect_timeout(tuning.connect_timeout)
                .redirect(reqwest::redirect::Policy::none());
            match (&custom, proxy) {
                (Some(custom), _) => builder.proxy(custom.clone()),
                (None, Proxy::System) => builder,
                (None, _) => builder.no_proxy(),
            }
        };
        let http = builder().read_timeout(tuning.read_timeout);
        let files = builder();
        #[cfg(test)]
        let files = crate::tests::divert(files, tuning);
        Ok(Self {
            http: http.build().map_err(io::Error::other)?,
            files: files.build().map_err(io::Error::other)?,
            logs: Post::new(matcher, tuning)?,
        })
    }
}

/// The lines for the proxy that is set, made anew when it is another one.
pub struct Exit {
    proxy: Proxy,
    lines: Arc<Lines>,
    /// What the lines were made for, and when that was last looked at. The text
    /// for debugging is all that can be compared of it; it leaves out logins.
    system: String,
    looked: Instant,
}

impl Exit {
    pub fn new(proxy: Proxy, tuning: &Tuning) -> io::Result<Self> {
        let matcher = matcher(&proxy);
        Ok(Self {
            lines: Arc::new(Lines::new(&proxy, &matcher, tuning)?),
            proxy,
            system: format!("{matcher:?}"),
            looked: Instant::now(),
        })
    }

    pub fn lines(&mut self, tuning: &Tuning) -> Arc<Lines> {
        if self.proxy == Proxy::System && self.looked.elapsed() >= LOOK_AGAIN {
            self.looked = Instant::now();
            // Nothing tells when it changes, and lines to a proxy that is gone
            // would lead nowhere.
            let matcher = matcher(&self.proxy);
            let system = format!("{matcher:?}");
            if system != self.system {
                match Lines::new(&self.proxy, &matcher, tuning) {
                    Ok(lines) => {
                        log::info!("the system has another proxy now");
                        self.lines = Arc::new(lines);
                        self.system = system;
                    }
                    Err(error) => log::warn!("the other proxy cannot be used: {error}"),
                }
            }
        }
        self.lines.clone()
    }
}

fn matcher(proxy: &Proxy) -> Matcher {
    match proxy {
        Proxy::System => Matcher::from_system(),
        Proxy::None => Matcher::builder().build(),
        Proxy::Custom(server) => Matcher::builder().all(server.url()).build(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_hosts_make_a_proxy() {
        let url = |host: &str, port| {
            let login = (Some("u@x"), Some("p:/"));
            ProxyServer::new(ProxyProtocol::Socks5, host, port, login.0, login.1)
                .map(|server| server.url())
        };
        for (host, address) in [
            ("127.0.0.1", "127.0.0.1"),
            (" proxy.example ", "proxy.example"),
            ("::1", "[::1]"),
            ("[::1]", "[::1]"),
        ] {
            let expected = format!("socks5h://u%40x:p%3A%2F@{address}:1080");
            assert_eq!(url(host, 1080), Some(expected), "{host}");
        }
        for host in ["", " ", "a b", "http://a", "a/b", "u@a", "a:80", "a?b"] {
            assert_eq!(url(host, 1080), None, "{host}");
        }
        assert_eq!(url("127.0.0.1", 0), None);
    }

    #[test]
    fn a_password_is_not_shown() {
        let server = ProxyServer::new(ProxyProtocol::Http, "a", 1, Some("u"), Some("secret"));
        assert!(!format!("{:?}", server.expect("a proxy")).contains("secret"));
    }
}
