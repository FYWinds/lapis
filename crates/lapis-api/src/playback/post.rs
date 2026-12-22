//! Requests with exactly the headers they are given, in that order. The client
//! that does the rest adds one of its own that cannot be turned off.

use std::{io, time::Duration};

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::{HeaderMap, Method, Request, Response, Uri, body::Incoming};
use hyper_tls::HttpsConnector;
use hyper_util::{
    client::{
        legacy::{
            Client,
            connect::{
                HttpConnector,
                proxy::{SocksV5, Tunnel},
            },
        },
        proxy::matcher::Matcher,
    },
    rt::TokioExecutor,
};
use native_tls::TlsConnector;
use tokio::time::timeout;

use crate::client::Tuning;

type Over<T> = Client<HttpsConnector<T>, Full<Bytes>>;

/// To one host only: the way there is chosen once.
pub struct Post {
    way: Way,
    patience: Duration,
}

enum Way {
    Straight(Over<HttpConnector>),
    Tunnel(Over<Tunnel<HttpConnector>>),
    Socks(Over<SocksV5<HttpConnector>>),
    /// Only the system could name a proxy like that. Going past it is no way.
    Closed,
}

impl Post {
    pub fn new(proxies: &Matcher, tuning: &Tuning) -> io::Result<Self> {
        let host: Uri = tuning.logs.parse().map_err(io::Error::other)?;
        let mut http = HttpConnector::new();
        http.enforce_http(false);
        http.set_connect_timeout(Some(tuning.connect_timeout));
        let tls = TlsConnector::new().map_err(io::Error::other)?;
        let mut client = Client::builder(TokioExecutor::new());
        client.http1_title_case_headers(true);

        let way = match proxies.intercept(&host) {
            None => Way::Straight(client.build((http, tls.into()).into())),
            Some(proxy) => {
                let to = proxy.uri().clone();
                match to.scheme_str() {
                    Some("http") => {
                        let mut tunnel = Tunnel::new(to, http);
                        if let Some(login) = proxy.basic_auth() {
                            tunnel = tunnel.with_auth(login.clone());
                        }
                        Way::Tunnel(client.build((tunnel, tls.into()).into()))
                    }
                    // The first kind wants addresses instead of names. The proxy
                    // finds those better: it is the one that will connect.
                    Some("socks5" | "socks5h") => {
                        let mut socks = SocksV5::new(to, http);
                        if let Some((user, password)) = proxy.raw_auth() {
                            socks = socks.with_auth(user.to_owned(), password.to_owned());
                        }
                        Way::Socks(client.build((socks, tls.into()).into()))
                    }
                    _ => Way::Closed,
                }
            }
        };
        Ok(Self {
            way,
            patience: tuning.read_timeout,
        })
    }

    /// The status and the body of the answer. Fails with why there is none.
    pub async fn send(
        &self,
        url: &str,
        headers: HeaderMap,
        body: Vec<u8>,
    ) -> Result<(u16, Bytes), &'static str> {
        const BROKE: &str = "the connection broke";
        const SILENT: &str = "timed out";
        let mut request = Request::new(Full::new(body.into()));
        *request.method_mut() = Method::POST;
        *request.uri_mut() = url.parse().map_err(|_| "not an address")?;
        *request.headers_mut() = headers;

        let answer = async {
            match &self.way {
                Way::Straight(client) => client.request(request).await,
                Way::Tunnel(client) => client.request(request).await,
                Way::Socks(client) => client.request(request).await,
                Way::Closed => return Err("no way through this kind of proxy"),
            }
            .map_err(|error| {
                if error.is_connect() {
                    "cannot connect"
                } else {
                    BROKE
                }
            })
        };
        let answer: Response<Incoming> =
            timeout(self.patience, answer).await.map_err(|_| SILENT)??;
        let status = answer.status().as_u16();
        let body = timeout(self.patience, answer.into_body().collect())
            .await
            .map_err(|_| SILENT)?
            .map_err(|_| BROKE)?;
        Ok((status, body.to_bytes()))
    }
}
