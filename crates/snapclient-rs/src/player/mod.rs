//! Audio output backends.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use snapcast_client::AudioFrame;
use snapcast_client::connection::now_usec;
use snapcast_client::stream::{SampleEncoding, Stream};
use snapcast_client::time_provider::TimeProvider;
use tokio::sync::{mpsc, watch};

use crate::mixer::VolumeState;

/// Start audio output once the stream has a valid format. Dropping the stop
/// sender stops playback, including any active blocking audio worker.
pub async fn play_audio(
    rx: mpsc::Receiver<AudioFrame>,
    stream: Arc<Mutex<Stream>>,
    time_provider: Arc<Mutex<TimeProvider>>,
    volume: Arc<VolumeState>,
    player_name: String,
    soundcard: String,
    mut stop: watch::Receiver<()>,
) {
    tokio::spawn(async move {
        let mut rx = rx;
        while rx.recv().await.is_some() {}
    });

    loop {
        let (format, encoding) = loop {
            if stop.has_changed().is_err() {
                return;
            }
            {
                let s = stream.lock().unwrap_or_else(|e| e.into_inner());
                let f = s.format();
                if f.rate() > 0 && f.channels() > 0 {
                    break (f, s.encoding());
                }
            }
            tokio::select! {
                _ = stop.changed() => return,
                _ = tokio::time::sleep(Duration::from_millis(100)) => {}
            }
        };

        tracing::info!(
            rate = format.rate(),
            bits = format.bits(),
            channels = format.channels(),
            "Audio format detected"
        );

        let stream_clone = Arc::clone(&stream);
        let tp_clone = Arc::clone(&time_provider);
        let vol_clone = Arc::clone(&volume);
        let worker_stop = stop.clone();
        let player_selector = player_name.clone();
        let soundcard_selector = soundcard.clone();
        let result = tokio::task::spawn_blocking(move || {
            run_backend(
                stream_clone,
                tp_clone,
                format,
                encoding,
                vol_clone,
                &player_selector,
                &soundcard_selector,
                worker_stop,
            )
        })
        .await;
        if stop.has_changed().is_err() {
            return;
        }
        match result {
            Ok(Ok(())) => {
                tracing::info!("Audio format change detected, restarting player");
                continue;
            }
            Ok(Err(e)) => {
                tracing::error!(error = %e, "Audio output failed, retrying in 1s");
            }
            Err(e) => {
                tracing::error!(error = %e, "Task join failed, restarting in 1s");
            }
        }
        tokio::select! {
            _ = stop.changed() => return,
            _ = tokio::time::sleep(Duration::from_secs(1)) => {}
        }
    }
}

fn run_backend(
    stream: Arc<Mutex<Stream>>,
    time_provider: Arc<Mutex<TimeProvider>>,
    format: snapcast_proto::SampleFormat,
    encoding: SampleEncoding,
    volume: Arc<VolumeState>,
    player_name: &str,
    soundcard: &str,
    stop: watch::Receiver<()>,
) -> anyhow::Result<()> {
    match player_name {
        "" | "cpal" => run_cpal(
            stream,
            time_provider,
            format,
            encoding,
            volume,
            soundcard,
            stop,
        ),
        "alsa" => {
            #[cfg(all(target_os = "linux", feature = "alsa-backend"))]
            {
                run_alsa(
                    stream,
                    time_provider,
                    format,
                    encoding,
                    volume,
                    soundcard,
                    stop,
                )
            }
            #[cfg(not(all(target_os = "linux", feature = "alsa-backend")))]
            {
                anyhow::bail!(
                    "ALSA backend is unavailable in this build; use --player cpal or rebuild with feature `alsa-backend` on Linux"
                )
            }
        }
        other => anyhow::bail!("unsupported player backend: {other}"),
    }
}

fn select_output_config(
    configs: impl IntoIterator<Item = cpal::SupportedStreamConfigRange>,
    format: snapcast_proto::SampleFormat,
    allow_resampling: bool,
) -> Option<cpal::SupportedStreamConfig> {
    configs
        .into_iter()
        .filter(|config| {
            config.channels() == format.channels()
                && config.sample_format() == cpal::SampleFormat::F32
        })
        .filter_map(|config| {
            let rate = if allow_resampling {
                format
                    .rate()
                    .clamp(config.min_sample_rate(), config.max_sample_rate())
            } else {
                format.rate()
            };
            config.try_with_sample_rate(rate)
        })
        .min_by_key(|config| config.sample_rate().abs_diff(format.rate()))
}

#[derive(Debug, PartialEq, Eq)]
enum SoundcardSelector<'a> {
    Default,
    Index(usize),
    Name(&'a str),
}

fn parse_soundcard_selector(selector: &str) -> anyhow::Result<SoundcardSelector<'_>> {
    let trimmed = selector.trim();
    anyhow::ensure!(
        !trimmed.is_empty(),
        "--soundcard requires a non-empty value"
    );
    if trimmed.eq_ignore_ascii_case("default") {
        return Ok(SoundcardSelector::Default);
    }
    if let Ok(index) = trimmed.parse::<isize>() {
        anyhow::ensure!(index >= 0, "--soundcard index must be >= 0");
        return Ok(SoundcardSelector::Index(index as usize));
    }
    Ok(SoundcardSelector::Name(trimmed))
}

fn select_device_by_index<T>(
    devices: impl IntoIterator<Item = T>,
    idx: usize,
) -> anyhow::Result<T> {
    devices
        .into_iter()
        .nth(idx)
        .ok_or_else(|| anyhow::anyhow!("no output device at index {idx}"))
}

#[derive(Default)]
struct RtAudioCounters {
    callbacks: AtomicUsize,
    silence_fallbacks: AtomicUsize,
    format_mismatches: AtomicUsize,
    resampler_errors: AtomicUsize,
    adaptive_ratio_errors: AtomicUsize,
    cpal_stream_errors: AtomicUsize,
    alsa_xruns: AtomicUsize,
    alsa_ratio_errors: AtomicUsize,
}

impl RtAudioCounters {
    fn log_and_reset(&self) {
        let callbacks = self.callbacks.swap(0, Ordering::Relaxed);
        let silence_fallbacks = self.silence_fallbacks.swap(0, Ordering::Relaxed);
        let format_mismatches = self.format_mismatches.swap(0, Ordering::Relaxed);
        if callbacks > 0 {
            tracing::debug!(
                callbacks,
                silence_fallbacks,
                format_mismatches,
                "Audio callback hot-path stats (1s)"
            );
        }

        let resampler_errors = self.resampler_errors.swap(0, Ordering::Relaxed);
        if resampler_errors > 0 {
            tracing::warn!(count = resampler_errors, "Resampling callback failures");
        }

        let adaptive_ratio_errors = self.adaptive_ratio_errors.swap(0, Ordering::Relaxed);
        if adaptive_ratio_errors > 0 {
            tracing::warn!(
                count = adaptive_ratio_errors,
                "Adaptive resampling ratio updates failed"
            );
        }

        let cpal_stream_errors = self.cpal_stream_errors.swap(0, Ordering::Relaxed);
        if cpal_stream_errors > 0 {
            tracing::warn!(count = cpal_stream_errors, "CPAL stream errors");
        }

        let alsa_xruns = self.alsa_xruns.swap(0, Ordering::Relaxed);
        if alsa_xruns > 0 {
            tracing::warn!(backend = "alsa", count = alsa_xruns, "Audio stream xruns");
        }

        let alsa_ratio_errors = self.alsa_ratio_errors.swap(0, Ordering::Relaxed);
        if alsa_ratio_errors > 0 {
            tracing::warn!(
                backend = "alsa",
                count = alsa_ratio_errors,
                "Adaptive ALSA resampling ratio updates failed"
            );
        }
    }
}

