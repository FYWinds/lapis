//! As much of `ureq` as Velopack names, without anything behind it.
//!
//! lapis gives Velopack everything it loads, by the proxy of the user. The real
//! one would never be called, but brings a second TLS library with it: more than
//! a megabyte in the program, and what it says to the log has whole downloads in
//! it. Whoever does call this one is told so.

use std::{convert::Infallible, error, fmt, io, time::Duration};

pub struct Agent;
pub struct Config;
pub struct ConfigBuilder;
pub struct RequestBuilder;
/// There never is one.
pub struct Body(Infallible);

#[derive(Debug)]
pub struct Error;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Velopack cannot use the network by itself")
    }
}

impl error::Error for Error {}

impl Agent {
    pub fn config_builder() -> ConfigBuilder {
        ConfigBuilder
    }

    pub fn get(&self, _: &str) -> RequestBuilder {
        RequestBuilder
    }
}

impl From<Config> for Agent {
    fn from(_: Config) -> Self {
        Self
    }
}

impl ConfigBuilder {
    #[must_use]
    pub fn timeout_global(self, _: Option<Duration>) -> Self {
        self
    }

    pub fn build(self) -> Config {
        Config
    }
}

impl RequestBuilder {
    #[must_use]
    pub fn header(self, _: &str, _: &str) -> Self {
        self
    }

    pub fn call(self) -> Result<http::Response<Body>, Error> {
        Err(Error)
    }
}

impl Body {
    pub fn into_reader(self) -> io::Empty {
        match self.0 {}
    }

    pub fn read_to_string(&mut self) -> Result<String, Error> {
        match self.0 {}
    }
}
