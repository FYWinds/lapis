//! Converts the settings for the parts of the engine and applies changes.

use std::{
    io, mem,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use async_channel::Sender;
use lapis_api::{Proxy, ProxyProtocol, ProxyServer, SignServer, SignerConfig, Ways};
use lapis_files::DownloadSettings;
use lapis_model::Answer;
use lapis_player::queue::{Adding, Picking, Shuffling};
use lapis_player::{
    Curve, DeviceId, Equalizer, Fade, OnDevice, OtherSound, OutputSettings,
    Settings as PlayerSettings,
};
use lapis_store::{
    Preferences, Settings,
    settings::{self, FadeCurve, ProxyMode, Service},
};
use reqwest::Client;

use super::{Engine, Notice, lock};

const GIGABYTE: u64 = 1_000_000_000;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
/// The longest wait for the next chunk of a response.
const READ_TIMEOUT: Duration = Duration::from_secs(10);

/// The user's options for requests to the service.
pub fn ways(service: &Service) -> Ways {
    Ways {
        compress: service.compress,
        from_mainland: service.from_mainland,
    }
}

/// `None` if the configured proxy is invalid.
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

/// An HTTP client for public files. It uses the user's proxy, but is otherwise
/// separate from the requests to the service.
pub fn client(settings: &settings::Proxy) -> io::Result<Client> {
    let builder = Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(READ_TIMEOUT)
        // Far from the servers a single connection is slow, no matter how many
        // requests share it: it can take three times as long as several.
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

/// A proxy address where nothing is listening, used in place of an invalid
/// proxy so that no request gets out. Connecting without the proxy would reveal
/// to the network what the user wanted to hide from it.
pub fn nowhere() -> Proxy {
    let server = ProxyServer::new(ProxyProtocol::Http, "127.0.0.1", 1, None, None);
    Proxy::Custom(server.expect("the address and port are valid"))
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

/// Converts to bytes. Zero gigabytes means no limit.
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
        timer_fades: settings.playback.timer_fades,
        timer_finishes: settings.remembered.timer_finishes,
        shuffling: match settings.playback.shuffle {
            settings::Shuffle::Varied => Shuffling::Varied,
            settings::Shuffle::Random => Shuffling::Random,
        },
        picking: match settings.playback.heartbeat_pick {
            settings::HeartbeatPick::Replace => Picking::Replace,
            settings::HeartbeatPick::CutIn => Picking::CutIn,
            settings::HeartbeatPick::Restart => Picking::Restart,
        },
        other_sound: match settings.playback.other_sound {
            settings::OtherSound::Ignore => OtherSound::Ignore,
            settings::OtherSound::Lower => OtherSound::Lower,
            settings::OtherSound::Pause => OtherSound::Pause,
        },
        ignored_programs: (settings.playback.ignored_programs.iter())
            .map(|program| program.file.clone())
            .collect(),
    }
}

/// The folder the user chose for downloads, or else `usual`.
pub fn download_folder(settings: &settings::Downloads, usual: &Path) -> PathBuf {
    settings
        .folder
        .clone()
        .unwrap_or_else(|| usual.to_path_buf())
}

/// `display_scale` is the number of physical pixels per logical pixel of the
/// system, without the scale of the interface. It determines the size of the
/// covers in the files.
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
        extra_tags: settings.extra_tags,
        display_scale,
    }
}

/// The state that was applied last.
pub struct Applied {
    pub settings: Arc<Settings>,
    /// The audio engine has applied the volume and equalizer of another device,
    /// so `settings` no longer has the ones in use.
    pub output_changed: bool,
    /// The backup of a damaged settings file that was already reported.
    pub backup: Option<PathBuf>,
    pub display_scale: f32,
}

/// Switches the settings to those of the output device that is used next.
pub fn follow_output(
    preferences: Arc<Preferences>,
    applied: Arc<Mutex<Applied>>,
    notices: Sender<Notice>,
) -> OnDevice {
    let mut is_start = true;
    Box::new(move |device| {
        // Without the lock, `Engine::follow_settings` could still be about to set
        // the volume of the previous device.
        let mut applied = lock(&applied);
        applied.output_changed = true;
        let mut now = None;
        let mut notice = None;
        preferences.update(|settings| {
            let old_volume = settings.remembered.volume;
            let old_equalizer = equalizer(&settings.equalizer);
            settings.use_output(&device.id.0);
            let new_volume = settings.remembered.volume;
            let new_equalizer = equalizer(&settings.equalizer);
            now = Some(OutputSettings {
                volume: volume(settings),
                equalizer: new_equalizer,
            });
            let equalizer_changed = new_equalizer != old_equalizer;
            if new_volume != old_volume || equalizer_changed {
                notice = Some(Notice::OutputChanged {
                    device: device.name.clone(),
                    volume: (new_volume != old_volume).then_some(new_volume),
                    equalizer: equalizer_changed.then(|| settings.equalizer.clone()),
                });
            }
        });
        // The first device is not a change that the user has to know about.
        if !mem::take(&mut is_start)
            && let Some(notice) = notice
        {
            // Fails only when the receiver is gone.
            let _ = notices.try_send(notice);
        }
        now
    })
}

impl Engine {
    /// Applies the settings that have changed since the last call. The slow
    /// parts are in the returned answers, which must all be awaited
    /// concurrently. Do not call on the UI thread.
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

        let output_changed = mem::take(&mut applied.output_changed);
        self.follow_player(&player(&before), &player(&now), output_changed);
        let (limits, old) = (&now.cache, &before.cache);
        if old.limit_gb != limits.limit_gb {
            // Takes effect whether or not the result is awaited.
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

    fn follow_player(&self, before: &PlayerSettings, now: &PlayerSettings, output_changed: bool) {
        let player = &self.player;
        if output_changed || before.volume != now.volume {
            player.set_volume(now.volume);
        }
        if before.quality != now.quality {
            player.set_quality(now.quality);
        }
        if before.normalize != now.normalize {
            player.set_normalize(now.normalize);
        }
        if output_changed || before.equalizer != now.equalizer {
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
        if before.timer_fades != now.timer_fades {
            player.set_timer_fades(now.timer_fades);
        }
        if before.timer_finishes != now.timer_finishes {
            player.set_timer_finishes(now.timer_finishes);
        }
        if before.shuffling != now.shuffling {
            player.set_shuffling(now.shuffling);
        }
        if before.picking != now.picking {
            player.set_picking(now.picking);
        }
        if before.other_sound != now.other_sound {
            player.set_other_sound(now.other_sound);
        }
        if before.ignored_programs != now.ignored_programs {
            player.set_ignored_programs(now.ignored_programs.clone());
        }
    }

    /// See [`downloads`]. Does nothing if the scale has not changed.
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
        settings.gains.0[4] = -9.0;
        assert_eq!(equalizer(&settings).preamp, 0.0, "cuts need no headroom");
        settings.gains.0[3] = 6.0;
        assert_eq!(equalizer(&settings).preamp, -6.0);
    }
}
