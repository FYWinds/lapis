//! Sends requests with exactly the given headers, in that order. `reqwest`,
//! which sends all other requests, adds a header that cannot be turned off.

use std::{
    error::Error,
    io,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    time::Duration,
};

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
use tower_service::Service;

use crate::{
    client::Tuning,
    clock::{Clock, timeout},
};

/// Number of failed connections after which a request is given up. Connections
/// to this host often hang while they are established, and the next one works
/// at once.
const CONNECTIONS: u32 = 4;

type Over<T> = Client<Limited<HttpsConnector<T>>, Full<Bytes>>;

/// Sends to a single host, so the route is only chosen once.
pub struct Post {
    way: Way,
    clock: Arc<dyn Clock>,
    /// Timeout for connecting and receiving an answer.
    patience: Duration,
}

enum Way {
    Straight(Over<HttpConnector>),
    Tunnel(Over<Tunnel<HttpConnector>>),
    Socks(Over<SocksV5<HttpConnector>>),
    /// An unsupported proxy type, which only the system settings can contain.
    /// The proxy must not be bypassed.
    Closed,
}

/// Limits the time for establishing a connection, including the proxy and TLS.
#[derive(Clone)]
struct Limited<C> {
    connector: C,
    clock: Arc<dyn Clock>,
    limit: Duration,
}

type Failure = Box<dyn Error + Send + Sync>;

impl<C> Service<Uri> for Limited<C>
where
    C: Service<Uri, Error: Into<Failure>, Future: Send + 'static>,
{
    type Response = C::Response;
    type Error = Failure;
    type Future = Pin<Box<dyn Future<Output = Result<C::Response, Failure>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Failure>> {
        self.connector.poll_ready(cx).map_err(Into::into)
    }

    fn call(&mut self, to: Uri) -> Self::Future {
        let (clock, limit) = (self.clock.clone(), self.limit);
        let connection = self.connector.call(to);
        Box::pin(async move {
            let connected = timeout(&*clock, limit, connection).await;
            connected.ok_or("timed out")?.map_err(Into::into)
        })
    }
}

impl Post {
    pub fn new(proxies: &Matcher, tuning: &Tuning) -> io::Result<Self> {
        let host: Uri = tuning.logs.parse().map_err(io::Error::other)?;
        let mut http = HttpConnector::new();
        http.enforce_http(false);
        http.set_connect_timeout(Some(tuning.logs_connect));
        let tls = TlsConnector::new().map_err(io::Error::other)?;
        let mut client = Client::builder(TokioExecutor::new());
        client.http1_title_case_headers(true);
        let limit = tuning.logs_connect;

        let way = match proxies.intercept(&host) {
            None => Way::Straight(client.build(Limited {
                connector: (http, tls.into()).into(),
                clock: tuning.clock.clone(),
                limit,
            })),
            Some(proxy) => {
                let to = proxy.uri().clone();
                match to.scheme_str() {
                    Some("http") => {
                        let mut tunnel = Tunnel::new(to, http);
                        if let Some(login) = proxy.basic_auth() {
                            tunnel = tunnel.with_auth(login.clone());
                        }
                        Way::Tunnel(client.build(Limited {
                            connector: (tunnel, tls.into()).into(),
                            clock: tuning.clock.clone(),
                            limit,
                        }))
                    }
                    // With "socks5", host names are resolved locally. Leave
                    // that to the proxy, because it makes the connection.
                    Some("socks5" | "socks5h") => {
                        let mut socks = SocksV5::new(to, http);
                        if let Some((user, password)) = proxy.raw_auth() {
                            socks = socks.with_auth(user.to_owned(), password.to_owned());
                        }
                        Way::Socks(client.build(Limited {
                            connector: (socks, tls.into()).into(),
                            clock: tuning.clock.clone(),
                            limit,
                        }))
                    }
                    _ => Way::Closed,
                }
            }
        };
        Ok(Self {
            way,
            clock: tuning.clock.clone(),
            patience: limit + tuning.read_timeout,
        })
    }

    /// Returns the status and the body of the answer, or the reason why there
    /// is none. The request is sent once; only connecting is retried.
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
        *request.uri_mut() = url.parse().map_err(|_| "invalid URL")?;
        *request.headers_mut() = headers;

        let clock = &*self.clock;
        let mut connections = 1;
        let answer: Response<Incoming> = loop {
            let request = request.clone();
            let answer = async {
                Ok(match &self.way {
                    Way::Straight(client) => client.request(request).await,
                    Way::Tunnel(client) => client.request(request).await,
                    Way::Socks(client) => client.request(request).await,
                    Way::Closed => return Err("unsupported proxy type"),
                })
            };
            match timeout(clock, self.patience, answer)
                .await
                .ok_or(SILENT)??
            {
                Ok(answer) => break answer,
                Err(error) if !error.is_connect() => return Err(BROKE),
                Err(_) if connections == CONNECTIONS => return Err("cannot connect"),
                // Nothing has been sent yet.
                Err(_) => connections += 1,
            }
        };
        let status = answer.status().as_u16();
        let body = timeout(clock, self.patience, answer.into_body().collect())
            .await
            .ok_or(SILENT)?
            .map_err(|_| BROKE)?;
        Ok((status, body.to_bytes()))
    }
}