fn spawn_rt_counter_reporter(
    stop: watch::Receiver<()>,
    counters: Arc<RtAudioCounters>,
) -> (Arc<AtomicUsize>, std::thread::JoinHandle<()>) {
    let running = Arc::new(AtomicUsize::new(1));
    let running_for_thread = Arc::clone(&running);
    let stop = stop;
    let handle = std::thread::spawn(move || {
        while running_for_thread.load(Ordering::Relaxed) == 1
            && matches!(stop.has_changed(), Ok(false))
        {
            std::thread::sleep(Duration::from_secs(1));
            counters.log_and_reset();
        }
        counters.log_and_reset();
    });
    (running, handle)
}

fn run_cpal(
    stream: Arc<Mutex<Stream>>,
    time_provider: Arc<Mutex<TimeProvider>>,
    format: snapcast_proto::SampleFormat,
    encoding: SampleEncoding,
    volume: Arc<VolumeState>,
    soundcard: &str,
    stop: watch::Receiver<()>,
) -> anyhow::Result<()> {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

    let host = cpal::default_host();
    let device = match parse_soundcard_selector(soundcard)? {
        SoundcardSelector::Default => host
            .default_output_device()
            .ok_or_else(|| anyhow::anyhow!("no output device"))?,
        SoundcardSelector::Index(idx) => select_device_by_index(host.output_devices()?, idx)?,
        SoundcardSelector::Name(name) => {
            let mut matching = None;
            for candidate in host.output_devices()? {
                let candidate_desc = candidate.description().ok().map(|d| d.name().to_string());
                let is_match = candidate_desc.as_deref() == Some(name);
                if is_match {
                    matching = Some(candidate);
                    break;
                }
            }
            matching.ok_or_else(|| anyhow::anyhow!("no output device named '{name}'"))?
        }
    };

    match device.description() {
        Ok(description) => tracing::info!(device = %description.name(), "Using audio device"),
        Err(error) => tracing::warn!(%error, "Could not read audio device description"),
    }

    let allow_resampling = cfg!(feature = "resampler");
    let config = select_output_config(device.supported_output_configs()?, format, allow_resampling)
        .ok_or_else(|| {
            let requirement = if allow_resampling {
                "at any sample rate (channel conversion is not supported)"
            } else {
                "at the stream sample rate (resampler feature is disabled)"
            };
            anyhow::anyhow!(
                "no compatible f32 output for {} Hz/{} ch: device must support f32 with {} channels {requirement}",
                format.rate(),
                format.channels(),
                format.channels()
            )
        })?
        .config();

    let device_rate = config.sample_rate;
    let device_channels = usize::from(config.channels);

    #[cfg(feature = "resampler")]
    let mut resampler = if device_rate != format.rate() {
        tracing::warn!(
            input_rate = format.rate(),
            output_rate = device_rate,
            "Resampling audio"
        );
        let device_format = snapcast_proto::SampleFormat::new(device_rate, 32, config.channels);
        #[cfg(feature = "adaptive-resampling")]
        {
            let output_frames = (device_rate / 50).max(2) as usize;
            AdaptivePlaybackResampler::new(format, device_format, encoding, output_frames)?
        }
        #[cfg(not(feature = "adaptive-resampling"))]
        {
            PlaybackResampler::new(format, device_format, encoding)?
        }
    } else {
        None
    };
    #[cfg(all(feature = "resampler", feature = "adaptive-resampling"))]
    let mut drift_controller = resampler
        .as_ref()
        .map(|_| RatioPiController::new((device_rate / 50).max(2) as f64, 5));

    let stream_cb = Arc::clone(&stream);
    let tp_cb = Arc::clone(&time_provider);
    let rt_counters = Arc::new(RtAudioCounters::default());
    let rt_counters_cb = Arc::clone(&rt_counters);
    let rt_counters_error_cb = Arc::clone(&rt_counters);
    let decode_plan = output_decode_plan(format, encoding);
    // Reused across callbacks and resized in place to minimize heap activity in
    // the realtime audio path. Allocating inside a cpal callback can stall the
    // audio thread and cause xruns/glitches.
    let mut pcm_buf: Vec<u8> = Vec::new();
    let cpal_stream = device.build_output_stream(
        config,
        move |data: &mut [f32], info: &cpal::OutputCallbackInfo| {
            rt_counters_cb.callbacks.fetch_add(1, Ordering::Relaxed);
            let num_frames = data.len() / device_channels;

            let timestamp = info.timestamp();
            let buffer_dac_usec = timestamp
                .playback
                .duration_since(timestamp.callback)
                .as_micros() as i64;

            let server_now = {
                let tp = tp_cb.lock().unwrap_or_else(|e| e.into_inner());
                now_usec() + tp.diff_to_server_usec()
            };

            #[cfg(feature = "resampler")]
            if let Some(ref mut r) = resampler {
                if r.fill(data, |pcm, frames, offset_usec| {
                    pcm.fill(0);
                    let mut s = stream_cb.lock().unwrap_or_else(|e| e.into_inner());
                    if s.format() == format && s.encoding() == encoding {
                        if !s.get_player_chunk_or_silence(
                            server_now,
                            buffer_dac_usec + offset_usec,
                            pcm,
                            frames,
                        ) {
                            rt_counters_cb
                                .silence_fallbacks
                                .fetch_add(1, Ordering::Relaxed);
                        }
                    } else {
                        rt_counters_cb
                            .format_mismatches
                            .fetch_add(1, Ordering::Relaxed);
                    }
                })
                .is_err()
                {
                    rt_counters_cb
                        .resampler_errors
                        .fetch_add(1, Ordering::Relaxed);
                    data.fill(0.0);
                    return;
                }
            } else {
                let mut s = stream_cb.lock().unwrap_or_else(|e| e.into_inner());
                if s.format() != format || s.encoding() != encoding {
                    rt_counters_cb
                        .format_mismatches
                        .fetch_add(1, Ordering::Relaxed);
                    data.fill(0.0);
                    return;
                }
                let frame_size = usize::from(format.frame_size());
                if frame_size == 0 {
                    data.fill(0.0);
                    return;
                }
                pcm_buf.resize(num_frames * frame_size, 0);
                if !s.get_player_chunk_or_silence(
                    server_now,
                    buffer_dac_usec + (num_frames as i64 * 1_000_000) / i64::from(device_rate),
                    &mut pcm_buf,
                    num_frames as u32,
                ) {
                    rt_counters_cb
                        .silence_fallbacks
                        .fetch_add(1, Ordering::Relaxed);
                }
                drop(s);
                write_samples_to_output_with_plan(data, &pcm_buf, decode_plan);
            }
            #[cfg(not(feature = "resampler"))]
            {
                let mut s = stream_cb.lock().unwrap_or_else(|e| e.into_inner());
                if s.format() != format || s.encoding() != encoding {
                    rt_counters_cb
                        .format_mismatches
                        .fetch_add(1, Ordering::Relaxed);
                    data.fill(0.0);
                    return;
                }
                let frame_size = usize::from(format.frame_size());
                if frame_size == 0 {
                    data.fill(0.0);
                    return;
                }
                pcm_buf.resize(num_frames * frame_size, 0);
                if !s.get_player_chunk_or_silence(
                    server_now,
                    buffer_dac_usec + (num_frames as i64 * 1_000_000) / i64::from(device_rate),
                    &mut pcm_buf,
                    num_frames as u32,
                ) {
                    rt_counters_cb
                        .silence_fallbacks
                        .fetch_add(1, Ordering::Relaxed);
                }
                drop(s);
                write_samples_to_output_with_plan(data, &pcm_buf, decode_plan);
            }

            // Apply software volume
            apply_software_volume(data, volume.gain());

            #[cfg(all(feature = "resampler", feature = "adaptive-resampling"))]
            if let (Some(ref mut r), Some(ref mut ctl)) =
                (resampler.as_mut(), drift_controller.as_mut())
            {
                let measured_delay_frames =
                    ((buffer_dac_usec.max(0) as f64) * f64::from(device_rate)) / 1_000_000.0;
                if let Some(ratio) = ctl.update(measured_delay_frames) {
                    if r.set_ratio_relative(ratio, true).is_err() {
                        rt_counters_cb
                            .adaptive_ratio_errors
                            .fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
        },
        move |_err| {
            rt_counters_error_cb
                .cpal_stream_errors
                .fetch_add(1, Ordering::Relaxed);
        },
        None,
    )?;

    let (rt_reporter_running, rt_reporter_handle) =
        spawn_rt_counter_reporter(stop.clone(), Arc::clone(&rt_counters));
    let output_result = run_output(
        &stop,
        || Ok(cpal_stream.play()?),
        || {
            tracing::info!("Audio playback started");
            #[cfg(target_os = "linux")]
            crate::notify_status(&format!("Playing {device_rate} Hz/{device_channels} ch"));
        },
        || {
            let s = stream.lock().unwrap_or_else(|e| e.into_inner());
            s.format() == format && s.encoding() == encoding
        },
    );
    rt_reporter_running.store(0, Ordering::Relaxed);
    let _ = rt_reporter_handle.join();
    output_result
}

#[cfg(all(target_os = "linux", feature = "alsa-backend"))]
fn run_alsa(
    stream: Arc<Mutex<Stream>>,
    time_provider: Arc<Mutex<TimeProvider>>,
    format: snapcast_proto::SampleFormat,
    encoding: SampleEncoding,
    volume: Arc<VolumeState>,
    soundcard: &str,
    stop: watch::Receiver<()>,
) -> anyhow::Result<()> {
    use alsa::pcm::{Access, HwParams, PCM};
    use alsa::{Direction, ValueOr};

    let device_name = match parse_soundcard_selector(soundcard)? {
        SoundcardSelector::Default => "default".to_string(),
        SoundcardSelector::Index(idx) => {
            anyhow::bail!(
                "ALSA backend does not support --soundcard index selection ({idx}); use an ALSA PCM name such as 'default' or 'hw:0,0'"
            )
        }
        SoundcardSelector::Name(name) => name.to_string(),
    };

    let pcm = PCM::new(&device_name, Direction::Playback, false)?;
    let hwp = HwParams::any(&pcm)?;
    hwp.set_access(Access::RWInterleaved)?;
    hwp.set_channels(u32::from(format.channels()))?;
    hwp.set_rate(format.rate(), ValueOr::Nearest)?;
    let output_format = negotiate_alsa_output_format(&hwp)?;
    let _ = hwp.set_period_time_near(20_000, ValueOr::Nearest);
    let _ = hwp.set_buffer_time_near(200_000, ValueOr::Nearest);
    pcm.hw_params(&hwp)?;
    pcm.prepare()?;

    let device_rate = hwp.get_rate()?;
    let device_channels = usize::try_from(hwp.get_channels()?).unwrap_or(0);
    anyhow::ensure!(device_channels > 0, "ALSA reported zero output channels");
    let period_frames = usize::try_from(hwp.get_period_size()?)
        .unwrap_or(1024)
        .max(64);

    #[cfg(feature = "resampler")]
    let mut resampler = if device_rate != format.rate() {
        tracing::warn!(
            backend = "alsa",
            input_rate = format.rate(),
            output_rate = device_rate,
            "Resampling audio"
        );
        let device_format =
            snapcast_proto::SampleFormat::new(device_rate, 32, device_channels as u16);
        #[cfg(feature = "adaptive-resampling")]
        {
            AdaptivePlaybackResampler::new(format, device_format, encoding, period_frames)?
        }
        #[cfg(not(feature = "adaptive-resampling"))]
        {
            PlaybackResampler::new(format, device_format, encoding)?
        }
    } else {
        None
    };
    #[cfg(all(feature = "resampler", feature = "adaptive-resampling"))]
    let mut drift_controller = resampler
        .as_ref()
        .map(|_| RatioPiController::new(period_frames as f64 * 2.0, 5));

    #[cfg(not(feature = "resampler"))]
    anyhow::ensure!(
        device_rate == format.rate(),
        "ALSA backend selected {} Hz output for {} Hz stream; enable `resampler` feature or choose a compatible ALSA device",
        device_rate,
        format.rate()
    );

    let mut output = vec![0.0f32; period_frames * device_channels];
    let mut output_i32 = Vec::new();
    let mut output_i16 = Vec::new();
    let mut pcm_buf: Vec<u8> = Vec::new();
    let rt_counters = Arc::new(RtAudioCounters::default());
    let decode_plan = output_decode_plan(format, encoding);
    let io = match output_format {
        AlsaPlaybackFormat::Float32 => AlsaIo::Float32(pcm.io_f32()?),
        AlsaPlaybackFormat::S32Le => AlsaIo::S32Le(pcm.io_i32()?),
        AlsaPlaybackFormat::S16Le => AlsaIo::S16Le(pcm.io_i16()?),
    };

    let (rt_reporter_running, rt_reporter_handle) =
        spawn_rt_counter_reporter(stop.clone(), Arc::clone(&rt_counters));
    let output_result = run_output(
        &stop,
        || {
            tracing::info!(
                backend = "alsa",
                device = %device_name,
                rate = device_rate,
                channels = device_channels,
                output_format = output_format.name(),
                "Audio playback started"
            );
            #[cfg(target_os = "linux")]
            crate::notify_status(&format!("Playing {device_rate} Hz/{device_channels} ch"));

            let timing_debug_enabled = tracing::enabled!(tracing::Level::DEBUG);
            let mut last_timing_debug_log = Instant::now();
            while matches!(stop.has_changed(), Ok(false)) {
                let should_log_timing =
                    timing_debug_enabled && last_timing_debug_log.elapsed() >= Duration::from_secs(1);
                let device_delay_frames = match pcm.delay() {
                    Ok(delay) => (delay.max(0) as i64).max(period_frames as i64),
                    Err(error) => {
                        tracing::debug!(
                            backend = "alsa",
                            error = %error,
                            fallback_frames = period_frames,
                            "Failed to query ALSA PCM delay; using period fallback"
                        );
                        period_frames as i64
                    }
                };
                #[cfg(all(feature = "resampler", feature = "adaptive-resampling"))]
                let resampler_delay_frames = resampler
                    .as_ref()
                    .map(|r| r.output_delay_frames() as i64)
                    .unwrap_or(0);
                #[cfg(not(all(feature = "resampler", feature = "adaptive-resampling")))]
                let resampler_delay_frames = 0i64;
                let total_delay_frames = device_delay_frames + resampler_delay_frames;
                let buffer_dac_usec = (total_delay_frames * 1_000_000) / i64::from(device_rate);
                if should_log_timing {
                    tracing::debug!(
                        backend = "alsa",
                        period_frames,
                        device_delay_frames,
                        resampler_delay_frames,
                        total_delay_frames,
                        buffer_dac_usec,
                        "ALSA buffer timing snapshot"
                    );
                    last_timing_debug_log = Instant::now();
                }
                let server_now = {
                    let tp = time_provider.lock().unwrap_or_else(|e| e.into_inner());
                    now_usec() + tp.diff_to_server_usec()
                };

                #[cfg(feature = "resampler")]
                if let Some(ref mut r) = resampler {
                    r.fill(&mut output, |pcm, frames, offset_usec| {
                        let mut stream_guard = stream.lock().unwrap_or_else(|e| e.into_inner());
                        if stream_guard.format() == format && stream_guard.encoding() == encoding {
                            if !stream_guard.get_player_chunk_or_silence(
                                server_now,
                                buffer_dac_usec + offset_usec,
                                pcm,
                                frames,
                            ) {
                                pcm.fill(0);
                            }
                        } else {
                            pcm.fill(0);
                        }
                    })?;
                } else {
                    let mut s = stream.lock().unwrap_or_else(|e| e.into_inner());
                    let current_format = s.format();
                    let current_encoding = s.encoding();
                    if current_format != format || current_encoding != encoding {
                        return Ok(());
                    }
                    let frame_size = usize::from(format.frame_size());
                    if frame_size == 0 {
                        output.fill(0.0);
                    } else {
                        pcm_buf.resize(period_frames * frame_size, 0);
                        s.get_player_chunk_or_silence(
                            server_now,
                            buffer_dac_usec,
                            &mut pcm_buf,
                            period_frames as u32,
                        );
                        drop(s);
                        write_samples_to_output_with_plan(&mut output, &pcm_buf, decode_plan);
                    }
                }
                #[cfg(not(feature = "resampler"))]
                {
                    let mut s = stream.lock().unwrap_or_else(|e| e.into_inner());
                    let current_format = s.format();
                    let current_encoding = s.encoding();
                    if current_format != format || current_encoding != encoding {
                        return Ok(());
                    }
                    let frame_size = usize::from(format.frame_size());
                    if frame_size == 0 {
                        output.fill(0.0);
                    } else {
                        pcm_buf.resize(period_frames * frame_size, 0);
                        s.get_player_chunk_or_silence(
                            server_now,
                            buffer_dac_usec,
                            &mut pcm_buf,
                            period_frames as u32,
                        );
                        drop(s);
                        write_samples_to_output_with_plan(&mut output, &pcm_buf, decode_plan);
                    }
                }

                apply_software_volume(&mut output, volume.gain());

                match &io {
                    AlsaIo::Float32(io) => {
                        write_alsa_frames(&pcm, io, &output, device_channels, &rt_counters)?;
                    }
                    AlsaIo::S32Le(io) => {
                        output_i32.resize(output.len(), 0);
                        convert_f32_to_i32_le(&output, &mut output_i32);
                        write_alsa_frames(&pcm, io, &output_i32, device_channels, &rt_counters)?;
                    }
                    AlsaIo::S16Le(io) => {
                        output_i16.resize(output.len(), 0);
                        convert_f32_to_i16_le(&output, &mut output_i16);
                        write_alsa_frames(&pcm, io, &output_i16, device_channels, &rt_counters)?;
                    }
                }
                #[cfg(all(feature = "resampler", feature = "adaptive-resampling"))]
                if let (Some(ref mut r), Some(ref mut ctl)) =
                    (resampler.as_mut(), drift_controller.as_mut())
                {
                    match pcm.delay() {
                        Ok(delay_frames) => {
                            if let Some(ratio) = ctl.update(delay_frames.max(0) as f64) {
                                match r.set_ratio_relative(ratio, true) {
                                    Ok(()) => tracing::debug!(
                                        backend = "alsa",
                                        delay_frames = delay_frames.max(0),
                                        ratio,
                                        "Adaptive ALSA resampling ratio updated"
                                    ),
                                    Err(error) => {
                                        tracing::debug!(
                                            backend = "alsa",
                                            error = %error,
                                            delay_frames = delay_frames.max(0),
                                            ratio,
                                            "Adaptive ALSA resampling ratio update failed"
                                        );
                                        rt_counters
                                            .alsa_ratio_errors
                                            .fetch_add(1, Ordering::Relaxed);
                                    }
                                }
                            }
                        }
                        Err(error) => tracing::debug!(
                            backend = "alsa",
                            error = %error,
                            "Failed to query ALSA PCM delay for adaptive ratio update"
                        ),
                    }
                }
            }
            Ok(())
        },
        || {},
        || {
            let s = stream.lock().unwrap_or_else(|e| e.into_inner());
            s.format() == format && s.encoding() == encoding
        },
    );
    rt_reporter_running.store(0, Ordering::Relaxed);
    let _ = rt_reporter_handle.join();
    output_result
}

#[cfg(all(target_os = "linux", feature = "alsa-backend"))]
enum AlsaIo<'a> {
    Float32(alsa::pcm::IO<'a, f32>),
    S32Le(alsa::pcm::IO<'a, i32>),
    S16Le(alsa::pcm::IO<'a, i16>),
}

#[cfg(any(test, all(target_os = "linux", feature = "alsa-backend")))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AlsaPlaybackFormat {
    Float32,
    S32Le,
    S16Le,
}

#[cfg(any(test, all(target_os = "linux", feature = "alsa-backend")))]
impl AlsaPlaybackFormat {
    const ORDERED_FALLBACKS: [Self; 3] = [Self::Float32, Self::S32Le, Self::S16Le];

    #[cfg(all(target_os = "linux", feature = "alsa-backend"))]
    fn alsa_format(self) -> alsa::pcm::Format {
        match self {
            Self::Float32 => alsa::pcm::Format::float(),
            Self::S32Le => alsa::pcm::Format::s32(),
            Self::S16Le => alsa::pcm::Format::s16(),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Float32 => "FLOAT_LE",
            Self::S32Le => "S32_LE",
            Self::S16Le => "S16_LE",
        }
    }
}

#[cfg(all(target_os = "linux", feature = "alsa-backend"))]
fn negotiate_alsa_output_format(
    hwp: &alsa::pcm::HwParams<'_>,
) -> anyhow::Result<AlsaPlaybackFormat> {
    for candidate in AlsaPlaybackFormat::ORDERED_FALLBACKS {
        if hwp.test_format(candidate.alsa_format()).is_ok() {
            hwp.set_format(candidate.alsa_format())?;
            if candidate != AlsaPlaybackFormat::Float32 {
                tracing::warn!(
                    backend = "alsa",
                    selected_format = candidate.name(),
                    "ALSA device does not support FLOAT_LE; using integer output format"
                );
            }
            return Ok(candidate);
        }
    }
    anyhow::bail!("no compatible ALSA output format (requires one of FLOAT_LE, S32_LE, S16_LE)")
}

#[cfg(all(target_os = "linux", feature = "alsa-backend"))]
fn write_alsa_frames<T: Copy>(
    pcm: &alsa::pcm::PCM,
    io: &alsa::pcm::IO<'_, T>,
    output: &[T],
    device_channels: usize,
    rt_counters: &RtAudioCounters,
) -> anyhow::Result<()> {
    let mut offset = 0usize;
    while offset < output.len() {
        match io.writei(&output[offset..]) {
            Ok(written_frames) => offset += written_frames * device_channels,
            Err(err) if matches!(err.errno(), libc::EPIPE | libc::ESTRPIPE) => {
                let remaining_samples = output.len().saturating_sub(offset);
                let attempted_frames = remaining_samples / device_channels.max(1);
                tracing::debug!(
                    backend = "alsa",
                    errno = err.errno(),
                    error = %err,
                    offset_samples = offset,
                    total_samples = output.len(),
                    attempted_frames,
                    device_channels,
                    "ALSA write interrupted by xrun/stream suspend; preparing device"
                );
                rt_counters.alsa_xruns.fetch_add(1, Ordering::Relaxed);
                pcm.prepare()?;
                break;
            }
            Err(err) => return Err(err.into()),
        }
    }
    Ok(())
}

#[cfg(any(test, all(target_os = "linux", feature = "alsa-backend")))]
#[inline]
fn convert_f32_to_i32_le(input: &[f32], output: &mut [i32]) {
    for (src, dst) in input.iter().zip(output.iter_mut()) {
        let clamped = src.clamp(-1.0, 1.0);
        *dst = if clamped <= -1.0 {
            i32::MIN
        } else {
            (clamped * i32::MAX as f32).round() as i32
        };
    }
}

#[cfg(any(test, all(target_os = "linux", feature = "alsa-backend")))]
#[inline]
fn convert_f32_to_i16_le(input: &[f32], output: &mut [i16]) {
    for (src, dst) in input.iter().zip(output.iter_mut()) {
        let clamped = src.clamp(-1.0, 1.0);
        *dst = if clamped <= -1.0 {
            i16::MIN
        } else {
            (clamped * i16::MAX as f32).round() as i16
        };
    }
}

fn run_output(
    stop: &watch::Receiver<()>,
    play: impl FnOnce() -> anyhow::Result<()>,
    started: impl FnOnce(),
    format_matches: impl Fn() -> bool,
) -> anyhow::Result<()> {
    if matches!(stop.has_changed(), Ok(false)) {
        play()?;
        started();
        while matches!(stop.has_changed(), Ok(false)) && format_matches() {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    Ok(())
}

#[cfg(all(feature = "resampler", not(feature = "adaptive-resampling")))]
struct PlaybackResampler {
    inner: snapcast_client::resampler::Resampler,
    input: snapcast_proto::SampleFormat,
    block: Vec<u8>,
    offset: usize,
    // Input not yet represented in output, in units of 1 / (input_rate * output_rate) seconds.
    pending_ticks: i64,
}

#[cfg(all(feature = "resampler", not(feature = "adaptive-resampling")))]
impl PlaybackResampler {
    fn new(
        input: snapcast_proto::SampleFormat,
        output: snapcast_proto::SampleFormat,
        encoding: SampleEncoding,
    ) -> anyhow::Result<Option<Self>> {
        anyhow::ensure!(
            input.channels() == output.channels(),
            "cannot play {} input channels on a {}-channel output without channel conversion",
            input.channels(),
            output.channels()
        );
        let frames = (input.rate() / 50).max(2) as usize;
        Ok(
            snapcast_client::resampler::Resampler::new_if_needed(input, output, encoding, frames)?
                .map(|inner| {
                    let block_len = inner.input_frames() * usize::from(input.frame_size());
                    Self {
                        inner,
                        input,
                        block: vec![0u8; block_len],
                        offset: block_len,
                        pending_ticks: 0,
                    }
                }),
        )
    }

    fn fill(
        &mut self,
        output: &mut [f32],
        mut read_input: impl FnMut(&mut [u8], u32, i64),
    ) -> anyhow::Result<()> {
        let channels = usize::from(self.input.channels());
        let in_rate = i64::from(self.input.rate());
        let out_rate = i64::from(self.inner.output_format().rate());
        let delay = self.inner.output_delay() as i64;
        let frames = self.inner.input_frames() as u32;
        let mut written = 0;
        while written < output.len() {
            if self.offset == self.block.len() {
                let output_ahead = (written / channels) as i64 + delay;
                let offset_ticks = output_ahead * in_rate + self.pending_ticks;
                let offset_usec = (i128::from(offset_ticks) * 1_000_000
                    / (i128::from(in_rate) * i128::from(out_rate)))
                    as i64;
                self.block
                    .resize(frames as usize * usize::from(self.input.frame_size()), 0);
                read_input(&mut self.block, frames, offset_usec);
                self.inner.process(&mut self.block)?;
                self.offset = 0;
                let produced = (self.block.len() / (channels * 4)) as i64;
                self.pending_ticks += i64::from(frames) * out_rate - produced * in_rate;
            }

            let available = (self.block.len() - self.offset) / 4;
            let count = available.min(output.len() - written);
            let end = self.offset + count * 4;
            for (dst, src) in output[written..written + count]
                .iter_mut()
                .zip(self.block[self.offset..end].as_chunks::<4>().0)
            {
                *dst = f32::from_le_bytes(*src);
            }
            self.offset = end;
            written += count;
        }
        Ok(())
    }
}

#[cfg(all(feature = "resampler", feature = "adaptive-resampling"))]
struct AdaptivePlaybackResampler {
    inner: snapcast_client::resampler::AdaptiveResampler,
    input: snapcast_proto::SampleFormat,
    output_rate: u32,
    block: Vec<u8>,
    offset: usize,
    // Input not yet represented in output, in units of 1 / (input_rate * output_rate) seconds.
    pending_ticks: i64,
}

#[cfg(all(feature = "resampler", feature = "adaptive-resampling"))]
impl AdaptivePlaybackResampler {
    fn new(
        input: snapcast_proto::SampleFormat,
        output: snapcast_proto::SampleFormat,
        encoding: SampleEncoding,
        output_frames: usize,
    ) -> anyhow::Result<Option<Self>> {
        Ok(
            snapcast_client::resampler::AdaptiveResampler::new_if_needed(
                input,
                output,
                encoding,
                output_frames,
            )?
            .map(|inner| {
                let block_len = inner.input_frames() * usize::from(input.frame_size());
                Self {
                    inner,
                    input,
                    output_rate: output.rate(),
                    block: vec![0u8; block_len],
                    offset: block_len,
                    pending_ticks: 0,
                }
            }),
        )
    }

    #[cfg(all(target_os = "linux", feature = "alsa-backend"))]
    fn output_delay_frames(&self) -> usize {
        self.inner.output_delay()
    }

    fn set_ratio_relative(&mut self, ratio: f64, ramp: bool) -> anyhow::Result<()> {
        self.inner.set_ratio_relative(ratio, ramp)
    }

    fn fill(
        &mut self,
        output: &mut [f32],
        mut read_input: impl FnMut(&mut [u8], u32, i64),
    ) -> anyhow::Result<()> {
        let channels = usize::from(self.input.channels());
        let in_rate = i64::from(self.input.rate());
        let out_rate = i64::from(self.output_rate);
        let delay = self.inner.output_delay() as i64;
        let mut written = 0;
        while written < output.len() {
            if self.offset == self.block.len() {
                let output_ahead = (written / channels) as i64 + delay;
                let offset_ticks = output_ahead * in_rate + self.pending_ticks;
                let offset_usec = (i128::from(offset_ticks) * 1_000_000
                    / (i128::from(in_rate) * i128::from(out_rate)))
                    as i64;
                let input_frames = self.inner.input_frames() as u32;
                self.block.resize(
                    input_frames as usize * usize::from(self.input.frame_size()),
                    0,
                );
                read_input(&mut self.block, input_frames, offset_usec);
                self.inner.process(&mut self.block)?;
                self.offset = 0;
                let produced = (self.block.len() / (channels * 4)) as i64;
                self.pending_ticks += i64::from(input_frames) * out_rate - produced * in_rate;
            }

            let available = (self.block.len() - self.offset) / 4;
            let count = available.min(output.len() - written);
            let end = self.offset + count * 4;
            for (dst, src) in output[written..written + count]
                .iter_mut()
                .zip(self.block[self.offset..end].as_chunks::<4>().0)
            {
                *dst = f32::from_le_bytes(*src);
            }
            self.offset = end;
            written += count;
        }
        Ok(())
    }
}

#[cfg(all(feature = "resampler", feature = "adaptive-resampling"))]
struct RatioPiController {
    target_delay_frames: f64,
    update_every: usize,
    counter: usize,
    integral: f64,
}

#[cfg(all(feature = "resampler", feature = "adaptive-resampling"))]
impl RatioPiController {
    const KP: f64 = 2.5e-6;
    const KI: f64 = 2.0e-7;
    const MAX_RELATIVE_DELTA: f64 = 100.0 / 1_000_000.0;
    const INTEGRAL_CLAMP: f64 = 20_000.0;
    const DEADBAND_FRAMES: f64 = 2.0;

    fn new(target_delay_frames: f64, update_every: usize) -> Self {
        Self {
            target_delay_frames,
            update_every: update_every.max(1),
            counter: 0,
            integral: 0.0,
        }
    }

    fn update(&mut self, measured_delay_frames: f64) -> Option<f64> {
        self.counter += 1;
        if self.counter < self.update_every {
            return None;
        }
        self.counter = 0;

        let mut error = self.target_delay_frames - measured_delay_frames;
        if error.abs() <= Self::DEADBAND_FRAMES {
            error = 0.0;
        }
        self.integral = (self.integral + error).clamp(-Self::INTEGRAL_CLAMP, Self::INTEGRAL_CLAMP);

        let correction = (Self::KP * error + Self::KI * self.integral)
            .clamp(-Self::MAX_RELATIVE_DELTA, Self::MAX_RELATIVE_DELTA);
        Some(1.0 + correction)
    }
}

#[inline]
fn apply_software_volume(output: &mut [f32], gain: f32) {
    let gain = gain.clamp(0.0, 1.0);
    if gain == 1.0 {
        return;
    }
    for sample in output.iter_mut() {
        *sample *= gain;
    }
}

#[cfg(test)]
fn write_samples_to_output(
    output: &mut [f32],
    samples: &[u8],
    format: snapcast_proto::SampleFormat,
    encoding: SampleEncoding,
) {
    let plan = output_decode_plan(format, encoding);
    write_samples_to_output_with_plan(output, samples, plan);
}

#[derive(Clone, Copy)]
enum OutputDecodePlan {
    Float32,
    Pcm16,
    Pcm24InLe32,
    Pcm32,
    Unsupported,
}

#[inline]
fn output_decode_plan(
    format: snapcast_proto::SampleFormat,
    encoding: SampleEncoding,
) -> OutputDecodePlan {
    match (encoding, format.bits()) {
        (SampleEncoding::Float32, 32) => OutputDecodePlan::Float32,
        (SampleEncoding::PcmInt, 16) => OutputDecodePlan::Pcm16,
        (SampleEncoding::PcmInt, 24) => OutputDecodePlan::Pcm24InLe32,
        (SampleEncoding::PcmInt, 32) => OutputDecodePlan::Pcm32,
        _ => OutputDecodePlan::Unsupported,
    }
}

fn write_samples_to_output_with_plan(output: &mut [f32], samples: &[u8], plan: OutputDecodePlan) {
    #[inline]
    fn normalize_signed(sample: i32, positive_max: i32) -> f32 {
        ((sample as f64) / (positive_max as f64)).clamp(-1.0, 1.0) as f32
    }

    let written = match plan {
        OutputDecodePlan::Float32 => {
            let mut written = 0usize;
            for (dst, chunk) in output.iter_mut().zip(samples.as_chunks::<4>().0.iter()) {
                *dst = f32::from_le_bytes(*chunk);
                written += 1;
            }
            written
        }
        OutputDecodePlan::Pcm16 => {
            let mut written = 0usize;
            for (dst, chunk) in output.iter_mut().zip(samples.as_chunks::<2>().0.iter()) {
                *dst = normalize_signed(
                    i16::from_le_bytes([chunk[0], chunk[1]]) as i32,
                    i16::MAX as i32,
                );
                written += 1;
            }
            written
        }
        OutputDecodePlan::Pcm24InLe32 => {
            let mut written = 0usize;
            for (dst, chunk) in output.iter_mut().zip(samples.as_chunks::<4>().0.iter()) {
                *dst = normalize_signed(
                    pcm24_from_padded_le_bytes(*chunk),
                    snapcast_proto::PCM_24BIT_MAX as i32,
                );
                written += 1;
            }
            written
        }
        OutputDecodePlan::Pcm32 => {
            let mut written = 0usize;
            for (dst, chunk) in output.iter_mut().zip(samples.as_chunks::<4>().0.iter()) {
                *dst = normalize_signed(i32::from_le_bytes(*chunk), i32::MAX);
                written += 1;
            }
            written
        }
        OutputDecodePlan::Unsupported => {
            output.fill(0.0);
            return;
        }
    };

    if written < output.len() {
        output[written..].fill(0.0);
    }
}

#[inline]
fn pcm24_from_padded_le_bytes(sample: [u8; 4]) -> i32 {
    let packed = i32::from_le_bytes([sample[0], sample[1], sample[2], 0]);
    (packed << 8) >> 8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn active_output_worker_exits_when_stopped() {
        use std::sync::atomic::{AtomicBool, Ordering};

        let (stop, receiver) = watch::channel(());
        let (started, output_started) = tokio::sync::oneshot::channel();
        let format_matches = Arc::new(AtomicBool::new(true));
        let worker_format = Arc::clone(&format_matches);
        let worker = tokio::task::spawn_blocking(move || {
            run_output(
                &receiver,
                || Ok(()),
                || {
                    let _ = started.send(());
                },
                || worker_format.load(Ordering::Relaxed),
            )
        });
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        let started = tokio::time::timeout_at(deadline, output_started).await;
        drop(stop);
        let stopped = tokio::time::timeout_at(deadline, worker).await;
        format_matches.store(false, Ordering::Relaxed);
        started.unwrap().unwrap();
        stopped
            .expect("audio worker should exit even though its format has not changed")
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn active_output_worker_exits_when_stop_signal_changes() {
        use std::sync::atomic::{AtomicBool, Ordering};

        let (stop, receiver) = watch::channel(());
        let (started, output_started) = tokio::sync::oneshot::channel();
        let format_matches = Arc::new(AtomicBool::new(true));
        let worker_format = Arc::clone(&format_matches);
        let worker = tokio::task::spawn_blocking(move || {
            run_output(
                &receiver,
                || Ok(()),
                || {
                    let _ = started.send(());
                },
                || worker_format.load(Ordering::Relaxed),
            )
        });
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        tokio::time::timeout_at(deadline, output_started)
            .await
            .expect("playback worker never reported started")
            .expect("start marker channel closed unexpectedly");

        stop.send(()).expect("failed to signal stop");
        let stopped = tokio::time::timeout_at(deadline, worker)
            .await
            .expect("audio worker should exit after stop signal change")
            .expect("worker task panicked");
        format_matches.store(false, Ordering::Relaxed);
        stopped.expect("audio worker returned an unexpected error");
    }

    #[test]
    fn failed_output_does_not_report_playback_started() {
        let (_stop, receiver) = watch::channel(());
        let error = run_output(
            &receiver,
            || anyhow::bail!("cannot start output"),
            || panic!("failed output must not report playback"),
            || false,
        )
        .unwrap_err();
        assert_eq!(error.to_string(), "cannot start output");
    }

    fn output_range(
        channels: u16,
        min_rate: u32,
        max_rate: u32,
        sample_format: cpal::SampleFormat,
    ) -> cpal::SupportedStreamConfigRange {
        cpal::SupportedStreamConfigRange::new(
            channels,
            min_rate,
            max_rate,
            cpal::SupportedBufferSize::Unknown,
            sample_format,
        )
    }

    #[test]
    fn output_selection_prefers_exact_f32_rate_with_matching_channels() {
        use cpal::SampleFormat::{F32, I16};

        let format = snapcast_proto::SampleFormat::new(48_000, 16, 2);
        let config = select_output_config(
            [
                output_range(2, 48_000, 48_000, I16),
                output_range(1, 48_000, 48_000, F32),
                output_range(2, 44_100, 44_100, F32),
                output_range(2, 44_100, 48_000, F32),
            ],
            format,
            true,
        )
        .unwrap();
        assert_eq!(
            (
                config.sample_format(),
                config.channels(),
                config.sample_rate()
            ),
            (F32, 2, 48_000)
        );
    }

    #[test]
    fn output_selection_only_changes_rate_when_resampling_is_allowed() {
        use cpal::SampleFormat::{F32, I16};

        let format = snapcast_proto::SampleFormat::new(48_000, 16, 2);
        let configs = [
            output_range(2, 48_000, 48_000, I16),
            output_range(1, 48_000, 48_000, F32),
            output_range(2, 96_000, 96_000, F32),
            output_range(2, 32_000, 44_100, F32),
        ];
        assert!(select_output_config(configs, format, false).is_none());
        assert!(select_output_config([configs[0], configs[1]], format, true).is_none());
        let config = select_output_config(configs, format, true).unwrap();
        assert_eq!(
            (
                config.sample_format(),
                config.channels(),
                config.sample_rate()
            ),
            (F32, 2, 44_100)
        );
    }

    #[test]
    fn apply_software_volume_scales_and_clamps() {
        let mut out = [0.5, -0.5];
        apply_software_volume(&mut out, 0.5);
        assert_eq!(out, [0.25, -0.25]);

        apply_software_volume(&mut out, 2.0);
        assert_eq!(out, [0.25, -0.25]);

        apply_software_volume(&mut out, -1.0);
        assert_eq!(out, [0.0, -0.0]);
    }

    #[test]
    fn prefers_s32_over_s16_when_float_is_unavailable() {
        let selected = AlsaPlaybackFormat::ORDERED_FALLBACKS
            .into_iter()
            .find(|f| matches!(f, AlsaPlaybackFormat::S32Le | AlsaPlaybackFormat::S16Le))
            .unwrap();
        assert_eq!(selected, AlsaPlaybackFormat::S32Le);
        assert_eq!(selected.name(), "S32_LE");
    }

    #[test]
    fn f32_to_i32_and_i16_conversion_clamps_extrema() {
        let input = [-1.5, -1.0, -0.5, 0.0, 0.5, 1.0, 1.5];

        let mut out_i32 = [0i32; 7];
        convert_f32_to_i32_le(&input, &mut out_i32);
        assert_eq!(
            out_i32,
            [
                i32::MIN,
                i32::MIN,
                -1_073_741_824,
                0,
                1_073_741_824,
                i32::MAX,
                i32::MAX
            ]
        );

        let mut out_i16 = [0i16; 7];
        convert_f32_to_i16_le(&input, &mut out_i16);
        assert_eq!(
            out_i16,
            [i16::MIN, i16::MIN, -16_384, 0, 16_384, i16::MAX, i16::MAX]
        );
    }

    #[test]
    fn write_float32_samples_to_output() {
        let fmt = snapcast_proto::SampleFormat::new(48_000, 32, 2);
        let input: Vec<u8> = [0.25f32, -0.5f32]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect();
        let mut out = [0.0; 2];
        write_samples_to_output(&mut out, &input, fmt, SampleEncoding::Float32);
        assert!((out[0] - 0.25).abs() < 1e-6);
        assert!((out[1] + 0.5).abs() < 1e-6);
    }

    #[test]
    fn write_pcm16_samples_to_output() {
        let fmt = snapcast_proto::SampleFormat::new(48_000, 16, 2);
        let input: Vec<u8> = [i16::MAX, i16::MIN]
            .into_iter()
            .flat_map(i16::to_le_bytes)
            .collect();
        let mut out = [0.0; 2];
        write_samples_to_output(&mut out, &input, fmt, SampleEncoding::PcmInt);
        assert!((out[0] - 1.0).abs() < 1e-6);
        assert!((out[1] + 1.0).abs() < 1e-6);
    }

    #[test]
    fn short_input_zero_fills_remaining_output() {
        let fmt = snapcast_proto::SampleFormat::new(48_000, 16, 2);
        let input: Vec<u8> = [i16::MAX].into_iter().flat_map(i16::to_le_bytes).collect();
        let mut out = [0.25, 0.5];
        write_samples_to_output(&mut out, &input, fmt, SampleEncoding::PcmInt);
        assert_eq!(out, [1.0, 0.0]);
    }

    #[test]
    fn pcm_integer_extrema_are_clamped_to_unit_range() {
        let mut out = [0.0; 2];

        let fmt16 = snapcast_proto::SampleFormat::new(48_000, 16, 2);
        let input16: Vec<u8> = [i16::MIN, i16::MAX]
            .into_iter()
            .flat_map(i16::to_le_bytes)
            .collect();
        write_samples_to_output(&mut out, &input16, fmt16, SampleEncoding::PcmInt);
        assert_eq!(out, [-1.0, 1.0]);

        let fmt24 = snapcast_proto::SampleFormat::new(48_000, 24, 2);
        let input24: Vec<u8> = [-8_388_608_i32, 8_388_607_i32]
            .into_iter()
            .flat_map(i32::to_le_bytes)
            .collect();
        write_samples_to_output(&mut out, &input24, fmt24, SampleEncoding::PcmInt);
        assert_eq!(out, [-1.0, 1.0]);

        let fmt32 = snapcast_proto::SampleFormat::new(48_000, 32, 2);
        let input32: Vec<u8> = [i32::MIN, i32::MAX]
            .into_iter()
            .flat_map(i32::to_le_bytes)
            .collect();
        write_samples_to_output(&mut out, &input32, fmt32, SampleEncoding::PcmInt);
        assert_eq!(out, [-1.0, 1.0]);
    }

    #[test]
    fn pcm24_conversion_ignores_noisy_padded_byte() {
        let fmt24 = snapcast_proto::SampleFormat::new(48_000, 24, 2);
        let clean: Vec<u8> = vec![
            0x11, 0x22, 0x33, 0x00, // sample 1
            0xAA, 0xBB, 0xCC, 0x00, // sample 2
        ];
        let noisy: Vec<u8> = vec![
            0x11, 0x22, 0x33, 0x7F, // noisy pad
            0xAA, 0xBB, 0xCC, 0x80, // noisy pad
        ];

        let mut out_clean = [0.0; 2];
        let mut out_noisy = [0.0; 2];
        write_samples_to_output(&mut out_clean, &clean, fmt24, SampleEncoding::PcmInt);
        write_samples_to_output(&mut out_noisy, &noisy, fmt24, SampleEncoding::PcmInt);
        assert_eq!(out_clean, out_noisy);
    }

    #[test]
    fn parse_soundcard_selector_supports_default_index_and_name() {
        assert_eq!(
            parse_soundcard_selector("default").unwrap(),
            SoundcardSelector::Default
        );
        assert_eq!(
            parse_soundcard_selector("2").unwrap(),
            SoundcardSelector::Index(2)
        );
        assert_eq!(
            parse_soundcard_selector("USB DAC").unwrap(),
            SoundcardSelector::Name("USB DAC")
        );
    }

    #[test]
    fn parse_soundcard_selector_rejects_invalid_values() {
        let err = parse_soundcard_selector("").unwrap_err().to_string();
        assert!(err.contains("non-empty"));
        let err = parse_soundcard_selector("-1").unwrap_err().to_string();
        assert!(err.contains(">= 0"));
    }

    #[test]
    fn soundcard_index_out_of_range_error_shape() {
        let err = select_device_by_index(["d0", "d1"], 4)
            .unwrap_err()
            .to_string();
        assert_eq!(err, "no output device at index 4");
    }

    #[test]
    fn unsupported_pcm_bit_depth_outputs_silence() {
        let fmt = snapcast_proto::SampleFormat::new(48_000, 20, 2);
        let input = vec![0xFF; 8];
        let mut out = [0.1, -0.2];
        write_samples_to_output(&mut out, &input, fmt, SampleEncoding::PcmInt);
        assert_eq!(out, [0.0, 0.0]);
    }

    #[test]
    fn unknown_backend_is_rejected() {
        let (_tx, stop) = watch::channel(());
        let stream = Arc::new(Mutex::new(Stream::new(
            snapcast_proto::SampleFormat::default(),
        )));
        let tp = Arc::new(Mutex::new(TimeProvider::new()));
        let volume = VolumeState::new();
        let err = run_backend(
            stream,
            tp,
            snapcast_proto::SampleFormat::new(48_000, 16, 2),
            SampleEncoding::PcmInt,
            volume,
            "bogus",
            "default",
            stop,
        )
        .unwrap_err();
        assert!(err.to_string().contains("unsupported player backend"));
    }

    #[cfg(not(all(target_os = "linux", feature = "alsa-backend")))]
    #[test]
    fn alsa_backend_requires_feature_and_linux() {
        let (_tx, stop) = watch::channel(());
        let stream = Arc::new(Mutex::new(Stream::new(
            snapcast_proto::SampleFormat::default(),
        )));
        let tp = Arc::new(Mutex::new(TimeProvider::new()));
        let volume = VolumeState::new();
        let err = run_backend(
            stream,
            tp,
            snapcast_proto::SampleFormat::new(48_000, 16, 2),
            SampleEncoding::PcmInt,
            volume,
            "alsa",
            "default",
            stop,
        )
        .unwrap_err();
        assert!(err.to_string().contains("ALSA backend is unavailable"));
    }

    #[cfg(all(feature = "resampler", not(feature = "adaptive-resampling")))]
    #[test]
    fn playback_resampler_rejects_channel_mismatch_even_at_same_rate() {
        let input = snapcast_proto::SampleFormat::new(44_100, 16, 1);
        for rate in [44_100, 48_000] {
            let output = snapcast_proto::SampleFormat::new(rate, 32, 2);
            let err = PlaybackResampler::new(input, output, SampleEncoding::PcmInt)
                .err()
                .expect("channel mismatch must be rejected");
            assert!(err.to_string().contains("without channel conversion"));
        }
    }

    #[cfg(all(feature = "resampler", feature = "adaptive-resampling"))]
    #[test]
    fn pi_controller_deadband_and_clamp_behavior() {
        let mut ctl = RatioPiController::new(100.0, 1);
        let ratio = ctl.update(101.0).unwrap();
        assert_eq!(ratio, 1.0);

        let mut ctl = RatioPiController::new(100.0, 1);
        let ratio = ctl.update(-10_000.0).unwrap();
        assert_eq!(ratio, 1.0 + RatioPiController::MAX_RELATIVE_DELTA);
    }

    #[cfg(all(feature = "resampler", not(feature = "adaptive-resampling")))]
    #[test]
    fn variable_callbacks_preserve_ordered_resampler_output() {
        use snapcast_client::resampler::Resampler;
        use snapcast_proto::SampleFormat;

        let input = SampleFormat::new(44_100, 32, 2);
        let output = SampleFormat::new(48_000, 32, 2);
        let mut player = PlaybackResampler::new(input, output, SampleEncoding::Float32)
            .unwrap()
            .unwrap();
        let mut reference = Resampler::new_if_needed(input, output, SampleEncoding::Float32, 882)
            .unwrap()
            .unwrap();
        let source: Vec<u8> = (0..2_646)
            .flat_map(|i| [(i as f32 * 0.03).sin(), -(i as f32 * 0.07).cos()])
            .flat_map(f32::to_le_bytes)
            .collect();
        let expected: Vec<f32> = source
            .as_chunks::<{ 882 * 8 }>()
            .0
            .iter()
            .flat_map(|chunk| {
                let mut block = chunk.to_vec();
                reference.process(&mut block).unwrap();
                block
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .copied()
                    .map(f32::from_le_bytes)
                    .collect::<Vec<_>>()
            })
            .collect();
        assert_eq!(expected.len(), 2_880 * 2);

        let mut cursor = 0;
        let mut actual = Vec::new();
        for frames in [128, 511, 73, 1_024, 1_144] {
            let mut callback = vec![f32::NAN; frames * 2];
            player
                .fill(&mut callback, |pcm, _, _| {
                    let end = cursor + pcm.len();
                    pcm.copy_from_slice(&source[cursor..end]);
                    cursor = end;
                })
                .unwrap();
            actual.extend(callback);
        }
        assert_eq!(cursor, source.len());
        assert_eq!(actual, expected);
    }
}
