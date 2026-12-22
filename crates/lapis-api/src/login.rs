//! Signing in by scanning a code with the phone.

use std::sync::Arc;

use lapis_model::{
    Account, Artwork, Error, ErrorKind, LoginCode, LoginStep, Membership, Result, UserId, UserRef,
};
use tokio::{
    sync::OwnedMutexGuard,
    time::{Instant, sleep_until},
};

use crate::{
    client::{Client, REFRESH_INTERVAL},
    cookies::{self, Jar, VISITOR},
    params::Params,
    transport::{Reply, Request},
    wire,
};

/// The kind of client, as the login endpoints count them: Windows.
const CLIENT_KIND: &str = "3";

const EXPIRED: i64 = 800;
const WAITING: i64 = 801;
const SCANNED: i64 = 802;
const CONFIRMED: i64 = 803;

/// A code that is on the screen.
pub struct Attempt {
    key: Arc<str>,
    /// Those of a visitor, also while somebody is signed in: whoever that is
    /// stays signed in until the attempt succeeds.
    jar: Jar,
    /// When the service may be asked again.
    next: Instant,
    scanned: bool,
    /// The cookies that came with the confirmation. The service hands them out
    /// once, so they are kept until it is known whose they are.
    confirmed: Option<Vec<String>>,
}

impl Client {
    pub async fn login_code(self: Arc<Self>) -> Result<LoginCode> {
        let request = Request::new(
            "/api/login/qrcode/unikey",
            Params::default().with("type", CLIENT_KIND),
        );
        let signed_in = self.state().account().is_some();
        let (reply, jar) = if signed_in {
            let engine = self.start().await;
            let jar = self.visitor_jar(engine).await?;
            let reply = self.exchange(engine, &request, Some(&jar)).await?;
            (reply.accept(&request.path)?, jar)
        } else {
            let reply = self.call(&request).await?;
            (reply, self.state().saved.cookies.clone())
        };
        let key = reply.read::<wire::LoginKey>(&request.path)?.unikey;
        let content = format!("https://music.163.com/login?codekey={key}").into();
        self.state().attempt = Some(self.attempt(key.clone(), jar));
        Ok(LoginCode { key, content })
    }

    fn attempt(&self, key: Arc<str>, jar: Jar) -> Attempt {
        Attempt {
            key,
            jar,
            next: Instant::now() + self.tuning.poll_interval,
            scanned: false,
            confirmed: None,
        }
    }

    pub async fn login_step(self: Arc<Self>, key: Arc<str>) -> Result<LoginStep> {
        self.prepare().await?;
        // One at a time: a second question about a code that was just confirmed
        // would be told that it is used up.
        let turn = self.login.clone().lock_owned().await;
        let (next, confirmed) = {
            let mut state = self.state();
            if state.attempt.as_ref().is_none_or(|known| known.key != key) {
                let mut jar = state.saved.cookies.clone();
                jar.end_sign_in();
                state.attempt = Some(self.attempt(key.clone(), jar));
            }
            state
                .attempt
                .as_ref()
                .map_or((Instant::now(), false), |attempt| {
                    (attempt.next, attempt.confirmed.is_some())
                })
        };
        sleep_until(next).await;

        let _turn = if confirmed {
            turn
        } else {
            // From here on giving up on the answer must not stop the question:
            // it may be the one that brings the confirmation. The next step
            // waits for it.
            let poll = tokio::spawn(self.clone().poll(key.clone(), turn));
            let (turn, step) = poll
                .await
                .map_err(|_| Error::new(ErrorKind::Server, "the client was closed"))?;
            if let Some(step) = step? {
                return Ok(step);
            }
            turn
        };
        self.finish_login(key).await
    }

    /// Asks how it is going. `None` when it is confirmed.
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
            attempt.next = Instant::now() + self.tuning.poll_interval;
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
        let reply = self.exchange(engine, &request, Some(&jar)).await?;

        let step = match reply.code {
            WAITING => LoginStep::Waiting,
            SCANNED => {
                let user: wire::Scanned = reply.read(&request.path)?;
                self.of_attempt(&key, |attempt| {
                    if !std::mem::replace(&mut attempt.scanned, true) {
                        // The service's own client starts counting anew here.
                        attempt.next = Instant::now() + self.tuning.poll_interval;
                    }
                });
                LoginStep::Scanned {
                    name: user.nickname,
                    avatar: artwork(user.avatar_url),
                }
            }
            CONFIRMED => {
                self.of_attempt(&key, |attempt| attempt.confirmed = Some(reply.set_cookies));
                return Ok(None);
            }
            EXPIRED => LoginStep::Expired,
            _ => {
                return Err(match reply.accept(&request.path) {
                    Err(error) => error,
                    Ok(_) => Error::new(ErrorKind::Protocol, "a login step without a state"),
                });
            }
        };
        // Another code may have taken its place in the meantime.
        let current = self.of_attempt(&key, |_| ()).is_some();
        Ok(Some(if current { step } else { LoginStep::Expired }))
    }

    /// Does something with the attempt, unless another one has replaced it.
    fn of_attempt<T>(&self, key: &str, work: impl FnOnce(&mut Attempt) -> T) -> Option<T> {
        let mut state = self.state();
        let attempt = state.attempt.as_mut()?;
        (*attempt.key == *key).then(|| work(attempt))
    }

    /// Finds out who confirmed, and signs them in.
    async fn finish_login(self: Arc<Self>, key: Arc<str>) -> Result<LoginStep> {
        let engine = self.start().await;
        let now = cookies::now();
        let Some(mut jar) = self
            .of_attempt(&key, |attempt| {
                attempt.next = Instant::now() + self.tuning.poll_interval;
                let lines = attempt.confirmed.as_ref()?;
                let mut jar = attempt.jar.clone();
                jar.absorb(lines.iter().map(String::as_str), now);
                Some(jar)
            })
            .flatten()
        else {
            return Ok(LoginStep::Expired);
        };

        let request = Request::new("/api/w/nuser/account/get", Params::default());
        let reply = self
            .exchange(engine, &request, Some(&jar))
            .await?
            .accept(&request.path)?;
        let Some(account) = account(&reply, &request.path)? else {
            self.of_attempt(&key, |attempt| attempt.confirmed = None);
            return Ok(LoginStep::Waiting);
        };
        jar.absorb(reply.set_cookies.iter().map(String::as_str), now);
        jar.remove(VISITOR);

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
        // Signed in either way, only not beyond this run; `save` logs failures.
        let _ = self.save();
        self.keep_signed_in(REFRESH_INTERVAL);
        Ok(LoginStep::Done(account))
    }
}

fn account(reply: &Reply, path: &str) -> Result<Option<Account>> {
    let wire::AccountReply { account, profile } = reply.read(path)?;
    let Some(profile) = profile else {
        return Ok(None);
    };
    let Some(id) = profile.user_id else {
        return Ok(None);
    };
    let is_member = profile.vip_type != 0 || account.is_some_and(|account| account.vip_type != 0);
    Ok(Some(Account {
        user: UserRef {
            id: UserId(id),
            name: profile.nickname,
            avatar: artwork(profile.avatar_url),
        },
        // Which kind of member it is, the answer does not tell.
        membership: if is_member {
            Membership::Vip
        } else {
            Membership::None
        },
    }))
}

pub fn artwork(url: Option<Arc<str>>) -> Artwork {
    match url {
        Some(url) if !url.is_empty() => Artwork::Remote(url),
        _ => Artwork::None,
    }
}
