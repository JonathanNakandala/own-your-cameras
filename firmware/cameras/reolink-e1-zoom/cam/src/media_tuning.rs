//! Latest-wins hand-off between the settings owner (the `mqtt-hardware` thread) and the media thread,
//! which alone may call HDAL. The owner posts requests; the media loop takes at most one merged request
//! per iteration and reports what actually runs. Snapshot requests (ONVIF, Home Assistant) wait here too:
//! the media loop serves everyone waiting with one hardware JPEG.

use std::sync::Mutex;

use crate::pipeline::{MainStream, MediaTuning, Tuned, Tuner};
use hdal::audio::Tuning;

#[derive(Debug, Default)]
struct State {
    initial: MediaTuning,
    pending: MediaTuning,
    audio: Option<Tuning>,
    main: Option<MainStream>,
    /// Refusals not yet seen by the owner.
    refusals: Vec<String>,
    restarts: Vec<u64>,
    /// Bumped on every report, so the owner republishes states the moment something was applied.
    reports: u64,
    /// The markers of the trials this start runs (or holds back: `true`), 3D noise reduction and HDR, until proven.
    trials: Vec<(crate::denoise::Trial, bool)>,
    /// A new graph streams and the ISP's owner has not applied the picture settings to it yet.
    rebuilt: bool,
    /// A live change of direct capture the media thread has not taken yet.
    direct: Option<bool>,
    /// Raised by the main hub when a viewer subscribes (see `Hub::on_subscribe_wants_key`).
    key_wanted: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

#[derive(Debug, Default)]
pub struct Handoff(
    Mutex<State>,
    Mutex<std::collections::VecDeque<f32>>,
    camera_onvif::snapshot::Waiters,
);

/// Microphone levels kept for homing by ear: about 2 s at one level per 21 ms capture frame.
const LEVELS_KEPT: usize = 100;

/// [`crate::ptz::Listener`] over the media thread's microphone levels.
pub struct Ears(std::sync::Arc<Handoff>);

impl crate::ptz::Listener for Ears {
    fn heard(&mut self) -> Result<Vec<f32>, String> {
        Ok(self.0.levels().drain(..).collect())
    }
}

impl Handoff {
    /// `initial` is what the graph is built with (the persisted settings).
    pub fn new(initial: MediaTuning) -> Self {
        Self(
            Mutex::new(State {
                initial,
                ..State::default()
            }),
            Mutex::new(std::collections::VecDeque::with_capacity(LEVELS_KEPT)),
            camera_onvif::snapshot::Waiters::default(),
        )
    }

    /// One JPEG from the media thread, or an error once `deadline` passes. Callers waiting at the same
    /// time share one picture.
    pub fn snapshot(&self, deadline: std::time::Instant) -> Result<Vec<u8>, String> {
        self.2.wait(deadline)
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn levels(&self) -> std::sync::MutexGuard<'_, std::collections::VecDeque<f32>> {
        self.1.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// What homing by ear listens to.
    pub fn ears(self: &std::sync::Arc<Self>) -> Ears {
        Ears(std::sync::Arc::clone(self))
    }

    /// The flag the main stream's hub raises for every new viewer; the media loop answers it with a key frame.
    pub fn key_request(&self) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
        std::sync::Arc::clone(&self.state().key_wanted)
    }

    /// This start builds the graph with 3D noise reduction; `trial` is cleared once it proves healthy.
    pub fn arm_denoise(&self, trial: crate::denoise::Trial) {
        let mut s = self.state();
        s.initial.denoise = Some(true);
        s.trials.push((trial, false));
    }

    /// A trial that changes nothing in what the graph is asked for (direct capture): cleared once the stream proves
    /// healthy or, when this start holds the feature back (`held`), lets the next one try again.
    pub fn arm_trial(&self, trial: crate::denoise::Trial, held: bool) {
        self.state().trials.push((trial, held));
    }

    /// This start builds the two-frame HDR graph; `trial` is cleared once it proves healthy. Without 3D noise
    /// reduction unless [`Handoff::arm_denoise`] follows.
    pub fn arm_hdr(&self, trial: crate::denoise::Trial) {
        let mut s = self.state();
        s.initial.hdr = Some(true);
        s.initial.denoise = Some(false);
        s.trials.push((trial, false));
    }

    /// This start holds HDR back after failed trials; once the graph without it has proven healthy the next start
    /// tries again.
    pub fn arm_held_hdr(&self, trial: crate::denoise::Trial) {
        let mut s = self.state();
        s.initial.hdr = Some(false);
        s.trials.push((trial, true));
    }

