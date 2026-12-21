use ndk::audio::{AudioDirection, AudioFormat, AudioStream, AudioStreamBuilder, AudioStreamState};
use ruffle_core::backend::audio::{
    swf, AudioBackend, AudioMixer, DecodeError, RegisterError, SoundHandle, SoundInstanceHandle,
    SoundStreamInfo, SoundTransform,
};

use ruffle_core::impl_audio_mixer_backend;

pub struct AAudioAudioBackend {
    pub stream: Option<AudioStream>,
    pub mixer: AudioMixer,
    pub paused: bool,
}

type Error = Box<dyn std::error::Error>;

impl AAudioAudioBackend {
    pub fn new() -> Result<Self, Error> {
        let mixer = AudioMixer::new(2, 44100);

        let mut result = Self {
            stream: None,
            mixer,
            paused: true,
        };

        result.recreate_stream()?;

        Ok(result)
    }

    pub fn recreate_stream(&mut self) -> Result<(), Error> {
        let proxy = self.mixer.proxy();

        let stream = AudioStreamBuilder::new()?
            .direction(AudioDirection::Output)
            .format(AudioFormat::PCM_Float)
            .channel_count(2)
            .sample_rate(44100)
            .performance_mode(ndk::audio::AudioPerformanceMode::LowLatency)
            .data_callback(Box::new(move |_stream, data, len| {
                let sl = unsafe {
                    std::slice::from_raw_parts_mut::<f32>(data as *mut f32, len as usize * 2)
                };
                proxy.mix(sl);
                ndk::audio::AudioCallbackResult::Continue
            }))
            .open_stream()?;

        if !self.paused {
            stream.request_start()?;
        }

        self.stream = Some(stream);
        Ok(())
    }

    /// Called every tick: replaces a stream the system disconnected (route
    /// change, output closed right after open) or one that failed to (re)open.
    pub fn recreate_stream_if_needed(&mut self) {
        let needs_recreate = match self.stream.as_ref() {
            Some(stream) => stream.state() == AudioStreamState::Disconnected,
            None => true,
        };
        if needs_recreate {
            self.try_recreate_stream();
        }
    }

    /// Recreation that never panics. On failure the stream is dropped so the
    /// next tick retries; the player keeps running silent meanwhile.
    fn try_recreate_stream(&mut self) {
        // Drop the dead stream first so its callback stops before a new one opens.
        self.stream = None;
        if let Err(e) = self.recreate_stream() {
            log::warn!("Audio stream could not be recreated, will retry: {e}");
        }
    }
}

impl AudioBackend for AAudioAudioBackend {
    impl_audio_mixer_backend!(mixer);

    // AAudio can disconnect a stream at any moment, including between
    // open_stream() and the first request_start(). That is an expected runtime
    // condition, not a bug, so neither of these may panic: record the wanted
    // state and rebuild the stream, which starts it when not paused.
    fn play(&mut self) {
        self.paused = false;
        let started = match self.stream.as_ref() {
            Some(stream) => stream.request_start(),
            None => return self.try_recreate_stream(),
        };
        if let Err(e) = started {
            log::warn!("Audio stream failed to start ({e}), recreating");
            self.try_recreate_stream();
        }
    }

    fn pause(&mut self) {
        self.paused = true;
        if let Some(stream) = self.stream.as_ref() {
            if let Err(e) = stream.request_pause() {
                // A dead stream is already silent; the tick loop replaces it
                // (left paused) so a later play() has something to start.
                log::warn!("Audio stream failed to pause: {e}");
            }
        }
    }
}
