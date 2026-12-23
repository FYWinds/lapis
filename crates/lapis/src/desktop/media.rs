//! System media controls: the panel above the volume control, the lock screen,
//! media keys and headset buttons.

use std::time::Duration;

use async_channel::Sender;
use windows::{
    Foundation::{TimeSpan, TypedEventHandler},
    Media::{
        MediaPlaybackStatus, MediaPlaybackType, SystemMediaTransportControls,
        SystemMediaTransportControlsButton as Button,
        SystemMediaTransportControlsTimelineProperties,
    },
    Storage::Streams::{DataWriter, InMemoryRandomAccessStream, RandomAccessStreamReference},
    Win32::{Foundation::HWND, System::WinRT::ISystemMediaTransportControlsInterop},
    core::{HSTRING, Result, factory},
};

use super::Event;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaEvent {
    Play,
    Pause,
    Next,
    Previous,
    Stop,
    Seek(Duration),
}

pub struct Playing<'a> {
    pub title: &'a str,
    pub artist: &'a str,
    pub album: &'a str,
    /// Contents of a JPEG or PNG file.
    pub cover: Option<&'a [u8]>,
}

pub struct MediaControls {
    controls: SystemMediaTransportControls,
}

impl MediaControls {
    /// The window has to live as long as the controls, as the hidden one of
    /// `SystemWindow` does. Events arrive on a system thread.
    pub fn new(hwnd: HWND, events: Sender<Event>) -> Result<Self> {
        let interop =
            factory::<SystemMediaTransportControls, ISystemMediaTransportControlsInterop>()?;
        let controls: SystemMediaTransportControls = unsafe { interop.GetForWindow(hwnd)? };
        controls.SetIsPlayEnabled(true)?;
        controls.SetIsPauseEnabled(true)?;
        controls.SetIsNextEnabled(true)?;
        controls.SetIsStopEnabled(true)?;
        let seeks = events.clone();
        controls.ButtonPressed(&TypedEventHandler::new(
            move |_,
                  args: windows::core::Ref<
                windows::Media::SystemMediaTransportControlsButtonPressedEventArgs,
            >| {
                let event = match args.ok()?.Button()? {
                    Button::Play => MediaEvent::Play,
                    Button::Pause => MediaEvent::Pause,
                    Button::Next => MediaEvent::Next,
                    Button::Previous => MediaEvent::Previous,
                    Button::Stop => MediaEvent::Stop,
                    _ => return Ok(()),
                };
                _ = events.try_send(Event::Media(event));
                Ok(())
            },
        ))?;
        controls.PlaybackPositionChangeRequested(&TypedEventHandler::new(
            move |_,
                  args: windows::core::Ref<
                windows::Media::PlaybackPositionChangeRequestedEventArgs,
            >| {
                let position = args.ok()?.RequestedPlaybackPosition()?;
                _ = seeks.try_send(Event::Media(MediaEvent::Seek(from_span(position))));
                Ok(())
            },
        ))?;
        Ok(Self { controls })
    }

    pub fn set_track(&self, track: &Playing) -> Result<()> {
        let updater = self.controls.DisplayUpdater()?;
        updater.ClearAll()?;
        updater.SetType(MediaPlaybackType::Music)?;
        let music = updater.MusicProperties()?;
        music.SetTitle(&HSTRING::from(track.title))?;
        music.SetArtist(&HSTRING::from(track.artist))?;
        music.SetAlbumTitle(&HSTRING::from(track.album))?;
        if let Some(cover) = track.cover {
            let stream = InMemoryRandomAccessStream::new()?;
            let writer = DataWriter::CreateDataWriter(&stream)?;
            writer.WriteBytes(cover)?;
            // The stream is in memory, so this does not block.
            writer.StoreAsync()?.join()?;
            writer.DetachStream()?;
            stream.Seek(0)?;
            updater.SetThumbnail(&RandomAccessStreamReference::CreateFromStream(&stream)?)?;
        }
        updater.Update()
    }

    pub fn set_playing(&self, playing: bool) -> Result<()> {
        self.controls.SetPlaybackStatus(if playing {
            MediaPlaybackStatus::Playing
        } else {
            MediaPlaybackStatus::Paused
        })
    }

    /// The system advances the position itself during playback. It expects an
    /// update immediately after a seek and otherwise every few seconds.
    pub fn set_position(&self, position: Duration, length: Duration) -> Result<()> {
        let timeline = SystemMediaTransportControlsTimelineProperties::new()?;
        timeline.SetStartTime(TimeSpan::default())?;
        timeline.SetMinSeekTime(TimeSpan::default())?;
        timeline.SetEndTime(to_span(length))?;
        timeline.SetMaxSeekTime(to_span(length))?;
        timeline.SetPosition(to_span(position))?;
        self.controls.UpdateTimelineProperties(&timeline)
    }

    /// Whether the controls are shown and receive the media keys.
    pub fn set_enabled(&self, enabled: bool) -> Result<()> {
        self.controls.SetIsEnabled(enabled)
    }

    pub fn set_can_go_back(&self, can: bool) -> Result<()> {
        self.controls.SetIsPreviousEnabled(can)
    }

    /// Removes the player from the panel.
    pub fn clear(&self) -> Result<()> {
        self.controls.DisplayUpdater()?.ClearAll()?;
        self.controls.SetPlaybackStatus(MediaPlaybackStatus::Closed)
    }
}

/// `TimeSpan` is in units of 100 ns.
fn to_span(time: Duration) -> TimeSpan {
    TimeSpan {
        Duration: (time.as_nanos() / 100) as i64,
    }
}

fn from_span(span: TimeSpan) -> Duration {
    Duration::from_nanos(span.Duration.max(0) as u64 * 100)
}