    /// Whether this start runs HDR and 3D noise reduction together.
    pub fn hdr_with_denoise(&self) -> bool {
        let s = self.state();
        s.initial.hdr == Some(true) && s.initial.denoise == Some(true)
    }

    /// This start holds 3D noise reduction back after failed trials; once the plain graph has proven healthy
    /// the next start tries again.
    pub fn arm_held_denoise(&self, trial: crate::denoise::Trial) {
        let mut s = self.state();
        s.initial.denoise = Some(false);
        s.trials.push((trial, true));
    }

    pub fn request_audio(&self, t: Tuning) {
        self.state().pending.audio = Some(t);
    }

    /// A live switch of the graph to HDR (`true`) or the plain one (experiment: `cam serve --diagnostic --hdr`): the media
    /// thread tears the graph down and builds it again.
    pub fn request_hdr(&self, on: bool) {
        self.state().pending.hdr = Some(on);
    }

    /// A live switch of direct capture (experiment: `CAM_DIAG_DIRECT_FLIP`): the graph is rebuilt, as for HDR.
    pub fn request_direct(&self, on: bool) {
        self.state().direct = Some(on);
    }

    /// Whether a new graph started since the last call (see [`Tuner::graph_rebuilt`]).
    pub fn take_rebuilt(&self) -> bool {
        std::mem::take(&mut self.state().rebuilt)
    }

    pub fn request_main(&self, m: MainStream) {
        self.state().pending.main = Some(m);
    }

    /// What runs now, once the media thread reported it.
    pub fn applied(&self) -> (Option<Tuning>, Option<MainStream>) {
        let s = self.state();
        (s.audio, s.main)
    }

    /// Requests the media thread refused (or replaced with stock at startup) since the last call.
    pub fn take_refusals(&self) -> Vec<String> {
        std::mem::take(&mut self.state().refusals)
    }

    /// Number of reports so far.
    pub fn reports(&self) -> u64 {
        self.state().reports
    }

    /// Main-path restart durations (ms) since the last call.
    pub fn take_restarts(&self) -> Vec<u64> {
        std::mem::take(&mut self.state().restarts)
    }
}

impl Tuner for &Handoff {
    fn snapshot_wanted(&mut self) -> bool {
        self.2.wanted()
    }

    fn snapshot_done(&mut self, result: Result<Vec<u8>, String>) {
        self.2.answer(result);
    }

    /// The newest [`LEVELS_KEPT`] levels wait for the listener.
    fn hear(&mut self, dbfs: f32) {
        let mut l = self.levels();
        if l.len() >= LEVELS_KEPT {
            l.pop_front();
        }
        l.push_back(dbfs);
    }

    fn initial(&mut self) -> MediaTuning {
        self.state().initial
    }

    fn direct_wanted(&mut self) -> Option<bool> {
        self.state().direct.take()
    }

    fn on_trial(&mut self) -> bool {
        !self.state().trials.is_empty()
    }

    fn graph_rebuilt(&mut self) {
        self.state().rebuilt = true;
    }

    fn denoise_proven(&mut self) {
        let mut s = self.state();
        for (trial, held) in std::mem::take(&mut s.trials) {
            if held {
                trial.allow_another();
            } else {
                trial.finish();
            }
        }
    }

    fn key_frame_wanted(&mut self) -> bool {
        self.state()
            .key_wanted
            .swap(false, std::sync::atomic::Ordering::AcqRel)
    }

    fn next(&mut self) -> Option<MediaTuning> {
        let mut s = self.state();
        let p = std::mem::take(&mut s.pending);
        (p != MediaTuning::default()).then_some(p)
    }

