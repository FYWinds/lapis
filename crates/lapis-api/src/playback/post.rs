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
            Client, Error,
            connect::{HttpConnector, proxy::Tunnel},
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
    Proxied(Over<Tunnel<HttpConnector>>),
}

impl Post {
    pub fn new(host: &str, tuning: &Tuning) -> io::Result<Self> {
        let host: Uri = host.parse().map_err(io::Error::other)?;
        let mut http = HttpConnector::new();
        http.enforce_http(false);
        http.set_connect_timeout(Some(tuning.connect_timeout));
        let tls = TlsConnector::new().map_err(io::Error::other)?;
        let mut client = Client::builder(TokioExecutor::new());
        client.http1_title_case_headers(true);

        let proxy = tuning
            .proxy
            .then(|| Matcher::from_system().intercept(&host))
            .flatten();
        let way = match proxy {
            None => Way::Straight(client.build((http, tls.into()).into())),
            Some(proxy) => {
                let mut tunnel = Tunnel::new(proxy.uri().clone(), http);
                if let Some(auth) = proxy.basic_auth() {
                    tunnel = tunnel.with_auth(auth.clone());
                }
                Way::Proxied(client.build((tunnel, tls.into()).into()))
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
                Way::Proxied(client) => client.request(request).await,
            }
        };
        let answer: Result<Response<Incoming>, Error> =
            timeout(self.patience, answer).await.map_err(|_| SILENT)?;
        let answer = answer.map_err(|error| {
            if error.is_connect() {
                "cannot connect"
            } else {
                BROKE
            }
        })?;
        let status = answer.status().as_u16();
        let body = timeout(self.patience, answer.into_body().collect())
            .await
            .map_err(|_| SILENT)?
            .map_err(|_| BROKE)?;
        Ok((status, body.to_bytes()))
    }
}
