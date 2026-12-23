//! What the settings mean to everybody who goes by them.

use std::{
    io, mem,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use lapis_api::{Proxy, ProxyProtocol, ProxyServer, SignServer, SignerConfig, Ways};
use lapis_files::DownloadSettings;
use lapis_model::Answer;
use lapis_player::{Curve, DeviceId, Equalizer, Fade, Settings as PlayerSettings, queue::Adding};
use lapis_store::{
    Settings,
    settings::{self, FadeCurve, ProxyMode, Service},
};
use reqwest::Client;

use super::{Engine, Notice, lock};

const GIGABYTE: u64 = 1_000_000_000;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
/// Between two pieces of a file.
const READ_TIMEOUT: Duration = Duration::from_secs(10);

/// How the service is asked, where that is up to the user.
pub fn ways(service: &Service) -> Ways {
    Ways {
        compress: service.compress,
        from_mainland: service.from_mainland,
    }
}

/// `None` when what the user has set up is no proxy.
pub fn proxy(settings: &settings::Proxy) -> Option<Proxy> {
    let protocol = match settings.protocol {
        settings::ProxyProtocol::Http => ProxyProtocol::Http,
        settings::ProxyProtocol::Socks5 => ProxyProtocol::Socks5,
    };
    match settings.mode {
        ProxyMode::System => Some(Proxy::System),
        ProxyMode::None => Some(Proxy::None),
        ProxyMode::Custom => ProxyServer::new(
            protocol,
            settings.host.as_deref()?,
            settings.port?,
            settings.user.as_deref(),
            settings.password.text(),
        )
        .map(Proxy::Custom),
    }
}

/// For files that are public: it has the proxy of the user, but nothing else in
/// common with the requests to the service.
pub fn client(settings: &settings::Proxy) -> io::Result<Client> {
    let builder = Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(READ_TIMEOUT)
        // Far from the servers one connection is slow, whatever it is asked for
        // at the same time: it can take three times as long as many.
        .http1_only();
    let builder = match proxy(settings).ok_or(io::ErrorKind::InvalidInput)? {
        Proxy::System => builder,
        Proxy::None => builder.no_proxy(),
        Proxy::Custom(server) => {
            builder.proxy(reqwest::Proxy::all(server.url()).map_err(io::Error::other)?)
        }
    };
    builder.build().map_err(io::Error::other)
}

/// A proxy that nobody runs, in place of one that cannot be: nothing gets out
/// then. Going another way than the one that was asked for would show the
/// network what the user wanted to hide from it.
pub fn nowhere() -> Proxy {
    let server = ProxyServer::new(ProxyProtocol::Http, "127.0.0.1", 1, None, None);
    Proxy::Custom(server.expect("an address and a port"))
}

pub fn signer(settings: &settings::Signing) -> SignerConfig {
    SignerConfig {
        library: settings.extension.clone(),
        server: settings.url.as_deref().map(|url| SignServer {
            url: url.to_owned(),
            token: settings.token.text().unwrap_or_default().to_owned(),
        }),
    }
}

/// In bytes. Zero gigabytes stand for no limit.
pub fn cache_limit(gigabytes: u32) -> u64 {
    match gigabytes {
        0 => u64::MAX,
        limit => u64::from(limit) * GIGABYTE,
    }
}

fn volume(settings: &Settings) -> f32 {
    let remembered = &settings.remembered;
    if remembered.muted {
        0.0
    } else {
        settings.sound.volume_curve.gain(remembered.volume)
    }
}

fn equalizer(settings: &settings::Equalizer) -> Equalizer {
    if !settings.enabled {
        return Equalizer::default();
    }
    let gains = settings.gains.0;
    let highest = gains.iter().copied().fold(0.0, f32::max);
    Equalizer {
        gains,
        preamp: if settings.prevent_clipping {
            -highest
        } else {
            0.0
        },
    }
}

fn fade(settings: &settings::Crossfade) -> Fade {
    let is_on = settings.seconds > 0;
    Fade {
        duration: Duration::from_secs(settings.seconds.into()),
        curve: match settings.curve {
            FadeCurve::EqualPower => Curve::EqualPower,
            FadeCurve::Linear => Curve::Linear,
            FadeCurve::Smooth => Curve::Smooth,
            FadeCurve::Decibel => Curve::Decibel,
        },
        at_end: is_on && settings.at_end,
        on_skip: is_on && settings.on_skip,
        keep_albums: settings.keep_albums,
    }
}

pub fn player(settings: &Settings) -> PlayerSettings {
    PlayerSettings {
        volume: volume(settings),
        quality: settings.sound.quality,
        normalize: settings.sound.normalize,
        equalizer: equalizer(&settings.equalizer),
        fade: fade(&settings.crossfade),
        device: settings
            .sound
            .output
            .as_ref()
            .map(|output| DeviceId(output.id.clone())),
        podcast_speed: settings.remembered.podcast_speed,
        adding: match settings.playback.play_next {
            settings::PlayNext::Next => Adding::Next,
            settings::PlayNext::Line => Adding::Line,
        },
    }
}

/// Where downloads go: where the user wants them, or else to the usual place.
pub fn download_folder(settings: &settings::Downloads, usual: &Path) -> PathBuf {
    settings
        .folder
        .clone()
        .unwrap_or_else(|| usual.to_path_buf())
}

/// `display_scale` is how many pixels of the screen a logical one of the system
/// has, without the scale of the interface: covers in the files are made for it.
pub fn downloads(
    settings: &settings::Downloads,
    usual: &Path,
    display_scale: f32,
) -> DownloadSettings {
    DownloadSettings {
        folder: download_folder(settings, usual),
        at_once: settings.at_once.into(),
        file_name: settings.file_name,
        subfolders: settings.subfolders,
        lyrics: settings.lyrics,
        display_scale,
    }
}

/// What the engine went by the last time it looked.
pub struct Applied {
    pub settings: Arc<Settings>,
    /// The damaged file of settings that was told about.
    pub backup: Option<PathBuf>,
    pub display_scale: f32,
}

impl Engine {
    /// Tells everybody about the settings that are other ones than the last
    /// time. What takes longer is in the answers: they have to be awaited, all
    /// at the same time. Not for the interface thread.
    #[must_use]
    pub fn follow_settings(&self) -> Vec<Answer<()>> {
        let mut applied = lock(&self.applied);
        let preferences = self.preferences();
        if let Some(backup) = preferences.backup()
            && applied.backup.as_ref() != Some(&backup)
        {
            applied.backup = Some(backup.clone());
            self.tell(Notice::SettingsReplaced(backup));
        }
        let now = preferences.get();
        let before = mem::replace(&mut applied.settings, now.clone());
        let mut work = Vec::new();

        self.follow_player(&player(&before), &player(&now));
        let (limits, old) = (&now.cache, &before.cache);
        if old.limit_gb != limits.limit_gb {
            // It happens whether or not anybody waits.
            drop(self.player.set_cache_limit(cache_limit(limits.limit_gb)));
        }
        self.pictures.set_limit(cache_limit(limits.pictures_gb));
        if before.downloads != now.downloads {
            let settings = downloads(&now.downloads, &self.ground.music, applied.display_scale);
            if let Some(uploads) = &*lock(&self.uploads) {
                uploads.set_at_once(settings.at_once);
            }
            self.downloads.set_settings(settings);
        }
        if before.proxy != now.proxy {
            let proxy = proxy(&now.proxy).unwrap_or_else(|| {
                self.tell(Notice::BadProxy);
                nowhere()
            });
            self.pictures.set_proxy(&now.proxy);
            if let Err(error) = self.connection.set_proxy(proxy) {
                log::error!("the proxy cannot be used: {error}");
            }
        }
        self.connection.set_ways(ways(&now.service));
        self.pictures.set_small(now.service.small_pictures);
        if before.signing != now.signing {
            let answer = self.connection.set_signer(signer(&now.signing));
            work.push(Box::pin(async move { answer.await.map(drop) }) as Answer<()>);
        }
        if before.privacy.report_plays != now.privacy.report_plays {
            work.push(self.backend.set_reporting(now.privacy.report_plays));
        }
        work
    }

    fn follow_player(&self, before: &PlayerSettings, now: &PlayerSettings) {
        let player = &self.player;
        if before.volume != now.volume {
            player.set_volume(now.volume);
        }
        if before.quality != now.quality {
            player.set_quality(now.quality);
        }
        if before.normalize != now.normalize {
            player.set_normalize(now.normalize);
        }
        if before.equalizer != now.equalizer {
            player.set_equalizer(now.equalizer);
        }
        if before.fade != now.fade {
            player.set_fade(now.fade);
        }
        if before.device != now.device {
            player.select_device(now.device.clone());
        }
        if before.podcast_speed != now.podcast_speed {
            player.set_podcast_speed(now.podcast_speed);
        }
        if before.adding != now.adding {
            player.set_adding(now.adding);
        }
    }

    /// See [`downloads`]. Cheap when it is the same.
    pub fn set_display_scale(&self, scale: f32) {
        let mut applied = lock(&self.applied);
        if applied.display_scale != scale {
            applied.display_scale = scale;
            let settings = &applied.settings.downloads;
            self.downloads
                .set_settings(downloads(settings, &self.ground.music, scale));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turned_up_bands_make_room_for_themselves() {
        let mut settings = settings::Equalizer {
            enabled: true,
            ..Default::default()
        };
        settings.gains.0[3] = 6.0;
        settings.gains.0[4] = -9.0;
        assert_eq!(equalizer(&settings).preamp, -6.0);
        settings.gains.0[3] = 0.0;
        assert_eq!(equalizer(&settings).preamp, 0.0, "only cuts need no room");
        settings.enabled = false;
        assert_eq!(equalizer(&settings), Equalizer::default());
    }

    #[test]
    fn no_seconds_mean_no_crossfade() {
        let mut settings = settings::Crossfade {
            on_skip: true,
            ..Default::default()
        };
        assert!(!fade(&settings).at_end && !fade(&settings).on_skip);
        settings.seconds = 4;
        assert!(fade(&settings).at_end && fade(&settings).on_skip);
    }

    #[test]
    fn half_a_proxy_is_none() {
        let mut settings = settings::Proxy {
            mode: ProxyMode::Custom,
            host: Some("proxy.example".into()),
            ..Default::default()
        };
        assert_eq!(proxy(&settings), None);
        settings.port = Some(8080);
        assert!(matches!(proxy(&settings), Some(Proxy::Custom(_))));
        settings.host = Some("http://proxy.example".into());
        assert_eq!(proxy(&settings), None);
    }
}
