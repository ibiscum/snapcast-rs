//! Volume mixer — software (PCM scaling) or hardware (ALSA control).

use std::sync::Arc;
#[cfg(target_os = "linux")]
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

/// Shared volume state for the software mixer.
pub struct VolumeState {
    pub percent: AtomicU8,
    pub muted: AtomicBool,
}

impl VolumeState {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            percent: AtomicU8::new(100),
            muted: AtomicBool::new(false),
        })
    }

    /// Get the linear gain factor (0.0–1.0).
    pub fn gain(&self) -> f32 {
        if self.muted.load(Ordering::Relaxed) {
            0.0
        } else {
            (self.percent.load(Ordering::Relaxed).min(100) as f32) / 100.0
        }
    }
}

/// Mixer backend.
pub enum Mixer {
    /// PCM amplitude scaling (default).
    Software(Arc<VolumeState>),
    /// ALSA hardware mixer control (Linux only).
    #[cfg(target_os = "linux")]
    Hardware {
        control: String,
        index: u32,
        backend: HardwareBackend,
    },
    /// No volume control.
    None,
}

impl Mixer {
    /// Parse from CLI string: `software`, `hardware[:control]`, `script`, `none`.
    pub fn from_str(raw: &str) -> (Self, Arc<VolumeState>) {
        let volume = VolumeState::new();
        let raw = raw.trim();
        #[allow(unused_variables)]
        let (mode, param) = raw.split_once(':').unwrap_or((raw, ""));
        let mode = mode.trim();
        let param = param.trim();
        let mixer = match () {
            _ if mode.is_empty() || mode.eq_ignore_ascii_case("software") => {
                Mixer::Software(volume.clone())
            }
            #[cfg(target_os = "linux")]
            _ if mode.eq_ignore_ascii_case("hardware") => {
                hardware_or_software(param, &volume, alsa_playback_controls())
            }
            #[cfg(not(target_os = "linux"))]
            _ if mode.eq_ignore_ascii_case("hardware") => {
                tracing::warn!("Hardware mixer not supported on this platform, using software");
                Mixer::Software(volume.clone())
            }
            _ if mode.eq_ignore_ascii_case("script") => {
                tracing::warn!(
                    "Script mixer mode is not implemented in snapclient-rs, using software"
                );
                Mixer::Software(volume.clone())
            }
            _ if mode.eq_ignore_ascii_case("none") => Mixer::None,
            _ => {
                tracing::warn!(mode, "Unknown mixer mode, using software");
                Mixer::Software(volume.clone())
            }
        };
        (mixer, volume)
    }

    /// Apply a volume change from the server.
    pub fn set_volume(&self, percent: u8, muted: bool) {
        let percent = percent.min(100);
        match self {
            Mixer::Software(vol) => {
                vol.percent.store(percent, Ordering::Relaxed);
                vol.muted.store(muted, Ordering::Relaxed);
            }
            #[cfg(target_os = "linux")]
            Mixer::Hardware {
                control,
                index,
                backend,
            } => {
                set_alsa_volume(control, *index, backend, percent, muted);
            }
            Mixer::None => {}
        }
    }
}

#[cfg(target_os = "linux")]
pub(crate) struct HardwareBackend {
    state: Mutex<Option<HardwareState>>,
    applied: AtomicBool,
    last_percent: AtomicU8,
    last_muted: AtomicBool,
}

#[cfg(target_os = "linux")]
struct HardwareState {
    mixer: alsa::mixer::Mixer,
    min: i64,
    max: i64,
    has_playback_switch: bool,
}

#[cfg(target_os = "linux")]
impl HardwareBackend {
    fn new() -> Self {
        Self {
            state: Mutex::new(None),
            applied: AtomicBool::new(false),
            last_percent: AtomicU8::new(0),
            last_muted: AtomicBool::new(false),
        }
    }

