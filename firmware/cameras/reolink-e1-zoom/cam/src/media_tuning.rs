//! Latest-wins hand-off between the settings owner (the `mqtt-hardware` thread) and the media thread,
//! which alone may call HDAL. The owner posts requests; the media loop takes at most one merged request
//! per iteration and reports what actually runs. Snapshot requests (ONVIF, Home Assistant) wait here too:
//! the media loop serves everyone waiting with one hardware JPEG.

use std::sync::Mutex;

use crate::denoise::{Decision, Trial};
use crate::pipeline::{GraphWish, MainStream, MediaTuning, Tuned, Tuner};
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
    /// The trials of HDR, 3D noise reduction and direct capture, once [`Handoff::set_trials`] gave them.
    features: Option<[Feature; 3]>,
    /// A change of the video the media thread has not reported on yet.
    switching: bool,
    /// A new graph streams and the ISP's owner has not applied the picture settings to it yet.
    rebuilt: bool,
    /// Raised by the main hub when a viewer subscribes (see `Hub::on_subscribe_wants_key`).
    key_wanted: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

/// Where the features that can take the camera down keep their trial markers.
#[derive(Debug, Clone)]
pub struct Trials {
    pub hdr: Trial,
    pub denoise: Trial,
    pub direct: Trial,
}

/// One of them in this run of the daemon. A marker counts starts, so it is decided once: switching away and back
/// does not count again.
#[derive(Debug)]
struct Feature {
    trial: Trial,
    decided: Option<Decision>,
    /// Part of the graph as last asked for.
    used: bool,
    /// Proven (or, when held back, given its next try).
    settled: bool,
}

impl Feature {
    fn new(trial: Trial) -> Self {
        Self {
            trial,
            decided: None,
            used: false,
            settled: false,
        }
    }

    /// Whether the feature stays in the wish. `usable` is false when the graph would not use it anyway: then nothing
    /// is recorded.
    fn allow(&mut self, wanted: bool, usable: bool) -> bool {
        self.used = wanted && usable;
        if !wanted {
            // Turning it off is the user's way to clear a failed trial.
            self.trial.decide(false, true);
            (self.decided, self.settled) = (None, false);
            return false;
        }
        if !usable {
            return true;
        }
        let decided = *self
            .decided
            .get_or_insert_with(|| self.trial.decide(true, true));
        decided == Decision::Trial
    }

    fn unsettled(&self) -> bool {
        self.used && !self.settled && matches!(self.decided, Some(Decision::Trial | Decision::Held))
    }

    fn settle(&mut self) {
        if !self.unsettled() {
            return;
        }
        match self.decided {
            Some(Decision::Held) => self.trial.allow_another(),
            _ => self.trial.finish(),
        }
        self.settled = true;
    }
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

    /// Puts HDR, 3D noise reduction and direct capture on trial: from now on the media thread asks before it builds a
    /// graph with one ([`Tuner::allow`]). Without this, whatever is wished runs.
    pub fn set_trials(&self, t: Trials) {
        self.state().features = Some([t.hdr, t.denoise, t.direct].map(Feature::new));
    }

    pub fn request_audio(&self, t: Tuning) {
        self.state().pending.audio = Some(t);
    }

    /// Whether a new graph started since the last call (see [`Tuner::graph_rebuilt`]).
    pub fn take_rebuilt(&self) -> bool {
        std::mem::take(&mut self.state().rebuilt)
    }

    pub fn request_main(&self, m: MainStream) {
        let mut s = self.state();
        s.pending.main = Some(m);
        s.switching = true;
    }

    /// The main stream and the graph's features together, so that a change of several settings rebuilds the graph
    /// once.
    pub fn request_video(&self, main: MainStream, graph: GraphWish) {
        let mut s = self.state();
        s.pending.main = Some(main);
        s.pending.graph = Some(graph);
        s.switching = true;
    }

