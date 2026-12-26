//! Signing in by scanning a QR code with the phone.

use std::{sync::Arc, time::Instant};

use lapis_model::{Error, ErrorKind, LoginCode, LoginStep, Result};
use serde::Deserialize;
use tokio::sync::OwnedMutexGuard;

use super::{ACCOUNT, AccountReply, membership, session::REFRESH_INTERVAL};
use crate::{
    client::Client,
    closed,
    cookies::{self, Jar, VISITOR},
    params::Params,
    records::{json::lax, pictures::picture},
    transport::Request,
};

/// The client type in the login endpoints: Windows.
const CLIENT_KIND: &str = "3";

const EXPIRED: i64 = 800;
const WAITING: i64 = 801;
const SCANNED: i64 = 802;
const CONFIRMED: i64 = 803;

#[derive(Deserialize)]
struct LoginKey {
    unikey: Arc<str>,
}

/// The user who scanned the code.
#[derive(Deserialize)]
struct ScannedReply {
    #[serde(default, deserialize_with = "lax")]
    nickname: Arc<str>,
    #[serde(rename = "avatarUrl")]
    avatar_url: Option<Arc<str>>,
}

/// A login code that is being shown.
pub struct Attempt {
    key: Arc<str>,
    /// The cookies of a visitor, even while a user is signed in: that user
    /// stays signed in until the attempt succeeds.
    jar: Jar,
    /// When the status may be requested again.
    next: Instant,
    scanned: bool,
    /// The cookies from the confirmation. The service issues them only once, so
    /// they are kept until the account they belong to is known.
    confirmed: Option<Vec<String>>,
}

impl Client {
    pub async fn login_code(self: Arc<Self>) -> Result<LoginCode> {
        let request = Request::new(
            "/api/login/qrcode/unikey",
            Params::default().with("type", CLIENT_KIND),
        );
        let (signed_in, device) = {
            let state = self.state();
            (state.account().is_some(), state.device.clone())
        };
        let (reply, jar) = if signed_in {
            let engine = self.start().await;
            let jar = self.visitor_jar(&engine).await?;
            let reply = self.exchange(&engine, &request, Some(&jar)).await?;
            (reply.accept()?, jar)
        } else {
            let reply = self.call(&request).await?.accept()?;
            (reply, self.state().saved.cookies.clone())
        };
        let key = reply.read::<LoginKey>()?.unikey;
        let content = format!("https://music.163.com/login?codekey={key}").into();
        let mut state = self.state();
        if !Arc::ptr_eq(&state.device, &device) {
            let detail = "the device has changed";
            return Err(Error::new(ErrorKind::Server, detail));
        }
        state.attempt = Some(Attempt {
            key: key.clone(),
            jar,
            next: self.tuning.clock.now() + self.tuning.poll_interval,
            scanned: false,
            confirmed: None,
        });
        Ok(LoginCode { key, content })
    }

    pub async fn login_step(self: Arc<Self>, key: Arc<str>) -> Result<LoginStep> {
        // One request at a time: if the code was just confirmed, a second
        // request would be told that the code has been used.
        let turn = self.login.clone().lock_owned().await;
        let attempt = self.of_attempt(&key, |attempt| (attempt.next, attempt.confirmed.is_some()));
        let Some((next, confirmed)) = attempt else {
            return Ok(LoginStep::Expired);
        };
        let clock = &self.tuning.clock;
        clock
            .sleep(next.saturating_duration_since(clock.now()))
            .await;

        let _turn = if confirmed {
            turn
        } else {
            // From here on, dropping the answer must not cancel the request,
            // because it may be the one that returns the confirmation. The next
            // step waits for it.
            let poll = tokio::spawn(self.clone().poll(key.clone(), turn));
            let (turn, step) = poll.await.map_err(|_| closed())?;
            if let Some(step) = step? {
                return Ok(step);
            }
            turn
        };
        self.finish_login(key).await
    }

    /// Requests the status of the code. Returns `None` if it was confirmed.
    async fn poll(
        self: Arc<Self>,
        key: Arc<str>,
        turn: OwnedMutexGuard<()>,
    ) -> (OwnedMutexGuard<()>, Result<Option<LoginStep>>) {
        (turn, self.ask_about(key).await)
    }