    fn report(&mut self, tuned: Tuned) {
        let mut s = self.state();
        s.reports += 1;
        match tuned {
            Tuned::Audio { applied, refused } => {
                s.audio = Some(applied);
                if let Some(e) = refused {
                    s.refusals.push(format!("audio: {e}"));
                }
            }
            Tuned::Main {
                applied,
                refused,
                at_start,
                restart_ms,
            } => {
                s.main = Some(applied);
                if restart_ms > 0 {
                    s.restarts.push(restart_ms);
                }
                if let Some(e) = refused {
                    // The settings owner saves what runs after a refused live change (a `main stream` refusal).
                    // What the camera fell back to at startup is shown but never saved over the user's values.
                    let when = if at_start { "at startup, " } else { "" };
                    s.refusals.push(format!("{when}main stream: {e}"));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marker(name: &str, hdr: bool) -> crate::denoise::Trial {
        let d = std::env::temp_dir().join(format!("cam-handoff-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        if hdr {
            crate::denoise::Trial::hdr(d.join("cam-hdr.trial"))
        } else {
            crate::denoise::Trial::new(d.join("cam-3dnr.trial"))
        }
    }

    #[test]
    fn hdr_alone_has_no_noise_reduction_and_both_markers_clear_when_proven() {
        let h = Handoff::new(MediaTuning::default());
        let (hdr, dn) = (marker("a", true), marker("a", false));
        assert_eq!(hdr.decide(true, true), crate::denoise::Decision::Trial);
        h.arm_hdr(hdr.clone());
        assert!(!h.hdr_with_denoise());
        let initial = (&h).initial();
        assert_eq!((initial.hdr, initial.denoise), (Some(true), Some(false)));
        // A held 3D noise reduction proves itself in the same window.
        assert_eq!(dn.decide(true, true), crate::denoise::Decision::Trial);
        h.arm_held_denoise(dn.clone());
        (&h).denoise_proven();
        assert!(!hdr.path().exists());
    }

    #[test]
    fn hdr_and_noise_reduction_together_are_known_before_the_graph_is_built() {
        let h = Handoff::new(MediaTuning::default());
        let (hdr, dn) = (marker("both", true), marker("both", false));
        h.arm_hdr(hdr);
        h.arm_denoise(dn);
        assert!(h.hdr_with_denoise());
    }

    #[test]
    fn a_held_hdr_start_that_runs_healthy_lets_the_next_start_try_again() {
        let h = Handoff::new(MediaTuning::default());
        let hdr = marker("b", true);
        for _ in 0..crate::denoise::MAX_UNPROVEN {
            assert_eq!(hdr.decide(true, true), crate::denoise::Decision::Trial);
        }
        assert_eq!(hdr.decide(true, true), crate::denoise::Decision::Held);
        h.arm_held_hdr(hdr.clone());
        assert!(!h.hdr_with_denoise());
        assert_eq!((&h).initial().hdr, Some(false));
        (&h).denoise_proven();
        assert_eq!(hdr.decide(true, true), crate::denoise::Decision::Trial);
    }

    #[test]
    fn requests_merge_latest_wins_and_are_taken_once() {
        let h = Handoff::new(MediaTuning::default());
        let mut t = &h;
        assert_eq!(t.next(), None);
        let mut a = Tuning::stock();
        h.request_audio(a);
        a.mic_volume = 10;
        h.request_audio(a);
        let m = MainStream {
            codec: hdal::enc::Codec::H264,
            dim: hdal::Dim { w: 1280, h: 960 },
            bitrate_bps: 512_000,
            fps: 10,
            gdr: false,
            slices: false,
            tuning: hdal::enc::Tuning::default(),
        };
        h.request_main(m);
        assert_eq!(
            t.next(),
            Some(MediaTuning {
                audio: Some(a),
                main: Some(m),
                ..Default::default()
            })
        );
        assert_eq!(t.next(), None);
    }

    #[test]
    fn reports_are_what_the_owner_reads_back() {
        let h = Handoff::new(MediaTuning::default());
        let mut t = &h;
        t.report(Tuned::Audio {
            applied: Tuning::stock(),
            refused: Some(hdal::Error {
                step: hdal::Step::AudioCapStart,
                code: -1,
            }),
        });
        assert_eq!(h.applied().0, Some(Tuning::stock()));
        assert_eq!(h.take_refusals().len(), 1);
        assert!(h.take_refusals().is_empty());
    }
}

#[cfg(test)]
mod ear_tests {
    use super::*;
    use crate::ptz::Listener;

    #[test]
    fn levels_are_heard_once_and_only_the_newest_are_kept() {
        let h = std::sync::Arc::new(Handoff::new(MediaTuning::default()));
        let mut ears = h.ears();
        assert!(ears.heard().unwrap().is_empty());
        let mut t = &*h;
        for i in 0..(LEVELS_KEPT + 3) {
            t.hear(i as f32);
        }
        let heard = ears.heard().unwrap();
        assert_eq!(heard.len(), LEVELS_KEPT);
        assert_eq!(heard[0], 3.0);
        assert!(ears.heard().unwrap().is_empty());
    }
}