    /// Whether a requested change of the video is still on its way: until then [`Handoff::applied`] is about the
    /// stream being replaced.
    pub fn switching(&self) -> bool {
        self.state().switching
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

    fn allow(&mut self, wish: GraphWish, full_size_main: bool) -> GraphWish {
        let mut s = self.state();
        let Some([hdr, denoise, direct]) = s.features.as_mut() else {
            return wish;
        };
        let with_hdr = hdr.allow(wish.hdr, true);
        let with_denoise = denoise.allow(wish.denoise, full_size_main);
        // HDR with noise reduction runs without direct capture, which is then not on trial.
        let both = with_hdr && with_denoise && full_size_main;
        let with_direct = direct.allow(wish.direct, !both);
        GraphWish {
            hdr: with_hdr,
            denoise: with_denoise,
            direct: with_direct,
        }
    }

    fn on_trial(&mut self) -> bool {
        self.state()
            .features
            .as_ref()
            .is_some_and(|f| f.iter().any(Feature::unsettled))
    }

    fn graph_rebuilt(&mut self) {
        self.state().rebuilt = true;
    }

    fn proven(&mut self) {
        if let Some(features) = self.state().features.as_mut() {
            features.iter_mut().for_each(Feature::settle);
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
                s.switching = false;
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

    fn trials(name: &str) -> Trials {
        let d = std::env::temp_dir().join(format!("cam-handoff-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Trials {
            hdr: Trial::hdr(d.join("cam-hdr.trial")),
            denoise: Trial::new(d.join("cam-3dnr.trial")),
            direct: Trial::direct(d.join("cam-direct.trial")),
        }
    }

    const ALL: GraphWish = GraphWish {
        hdr: true,
        denoise: true,
        direct: true,
    };

    #[test]
    fn only_what_the_graph_uses_is_put_on_trial_and_proving_clears_it() {
        let h = Handoff::new(MediaTuning::default());
        let t = trials("used");
        h.set_trials(t.clone());
        assert!(!(&h).on_trial());
        // HDR with noise reduction has no direct capture.
        assert_eq!((&h).allow(ALL, true), ALL_WITHOUT_DIRECT_TRIAL);
        assert!(t.hdr.path().exists() && t.denoise.path().exists());
        assert!(!t.direct.path().exists());
        assert!((&h).on_trial());
        (&h).proven();
        assert!(!t.hdr.path().exists() && !t.denoise.path().exists());
        assert!(!(&h).on_trial());
    }

    /// `allow` leaves a feature it did not record in the wish; the shape drops it.
    const ALL_WITHOUT_DIRECT_TRIAL: GraphWish = ALL;

    #[test]
    fn a_small_main_stream_puts_no_noise_reduction_on_trial() {
        let h = Handoff::new(MediaTuning::default());
        let t = trials("small");
        h.set_trials(t.clone());
        let wish = (&h).allow(GraphWish { hdr: false, ..ALL }, false);
        assert!(wish.denoise && wish.direct);
        assert!(!t.denoise.path().exists());
        assert!(t.direct.path().exists());
    }

    #[test]
    fn switching_a_feature_away_and_back_counts_one_start_not_two() {
        let h = Handoff::new(MediaTuning::default());
        let t = trials("again");
        h.set_trials(t.clone());
        let hdr = GraphWish {
            hdr: true,
            ..Default::default()
        };
        let small = GraphWish {
            denoise: true,
            ..hdr
        };
        for _ in 0..5 {
            assert!((&h).allow(hdr, true).hdr);
            assert!((&h).allow(small, false).hdr);
        }
        assert_eq!(std::fs::read_to_string(t.hdr.path()).unwrap().trim(), "1");
    }

    #[test]
    fn turning_a_feature_off_clears_its_marker() {
        let h = Handoff::new(MediaTuning::default());
        let t = trials("off");
        h.set_trials(t.clone());
        (&h).allow(ALL, true);
        (&h).allow(GraphWish::default(), true);
        assert!(!t.hdr.path().exists() && !t.denoise.path().exists());
        assert!(!(&h).on_trial());
    }

    #[test]
    fn a_held_feature_stays_out_and_a_healthy_run_lets_the_next_start_try_again() {
        let h = Handoff::new(MediaTuning::default());
        let t = trials("held");
        for _ in 0..crate::denoise::MAX_UNPROVEN {
            assert_eq!(t.hdr.decide(true, true), Decision::Trial);
        }
        h.set_trials(t.clone());
        let wish = GraphWish {
            hdr: true,
            ..Default::default()
        };
        assert!(!(&h).allow(wish, true).hdr);
        assert!((&h).on_trial());
        (&h).proven();
        assert!(!(&h).allow(wish, true).hdr, "not again in this run");
        assert_eq!(t.hdr.decide(true, true), Decision::Trial);
    }

    #[test]
    fn a_requested_change_is_switching_until_the_media_thread_reports() {
        let h = Handoff::new(MediaTuning::default());
        assert!(!h.switching());
        let main = crate::pipeline::PipelineConfig::e1_zoom().streams[0];
        h.request_video(MainStream::of(&main), ALL);
        assert!(h.switching());
        assert_eq!((&h).next().and_then(|r| r.graph), Some(ALL));
        (&h).report(Tuned::Main {
            applied: MainStream::of(&main),
            refused: None,
            at_start: true,
            restart_ms: 0,
        });
        assert!(!h.switching());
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