    fn ensure_state<'a>(
        &'a self,
        control: &str,
        index: u32,
    ) -> anyhow::Result<std::sync::MutexGuard<'a, Option<HardwareState>>> {
        use alsa::mixer::{Mixer, SelemId};
        let mut state = self
            .state
            .lock()
            .map_err(|_| anyhow::anyhow!("ALSA hardware state mutex poisoned"))?;
        if state.is_none() {
            let mixer = Mixer::new("default", false)?;
            let selem_id = SelemId::new(control, index);
            let selem = mixer
                .find_selem(&selem_id)
                .ok_or_else(|| anyhow::anyhow!("ALSA control '{control}' not found"))?;
            anyhow::ensure!(
                selem.has_playback_volume(),
                "ALSA control '{control}' does not have playback volume"
            );
            let (min, max) = selem.get_playback_volume_range();
            let has_playback_switch = selem.has_playback_switch();
            *state = Some(HardwareState {
                mixer,
                min,
                max,
                has_playback_switch,
            });
        }
        Ok(state)
    }

    fn update_last_applied(&self, percent: u8, muted: bool) {
        self.last_percent.store(percent, Ordering::Relaxed);
        self.last_muted.store(muted, Ordering::Relaxed);
        self.applied.store(true, Ordering::Relaxed);
    }

    fn is_unchanged(&self, percent: u8, muted: bool) -> bool {
        self.applied.load(Ordering::Relaxed)
            && self.last_percent.load(Ordering::Relaxed) == percent
            && self.last_muted.load(Ordering::Relaxed) == muted
    }
}

#[cfg(target_os = "linux")]
fn set_alsa_volume(control: &str, index: u32, backend: &HardwareBackend, percent: u8, muted: bool) {
    if backend.is_unchanged(percent, muted) {
        tracing::trace!(
            control,
            index,
            percent,
            muted,
            "Skipping unchanged hardware volume"
        );
        return;
    }
    let vol = if muted { 0 } else { percent };
    if let Err(e) = set_alsa_volume_inner(control, index, backend, vol) {
        tracing::warn!(control, index, error = %e, "Failed to set ALSA volume");
    } else {
        backend.update_last_applied(percent, muted);
        tracing::debug!(control, percent, muted, "Hardware volume set");
    }
}