    async fn ask_about(self: &Arc<Self>, key: Arc<str>) -> Result<Option<LoginStep>> {
        let engine = self.start().await;
        let Some(jar) = self.of_attempt(&key, |attempt| {
            attempt.next = self.tuning.clock.now() + self.tuning.poll_interval;
            attempt.jar.clone()
        }) else {
            return Ok(Some(LoginStep::Expired));
        };
        let request = Request::new(
            "/api/login/qrcode/client/login",
            Params::default()
                .with("key", &*key)
                .with("type", CLIENT_KIND)
                .with("secureCaptcha", ""),
        );
        let reply = self.exchange(&engine, &request, Some(&jar)).await?;

        let step = match reply.code {
            WAITING => LoginStep::Waiting,
            SCANNED => {
                let user: ScannedReply = reply.read()?;
                self.of_attempt(&key, |attempt| {
                    if !std::mem::replace(&mut attempt.scanned, true) {
                        // The official client restarts its interval here.
                        attempt.next = self.tuning.clock.now() + self.tuning.poll_interval;
                    }
                });
                LoginStep::Scanned {
                    name: user.nickname,
                    avatar: picture(user.avatar_url),
                }
            }
            CONFIRMED => {
                self.of_attempt(&key, |attempt| attempt.confirmed = Some(reply.set_cookies));
                return Ok(None);
            }
            EXPIRED => LoginStep::Expired,
            _ => {
                return Err(match reply.accept() {
                    Err(error) => error,
                    Ok(_) => Error::new(ErrorKind::Protocol, "a login step without a status"),
                });
            }
        };
        // Another code may have replaced this one in the meantime.
        let current = self.of_attempt(&key, |_| ()).is_some();
        Ok(Some(if current { step } else { LoginStep::Expired }))
    }

    /// Runs `work` on the attempt, unless another one has replaced it.
    fn of_attempt<T>(&self, key: &str, work: impl FnOnce(&mut Attempt) -> T) -> Option<T> {
        let mut state = self.state();
        let attempt = state.attempt.as_mut()?;
        (*attempt.key == *key).then(|| work(attempt))
    }

    /// Loads the account that confirmed the code and signs it in.
    async fn finish_login(self: Arc<Self>, key: Arc<str>) -> Result<LoginStep> {
        let engine = self.start().await;
        let now = cookies::now();
        let Some(mut jar) = self
            .of_attempt(&key, |attempt| {
                attempt.next = self.tuning.clock.now() + self.tuning.poll_interval;
                let lines = attempt.confirmed.as_ref()?;
                let mut jar = attempt.jar.clone();
                jar.absorb(lines.iter().map(String::as_str), now);
                Some(jar)
            })
            .flatten()
        else {
            return Ok(LoginStep::Expired);
        };

        let request = Request::new(ACCOUNT, Params::default());
        let reply = self
            .exchange(&engine, &request, Some(&jar))
            .await?
            .accept()?;
        let Some(mut account) = reply.read::<AccountReply>()?.into_account() else {
            self.of_attempt(&key, |attempt| attempt.confirmed = None);
            return Ok(LoginStep::Waiting);
        };
        jar.absorb(reply.set_cookies.iter().map(String::as_str), now);
        jar.remove(VISITOR);
        let request = membership::request(&account.user);
        let answer = self.exchange(&engine, &request, Some(&jar));
        if let Some(terms) =
            membership::read(&*self.tuning.clock, answer, self.tuning.membership_limit).await
        {
            account.membership = terms.membership();
            account.music_package = terms.music_package();
        }

        {
            let mut state = self.state();
            if state.attempt.as_ref().is_none_or(|known| known.key != key) {
                return Ok(LoginStep::Expired);
            }
            state.end_sign_in();
            state.saved.cookies = jar;
            state.saved.account = Some(account.clone());
        }
        self.ending.forget();
        // If this fails, the user is signed in only until the app is closed;
        // `save` logs failures.
        let _ = self.save();
        self.keep_signed_in(REFRESH_INTERVAL);
        self.reports.look_again();
        Ok(LoginStep::Done(account))
    }
}