#[cfg(target_os = "linux")]
fn set_alsa_volume_inner(
    control: &str,
    index: u32,
    backend: &HardwareBackend,
    percent: u8,
) -> anyhow::Result<()> {
    use alsa::mixer::SelemId;
    let state = backend.ensure_state(control, index)?;
    let state = state
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("ALSA hardware state missing after initialization"))?;
    let selem_id = SelemId::new(control, index);
    let selem = state
        .mixer
        .find_selem(&selem_id)
        .ok_or_else(|| anyhow::anyhow!("ALSA control '{control}' not found"))?;
    // Perceptual volume curve (cubic) — approximates perceived loudness.
    let curved = perceptual_volume_curve(percent);
    let vol = state.min + ((state.max - state.min) as f64 * curved) as i64;
    selem.set_playback_volume_all(vol)?;
    if state.has_playback_switch {
        selem.set_playback_switch_all(if percent == 0 { 0 } else { 1 })?;
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn perceptual_volume_curve(percent: u8) -> f64 {
    let normalized = f64::from(percent.min(100)) / 100.0;
    normalized * normalized * normalized
}

#[cfg(target_os = "linux")]
fn alsa_playback_controls() -> anyhow::Result<Vec<(String, u32)>> {
    use alsa::mixer::{Mixer, Selem};
    let mixer = Mixer::new("default", false)?;
    Ok(mixer
        .iter()
        .filter_map(|elem| {
            let selem = Selem::new(elem)?;
            if !selem.has_playback_volume() {
                return None;
            }
            let id = selem.get_id();
            Some((id.get_name().ok()?.to_string(), id.get_index()))
        })
        .collect())
}

#[cfg(target_os = "linux")]
fn hardware_or_software(
    requested: &str,
    volume: &Arc<VolumeState>,
    controls: anyhow::Result<Vec<(String, u32)>>,
) -> Mixer {
    const PREFERRED: [&str; 5] = ["Master", "Speaker", "Digital", "PCM", "Headphone"];
    match controls {
        Ok(controls) => {
            let selected = if requested.is_empty() {
                controls.iter().min_by_key(|(name, index)| {
                    PREFERRED
                        .iter()
                        .position(|preferred| name.eq_ignore_ascii_case(preferred))
                        .map_or((PREFERRED.len(), 0), |rank| (rank, *index))
                })
            } else {
                controls
                    .iter()
                    .filter(|(name, _)| name.eq_ignore_ascii_case(requested))
                    .min_by_key(|(_, index)| *index)
            };
            if let Some((control, index)) = selected {
                tracing::info!(control, index, "Hardware mixer initialized");
                return Mixer::Hardware {
                    control: control.clone(),
                    index: *index,
                    backend: HardwareBackend::new(),
                };
            }
            tracing::warn!(requested, available = ?controls, "No matching ALSA playback volume control, using software");
        }
        Err(error) => tracing::warn!(%error, "Could not open ALSA mixer, using software"),
    }
    Mixer::Software(Arc::clone(volume))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn hardware_selection_preserves_the_selected_alsa_index() {
        let volume = VolumeState::new();
        let controls = || {
            Ok(vec![
                ("PCM".into(), 0),
                ("speaker".into(), 0),
                ("Master".into(), 2),
                ("Master".into(), 1),
            ])
        };
        let mixer = hardware_or_software("", &volume, controls());
        assert!(matches!(mixer, Mixer::Hardware { control, index: 1, .. } if control == "Master"));
        let mixer = hardware_or_software("pCm", &volume, controls());
        assert!(matches!(mixer, Mixer::Hardware { control, index: 0, .. } if control == "PCM"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn hardware_selection_prefers_documented_default_order_case_insensitively() {
        let volume = VolumeState::new();
        let controls = Ok(vec![
            ("digital".into(), 0),
            ("speaker".into(), 0),
            ("pcm".into(), 0),
        ]);
        let mixer = hardware_or_software("", &volume, controls);
        assert!(matches!(mixer, Mixer::Hardware { control, index: 0, .. } if control == "speaker"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn hardware_selection_keeps_digital_in_fallback_candidates() {
        let volume = VolumeState::new();
        let controls = Ok(vec![("digital".into(), 0), ("pcm".into(), 0)]);
        let mixer = hardware_or_software("", &volume, controls);
        assert!(matches!(mixer, Mixer::Hardware { control, index: 0, .. } if control == "digital"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn unusable_hardware_mixer_still_applies_server_volume_in_software() {
        for (requested, controls) in [
            ("", Ok(vec![])),
            ("Master", Ok(vec![("PCM".into(), 0)])),
            ("", Err(anyhow::anyhow!("mixer unavailable"))),
        ] {
            let volume = VolumeState::new();
            let mixer = hardware_or_software(requested, &volume, controls);
            mixer.set_volume(50, false);
            assert_eq!(volume.gain(), 0.5);
            mixer.set_volume(50, true);
            assert_eq!(volume.gain(), 0.0);
        }
    }

    // ---- VolumeState ----

    #[test]
    fn volume_state_new_defaults() {
        let vol = VolumeState::new();
        assert_eq!(vol.percent.load(Ordering::Relaxed), 100);
        assert!(!vol.muted.load(Ordering::Relaxed));
    }

    #[test]
    fn gain_default_is_unity() {
        let vol = VolumeState::new();
        assert_eq!(vol.gain(), 1.0);
    }

    #[test]
    fn gain_scales_linearly_with_percent() {
        let vol = VolumeState::new();
        vol.percent.store(50, Ordering::Relaxed);
        assert_eq!(vol.gain(), 0.5);

        vol.percent.store(25, Ordering::Relaxed);
        assert_eq!(vol.gain(), 0.25);

        vol.percent.store(0, Ordering::Relaxed);
        assert_eq!(vol.gain(), 0.0);
    }

    #[test]
    fn gain_full_scale_at_100() {
        let vol = VolumeState::new();
        vol.percent.store(100, Ordering::Relaxed);
        assert_eq!(vol.gain(), 1.0);
    }

    #[test]
    fn gain_muted_is_zero_regardless_of_percent() {
        let vol = VolumeState::new();
        // A non-zero percent that would otherwise produce audible gain.
        vol.percent.store(80, Ordering::Relaxed);
        vol.muted.store(true, Ordering::Relaxed);
        assert_eq!(vol.gain(), 0.0);

        // Un-muting restores the underlying percent-derived gain.
        vol.muted.store(false, Ordering::Relaxed);
        assert_eq!(vol.gain(), 0.8);
    }

    #[test]
    fn gain_matches_percent_over_full_range() {
        let vol = VolumeState::new();
        for p in 0u8..=100 {
            vol.percent.store(p, Ordering::Relaxed);
            let expected = p as f32 / 100.0;
            assert!(
                (vol.gain() - expected).abs() < f32::EPSILON,
                "percent {p} -> gain {} != {expected}",
                vol.gain()
            );
        }
    }

    // ---- Mixer::from_str parsing ----

    #[test]
    fn from_str_software_selects_software_backend() {
        let (mixer, _vol) = Mixer::from_str("software");
        assert!(matches!(mixer, Mixer::Software(_)));
    }

    #[test]
    fn from_str_empty_defaults_to_software() {
        let (mixer, _vol) = Mixer::from_str("");
        assert!(matches!(mixer, Mixer::Software(_)));
    }

    #[test]
    fn from_str_none_selects_no_control() {
        let (mixer, _vol) = Mixer::from_str("none");
        assert!(matches!(mixer, Mixer::None));
    }

    #[test]
    fn from_str_unknown_mode_falls_back_to_software() {
        let (mixer, _vol) = Mixer::from_str("bogus");
        assert!(matches!(mixer, Mixer::Software(_)));
    }

    #[test]
    fn from_str_splits_on_colon_and_ignores_param_for_software() {
        // `split_once(':')` means the mode is only the part before the colon;
        // "software:whatever" is still the software backend.
        let (mixer, _vol) = Mixer::from_str("software:ignored");
        assert!(matches!(mixer, Mixer::Software(_)));
    }

    #[test]
    fn from_str_none_with_colon_param_is_still_none() {
        let (mixer, _vol) = Mixer::from_str("none:whatever");
        assert!(matches!(mixer, Mixer::None));
    }

    #[test]
    fn from_str_script_falls_back_to_software() {
        let (mixer, _vol) = Mixer::from_str("script:anything");
        assert!(matches!(mixer, Mixer::Software(_)));
    }

    #[test]
    fn from_str_trims_whitespace_around_mode_and_parameter() {
        let (software, _vol) = Mixer::from_str(" software : ignored ");
        assert!(matches!(software, Mixer::Software(_)));

        let (none, _vol) = Mixer::from_str(" none : ignored ");
        assert!(matches!(none, Mixer::None));
    }

    #[test]
    fn from_str_treats_mode_names_case_insensitively() {
        let (software, _vol) = Mixer::from_str("SoFtWaRe");
        assert!(matches!(software, Mixer::Software(_)));

        let (none, _vol) = Mixer::from_str("NoNe");
        assert!(matches!(none, Mixer::None));

        let (script, _vol) = Mixer::from_str("ScRiPt:anything");
        assert!(matches!(script, Mixer::Software(_)));
    }

    // On non-Linux targets the ALSA backend is compiled out, so "hardware"
    // deterministically falls back to the software mixer (no hardware probe).
    #[test]
    #[cfg(not(target_os = "linux"))]
    fn from_str_hardware_falls_back_to_software_off_linux() {
        let (mixer, _vol) = Mixer::from_str("hardware");
        assert!(matches!(mixer, Mixer::Software(_)));

        // A named control is likewise ignored off-Linux.
        let (mixer2, _vol2) = Mixer::from_str("hardware:Master");
        assert!(matches!(mixer2, Mixer::Software(_)));
    }

    // ---- from_str returned VolumeState handle ----

    #[test]
    fn from_str_returns_default_volume_handle() {
        let (_mixer, vol) = Mixer::from_str("software");
        assert_eq!(vol.percent.load(Ordering::Relaxed), 100);
        assert!(!vol.muted.load(Ordering::Relaxed));
    }

    #[test]
    fn from_str_software_handle_is_shared_with_backend() {
        // The returned handle must alias the Arc stored inside the Software
        // variant, otherwise set_volume() would update invisible state.
        let (mixer, vol) = Mixer::from_str("software");
        match &mixer {
            Mixer::Software(inner) => {
                assert!(
                    Arc::ptr_eq(inner, &vol),
                    "returned handle must be the backend's Arc"
                );
            }
            _ => panic!("expected software backend"),
        }
    }

    // ---- Mixer::set_volume dispatch ----

    #[test]
    fn set_volume_software_updates_shared_state() {
        let (mixer, vol) = Mixer::from_str("software");
        mixer.set_volume(75, false);
        assert_eq!(vol.percent.load(Ordering::Relaxed), 75);
        assert!(!vol.muted.load(Ordering::Relaxed));

        // Observed through gain(): 75% unmuted -> 0.75.
        assert_eq!(vol.gain(), 0.75);
    }

    #[test]
    fn set_volume_software_applies_mute() {
        let (mixer, vol) = Mixer::from_str("software");
        mixer.set_volume(60, true);
        assert_eq!(vol.percent.load(Ordering::Relaxed), 60);
        assert!(vol.muted.load(Ordering::Relaxed));
        // Muted overrides percent in the gain calculation.
        assert_eq!(vol.gain(), 0.0);
    }

    #[test]
    fn set_volume_software_boundary_values() {
        let (mixer, vol) = Mixer::from_str("software");

        mixer.set_volume(0, false);
        assert_eq!(vol.percent.load(Ordering::Relaxed), 0);
        assert_eq!(vol.gain(), 0.0);

        mixer.set_volume(100, false);
        assert_eq!(vol.percent.load(Ordering::Relaxed), 100);
        assert_eq!(vol.gain(), 1.0);
    }

    #[test]
    fn set_volume_software_last_write_wins() {
        let (mixer, vol) = Mixer::from_str("software");
        mixer.set_volume(30, true);
        mixer.set_volume(90, false);
        assert_eq!(vol.percent.load(Ordering::Relaxed), 90);
        assert!(!vol.muted.load(Ordering::Relaxed));
        assert_eq!(vol.gain(), 0.9);
    }

    #[test]
    fn set_volume_none_is_a_noop_on_returned_handle() {
        // For the `none` backend the returned handle is a fresh default state
        // that set_volume never touches.
        let (mixer, vol) = Mixer::from_str("none");
        mixer.set_volume(10, true);
        assert_eq!(vol.percent.load(Ordering::Relaxed), 100);
        assert!(!vol.muted.load(Ordering::Relaxed));
        assert_eq!(vol.gain(), 1.0);
    }

    #[test]
    fn set_volume_software_clamps_out_of_range_percent() {
        let (mixer, vol) = Mixer::from_str("software");
        mixer.set_volume(255, false);
        assert_eq!(vol.percent.load(Ordering::Relaxed), 100);
        assert_eq!(vol.gain(), 1.0);
    }

    #[test]
    fn gain_clamps_stored_percent_to_unity() {
        let vol = VolumeState::new();
        vol.percent.store(255, Ordering::Relaxed);
        assert_eq!(vol.gain(), 1.0);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn perceptual_volume_curve_is_cubic_and_bounded() {
        assert_eq!(perceptual_volume_curve(0), 0.0);
        assert_eq!(perceptual_volume_curve(100), 1.0);
        // 50% cubed => 0.125
        assert!((perceptual_volume_curve(50) - 0.125).abs() < f64::EPSILON);
        // Defensive clamp for out-of-range input.
        assert_eq!(perceptual_volume_curve(255), 1.0);
    }
}
