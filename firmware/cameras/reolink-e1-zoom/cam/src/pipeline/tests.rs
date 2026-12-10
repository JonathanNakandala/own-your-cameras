//! Graph order, clean-up and the Annex B dump, against `hdal::fake::Fake`.
use super::*;
use crate::annexb::{self, AnnexB};
use hdal::Step;
use hdal::enc::EncFrame;
use hdal::fake::Fake;

fn run(hw: &mut Fake, seconds: u32) -> Result<(DumpReport, Vec<Vec<u8>>), PipelineError> {
    let (mut main, mut sub) = (Vec::new(), Vec::new());
    let report = {
        let mut sinks = [AnnexB::new(&mut main), AnnexB::new(&mut sub)];
        dump(hw, &PipelineConfig::e1_zoom(), seconds, &mut sinks)?
    };
    Ok((report, vec![main, sub]))
}

#[test]
fn builds_the_graph_in_order_starts_downstream_last_and_tears_down_in_reverse() {
    let mut hw = Fake::default();
    run(&mut hw, 1).expect("dump");
    let calls: Vec<&str> = hw
        .calls
        .iter()
        .copied()
        .filter(|c| *c != "videoenc_recv")
        .collect();
    assert_eq!(
        calls,
        [
            "common_init",
            "common_mem_init",
            "videocap_init",
            "videoproc_init",
            "videoenc_init",
            "videocap_open",
            "videocap_set_sensor",
            "videocap_open_io",
            "videocap_set_in",
            "videocap_set_out",
            "videoproc_open",
            "videoproc_set_dev_config",
            "videoproc_open",
            "videoproc_set_out",
            "videoproc_open",
            "videoproc_set_out",
            "videoenc_open",
            "videoenc_configure",
            "videoenc_open",
            "videoenc_configure",
            "bind_cap_proc",
            "bind_proc_enc",
            "bind_proc_enc",
            "videoenc_start",
            "videoenc_start",
            "videoproc_start",
            "videoproc_start",
            "videocap_start",
            "videocap_stop",
            "videoproc_stop",
            "videoproc_stop",
            "videoenc_stop",
            "videoenc_stop",
            "unbind",
            "unbind",
            "unbind",
            "videoenc_close",
            "videoenc_close",
            "videoproc_close",
            "videoproc_close",
            "videoproc_close",
            "videocap_close",
            "videocap_close",
            "videoenc_uninit",
            "videoproc_uninit",
            "videocap_uninit",
            "common_mem_uninit",
            "common_uninit",
        ]
    );
}

#[test]
fn main_is_the_full_4_3_frame_and_sub_keeps_the_vendor_settings() {
    let mut hw = Fake::default();
    run(&mut hw, 1).expect("dump");
    let dim = |w, h| hdal::Dim { w, h };
    assert_eq!(hw.input, Some((dim(2592, 1944), 30)));
    assert_eq!(hw.proc_dev_dim, Some(dim(2592, 1944)));
    assert_eq!(
        hw.proc_out,
        [(0, dim(1920, 1440), 15), (1, dim(640, 480), 10)]
    );
    let specs: Vec<_> = hw
        .enc_specs
        .iter()
        .map(|(i, s)| (*i, s.dim, s.fps, s.gop))
        .collect();
    // gop 15 frames = 1 s at 15 fps; sub: 10 frames = 1 s at 10 fps.
    assert_eq!(
        specs,
        [(0, dim(1920, 1440), 15, 15), (1, dim(640, 480), 10, 10)]
    );
    // Every main size is 4:3, and the main ring is sized for the largest size and bitrate.
    assert!(MAIN_SIZES.iter().all(|d| d.w * 3 == d.h * 4));
    assert_eq!(
        hw.envelopes[0].1,
        EncSpec {
            codec: Default::default(),
            dim: dim(2592, 1944),
            bitrate_bps: MAIN_MAX_BITRATE,
            fps: 15,
            gop: 15,
            src_fps: None,
            gdr: None,
            slice_rows: None,
            tuning: hdal::enc::Tuning::default(),
        }
    );
    // The diagnostic dump builds no snapshot path.
    assert_eq!(hw.binds, [(0, 0), (1, 1)]);
    // Bound to videoproc: frames must not queue for a user pull.
    assert_eq!(hw.cap_out_depth, Some(0));
}

#[test]
fn the_dump_runs_for_the_requested_seconds_and_counts_frames_per_stream() {
    let mut hw = Fake::default();
    let (report, _) = run(&mut hw, 4).expect("dump");
    assert!((4000..4200).contains(&report.elapsed_ms), "{report:?}");
    // 15 and 10 fps over 4 s, give or take the edge frame.
    assert!((58..=62).contains(&report.streams[0].frames), "{report:?}");
    assert!((38..=42).contains(&report.streams[1].frames), "{report:?}");
}

#[test]
fn each_dump_starts_with_sps_pps_then_an_idr_and_is_annex_b() {
    let mut hw = Fake::default();
    let (_, files) = run(&mut hw, 2).expect("dump");
    for f in &files {
        assert_eq!(&f[..4], [0, 0, 0, 1]);
        let types = annexb::nal_types(f);
        assert_eq!(&types[..3], [7, 8, 5], "{types:?}");
    }
}

#[test]
fn a_failing_step_unwinds_everything_that_was_done() {
    for step in [
        Step::VideoprocSetOut,
        Step::VideoencConfigure,
        Step::BindProcEnc,
        Step::VideocapStart,
        Step::VideoencRecv,
    ] {
        let mut hw = Fake::failing(step, -7);
        let err = run(&mut hw, 1).expect_err("must fail");
        assert_eq!(
            err.to_string(),
            format!("hd_{} failed: HD_RESULT -7", step.name())
        );
        let last = hw.calls.last().copied();
        assert_eq!(last, Some("common_uninit"), "{step:?}: {:?}", hw.calls);
        let n = |name: &str| hw.calls.iter().filter(|c| **c == name).count();
        assert_eq!(n("common_init"), n("common_uninit"));
        assert_eq!(n("videoenc_open"), n("videoenc_close"));
        assert_eq!(n("videoproc_open"), n("videoproc_close"));
        assert_eq!(
            n("videocap_open") + n("videocap_open_io"),
            n("videocap_close")
        );
    }
}

#[test]
fn frames_before_the_first_key_frame_are_dropped_and_sps_pps_are_repeated_if_missing() {
    let mut out = Vec::new();
    let mut w = AnnexB::new(&mut out);
    let p = |data: &[u8]| EncFrame {
        codec: Default::default(),
        stream: 0,
        data: data.to_vec(),
        key: false,
        pts_us: 0,
    };
    let sps = [0, 0, 0, 1, 0x67, 1];
    let pps = [0, 0, 0, 1, 0x68, 2];
    let idr_only = [0, 0, 1, 0x65, 3];
    w.write(&p(&[0, 0, 0, 1, 0x41, 9])).unwrap();
    w.write(&EncFrame {
        key: true,
        data: [&sps[..], &pps[..], &[0, 0, 0, 1, 0x65, 3][..]].concat(),
        ..p(&[])
    })
    .unwrap();
    w.write(&p(&[0, 0, 0, 1, 0x41, 9])).unwrap();
    w.write(&EncFrame {
        key: true,
        data: idr_only.to_vec(),
        ..p(&[])
    })
    .unwrap();
    assert_eq!(w.stats().frames, 3);
    assert_eq!(w.stats().key_frames, 2);
    drop(w);
    let types = annexb::nal_types(&out);
    assert_eq!(types, [7, 8, 5, 1, 7, 8, 5]);
}

#[test]
fn stream_delivers_frames_until_told_to_stop_then_tears_down() {
    let mut hw = Fake::default();
    let trace = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    hw.trace = Some(std::sync::Arc::clone(&trace));
    let mut got = [0usize; 2];
    let mut polls = 0;
    stream(
        &mut hw,
        &PipelineConfig::e1_zoom(),
        &mut || {
            if !trace.lock().unwrap().contains(&"videocap_start") {
                return true;
            }
            polls += 1;
            polls <= 20
        },
        &mut |f: EncFrame| got[f.stream] += 1,
    )
    .expect("stream");
    assert!(got[0] > 0 && got[1] > 0, "both streams deliver: {got:?}");
    assert_eq!(hw.calls.last(), Some(&"common_uninit"));
}

#[test]
fn stream_tears_down_when_a_receive_fails() {
    let mut hw = Fake::failing(Step::VideoencRecv, -3);
    let err = stream(
        &mut hw,
        &PipelineConfig::e1_zoom(),
        &mut || true,
        &mut |_| {},
    )
    .unwrap_err();
    assert_eq!(err.primary.step, Step::VideoencRecv);
    assert_eq!(hw.calls.last(), Some(&"common_uninit"));
}

#[test]
fn audio_is_ready_before_advertising_and_delivers_real_capture_pts() {
    use hdal::audio::PcmFrame;
    let mut hw = Fake::default();
    hw.audio_frames.push_back(PcmFrame {
        pts_us: 64_000,
        samples: vec![7; 1024],
    });
    let ready = std::cell::Cell::new(false);
    let mut polls = 0;
    let mut seen = Vec::new();
    let report = stream_with_audio(
        &mut hw,
        &PipelineConfig::e1_zoom(),
        &mut || ready.set(true),
        &mut || {},
        &mut || {
            if !ready.get() {
                return true;
            }
            polls += 1;
            polls <= 2
        },
        &mut |_| {},
        &mut |f| seen.push((f.pts_us, f.samples.len())),
        &mut || None,
        &mut Untuned,
    )
    .unwrap();
    assert!(ready.get());
    assert_eq!(seen, [(64_000, 1024)]);
    assert_eq!((report.mic_frames, report.mic_samples), (1, 1024));
    assert_eq!(hw.calls.last(), Some(&"common_uninit"));
}

#[test]
fn the_speaker_gets_whole_driver_frames_and_a_full_buffer_drops_only_old_samples() {
    // Four 320-sample mixer blocks in one turn: one whole 1,024-sample frame goes out, 256 wait.
    let mut hw = Fake::default();
    let ready = std::cell::Cell::new(false);
    let mut polls = 0;
    let mut blocks = 4;
    let report = stream_with_audio(
        &mut hw,
        &PipelineConfig::e1_zoom(),
        &mut || ready.set(true),
        &mut || {},
        &mut || {
            if !ready.get() {
                return true;
            }
            polls += 1;
            polls == 1
        },
        &mut |_| {},
        &mut |_| {},
        &mut || {
            (blocks > 0).then(|| {
                blocks -= 1;
                vec![1i16; 320]
            })
        },
        &mut Untuned,
    )
    .unwrap();
    assert_eq!(report.speaker_samples, 1024);
    assert_eq!(hw.speaker_pcm.len(), 1024);
    // A refusing driver: what waits is capped at 200 ms, the oldest samples are dropped.
    let mut hw = Fake::default();
    hw.speaker_full = true;
    ready.set(false);
    let mut polls = 0;
    let report = stream_with_audio(
        &mut hw,
        &PipelineConfig::e1_zoom(),
        &mut || ready.set(true),
        &mut || {},
        &mut || {
            if !ready.get() {
                return true;
            }
            polls += 1;
            polls <= 5
        },
        &mut |_| {},
        &mut |_| {},
        &mut || Some(vec![1; 960]),
        &mut Untuned,
    )
    .unwrap();
    assert_eq!(report.speaker_samples, 0);
    assert_eq!(report.speaker_dropped_samples, 5 * 10 * 960 - 9600);
    assert!(hw.speaker_pcm.is_empty());
}

#[test]
fn audio_startup_failure_never_advertises_and_runtime_failures_release_the_graph() {
    for step in [
        Step::AudioOutStart,
        Step::AudioCapStart,
        Step::AudioCapRecv,
        Step::AudioOutPush,
    ] {
        let mut hw = Fake::failing(step, -7);
        let ready = std::cell::Cell::new(false);
        let err = stream_with_audio(
            &mut hw,
            &PipelineConfig::e1_zoom(),
            &mut || ready.set(true),
            &mut || {},
            &mut || true,
            &mut |_| {},
            &mut |_| {},
            &mut || Some(vec![1; 320]),
            &mut Untuned,
        )
        .unwrap_err();
        assert_eq!(err.primary.step, step);
        assert_eq!(
            ready.get(),
            matches!(step, Step::AudioCapRecv | Step::AudioOutPush)
        );
        assert_eq!(hw.calls.last(), Some(&"common_uninit"));
        if ready.get() {
            let index = |n| hw.calls.iter().position(|c| *c == n).unwrap();
            assert!(index("audio_cap_stop") < index("common_mem_uninit"));
            assert!(index("audio_out_stop") < index("common_mem_uninit"));
        }
    }
}

#[test]
fn dump_reports_buffered_output_failure_and_flushes_both_sinks_after_teardown() {
    use std::cell::Cell;
    use std::io::{self, BufWriter};
    use std::rc::Rc;
    use std::sync::{Arc, Mutex};

    struct Sink {
        flushed: Rc<Cell<bool>>,
        trace: Arc<Mutex<Vec<&'static str>>>,
        fail: bool,
    }
    impl Write for Sink {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            assert!(self.trace.lock().unwrap().contains(&"common_uninit"));
            self.flushed.set(true);
            if self.fail {
                Err(io::Error::other("disk full"))
            } else {
                Ok(data.len())
            }
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let trace = Arc::new(Mutex::new(Vec::new()));
    let flushed = [Rc::new(Cell::new(false)), Rc::new(Cell::new(false))];
    let mut sinks = std::array::from_fn(|i| {
        AnnexB::new(BufWriter::with_capacity(
            64 * 1024,
            Sink {
                flushed: Rc::clone(&flushed[i]),
                trace: Arc::clone(&trace),
                fail: i == 0,
            },
        ))
    });
    let mut hw = Fake::default();
    hw.trace = Some(trace);
    let result = dump(&mut hw, &PipelineConfig::e1_zoom(), 1, &mut sinks);
    assert!(result.is_err(), "buffered disk failure must not be success");
    assert!(
        flushed.iter().all(|sink| sink.get()),
        "both outputs must be flushed"
    );
    assert_eq!(hw.calls.last(), Some(&"common_uninit"));
}

#[test]
fn video_only_cancellation_stops_startup_at_the_observed_hardware_boundary() {
    use std::sync::{Arc, Mutex};
    for last_call in [
        None,
        Some("common_init"),
        Some("videoproc_set_out"),
        Some("videocap_start"),
    ] {
        let trace = Arc::new(Mutex::new(Vec::new()));
        let mut hw = Fake::default();
        hw.trace = Some(Arc::clone(&trace));
        stream(
            &mut hw,
            &PipelineConfig::e1_zoom(),
            &mut || last_call.is_some_and(|name| !trace.lock().unwrap().contains(&name)),
            &mut |_| panic!("no frame after cancellation"),
        )
        .unwrap();
        let forward: Vec<_> = hw
            .calls
            .iter()
            .copied()
            .take_while(|name| {
                !name.ends_with("stop")
                    && !name.ends_with("uninit")
                    && !name.ends_with("close")
                    && *name != "unbind"
            })
            .collect();
        assert_eq!(forward.last().copied(), last_call, "{:?}", hw.calls);
        if last_call.is_some() {
            assert_eq!(hw.calls.last(), Some(&"common_uninit"));
        }
    }
}

/// A tuner that asks for `requests[i]` on the `at[i]`-th loop poll, and keeps every report.
struct Script {
    initial: MediaTuning,
    requests: Vec<(usize, MediaTuning)>,
    polls: usize,
    reports: Vec<Tuned>,
    /// Polls from which a snapshot is wanted, one each, and what each got.
    snapshot_at: Vec<usize>,
    snapshots: Vec<Result<Vec<u8>, String>>,
    /// How often the graph reported its 3D noise reduction trial as proven.
    proven: u32,
    on_trial: bool,
    /// Polls at which a viewer joins (the hub raises its key-frame flag), and the flag itself.
    viewer_joins_at: Vec<usize>,
    key_flag: bool,
}

impl Script {
    fn new(requests: Vec<(usize, MediaTuning)>) -> Self {
        Self {
            initial: MediaTuning::default(),
            requests,
            polls: 0,
            reports: Vec::new(),
            snapshot_at: Vec::new(),
            snapshots: Vec::new(),
            proven: 0,
            on_trial: false,
            viewer_joins_at: Vec::new(),
            key_flag: false,
        }
    }

    fn snapshots_at(polls: &[usize]) -> Self {
        Self {
            snapshot_at: polls.to_vec(),
            ..Self::new(Vec::new())
        }
    }
}

impl Tuner for Script {
    fn initial(&mut self) -> MediaTuning {
        self.initial
    }
    fn next(&mut self) -> Option<MediaTuning> {
        self.polls += 1;
        if self.viewer_joins_at.contains(&self.polls) {
            self.key_flag = true;
        }
        let i = self.requests.iter().position(|(at, _)| *at == self.polls)?;
        Some(self.requests.remove(i).1)
    }
    fn report(&mut self, tuned: Tuned) {
        self.reports.push(tuned);
    }
    fn snapshot_wanted(&mut self) -> bool {
        self.snapshot_at.first().is_some_and(|at| *at <= self.polls)
    }
    fn snapshot_done(&mut self, result: Result<Vec<u8>, String>) {
        self.snapshot_at.remove(0);
        self.snapshots.push(result);
    }
    fn on_trial(&mut self) -> bool {
        self.on_trial
    }
    fn proven(&mut self) {
        self.proven += 1;
    }
    fn key_frame_wanted(&mut self) -> bool {
        std::mem::take(&mut self.key_flag)
    }
}

fn run_tuned(
    hw: &mut Fake,
    tuner: &mut Script,
    polls: usize,
) -> Result<Vec<EncFrame>, PipelineError> {
    let mut left = polls;
    let mut frames = Vec::new();
    let ready = std::cell::Cell::new(false);
    stream_with_audio(
        hw,
        &PipelineConfig::e1_zoom(),
        &mut || ready.set(true),
        &mut || {},
        &mut || {
            if !ready.get() {
                return true;
            }
            left = left.saturating_sub(1);
            left > 0
        },
        &mut |f| frames.push(f),
        &mut |_| {},
        &mut || None,
        tuner,
    )?;
    Ok(frames)
}

fn quiet() -> Tuning {
    let mut t = Tuning::stock();
    t.aec.enabled = false;
    t.anr.enabled = false;
    t.mic_volume = 100;
    t
}

#[test]
fn persisted_tuning_starts_the_audio_and_is_reported() {
    let mut hw = Fake::default();
    let mut tuner = Script::new(vec![]);
    tuner.initial.audio = Some(Tuning {
        speaker_volume: 70,
        ..quiet()
    });
    run_tuned(&mut hw, &mut tuner, 5).unwrap();
    assert_eq!(hw.speaker_volumes, [70]);
    assert_eq!(hw.tunings[0].mic_volume, 100);
    assert!(tuner.reports.iter().any(|r| matches!(
        r,
        Tuned::Audio { applied, refused: None } if applied.speaker_volume == 70 && !applied.aec.enabled
    )));
}

#[test]
fn a_failed_tuned_audio_start_retries_once_with_stock() {
    let mut hw = Fake::default().failing_nth(Step::AudioCapStart, 1, -7);
    let mut tuner = Script::new(vec![]);
    tuner.initial.audio = Some(quiet());
    run_tuned(&mut hw, &mut tuner, 5).expect("never fails the start on a tuning value");
    assert_eq!(hw.tunings, [Tuning::stock()]);
    assert!(tuner.reports.iter().any(|r| matches!(
        r,
        Tuned::Audio { applied, refused: Some(_) } if *applied == Tuning::stock()
    )));
}

#[test]
fn audio_tuning_is_applied_between_frames_on_the_media_thread() {
    let mut hw = Fake::default();
    let want = quiet();
    let mut tuner = Script::new(vec![(
        20,
        MediaTuning {
            audio: Some(want),
            main: None,
            ..Default::default()
        },
    )]);
    run_tuned(&mut hw, &mut tuner, 40).unwrap();
    // The capture path alone restarts: stop, start with the new tuning, while video keeps flowing.
    let stop = hw
        .calls
        .iter()
        .position(|c| *c == "audio_cap_stop")
        .unwrap();
    assert_eq!(hw.calls[stop + 1], "audio_cap_start");
    assert!(hw.calls[..stop].contains(&"videoenc_recv"));
    assert!(
        hw.calls[stop..].contains(&"videoenc_recv"),
        "keeps streaming"
    );
    for (call, n) in [
        ("audio_out_start", 1),
        // Main, sub and the snapshot encoder, once each at teardown.
        ("videoenc_stop", 3),
        ("videocap_start", 1),
    ] {
        assert_eq!(hw.calls.iter().filter(|c| **c == call).count(), n, "{call}");
    }
    assert_eq!(hw.tunings.last(), Some(&want));
    assert_eq!(
        tuner.reports.last(),
        Some(&Tuned::Audio {
            applied: want,
            refused: None
        })
    );
}

#[test]
fn a_refused_audio_tuning_keeps_the_previous_one() {
    // audio_cap_start: the first is startup, the second the retune.
    let mut hw = Fake::default().failing_nth(Step::AudioCapStart, 2, -22);
    let mut tuner = Script::new(vec![(
        3,
        MediaTuning {
            audio: Some(quiet()),
            main: None,
            ..Default::default()
        },
    )]);
    run_tuned(&mut hw, &mut tuner, 10).unwrap();
    assert_eq!(
        tuner.reports.last(),
        Some(&Tuned::Audio {
            applied: Tuning::stock(),
            refused: Some(hdal::Error {
                step: Step::AudioCapStart,
                code: -22
            })
        })
    );
    assert_eq!(
        hw.tunings.last(),
        Some(&Tuning::stock()),
        "restarted as before"
    );
}

#[test]
fn a_speaker_volume_change_touches_only_the_speaker() {
    let mut hw = Fake::default();
    let mut tuner = Script::new(vec![(
        3,
        MediaTuning {
            audio: Some(Tuning {
                speaker_volume: 30,
                ..Tuning::stock()
            }),
            main: None,
            ..Default::default()
        },
    )]);
    run_tuned(&mut hw, &mut tuner, 10).unwrap();
    assert_eq!(hw.speaker_volumes, [100, 30]);
    assert!(!hw.calls.contains(&"audio_cap_stop") || hw.calls.last() == Some(&"common_uninit"));
    assert_eq!(
        hw.calls.iter().filter(|c| **c == "audio_cap_start").count(),
        1
    );
}

fn small() -> MainStream {
    MainStream {
        codec: hdal::enc::Codec::H264,
        dim: hdal::Dim { w: 1280, h: 960 },
        bitrate_bps: 512_000,
        fps: 10,
        gdr: false,
        slices: false,
        tuning: hdal::enc::Tuning::default(),
    }
}

#[test]
fn a_main_retune_restarts_only_the_main_path_and_opens_with_a_key_frame() {
    let mut hw = Fake::default();
    let mut tuner = Script::new(vec![(
        200,
        MediaTuning {
            audio: None,
            main: Some(small()),
            ..Default::default()
        },
    )]);
    let frames = run_tuned(&mut hw, &mut tuner, 400).unwrap();
    let at = hw
        .calls
        .iter()
        .position(|c| *c == "videoenc_retune")
        .unwrap();
    let window: Vec<_> = hw.calls[at - 3..at + 3].to_vec();
    assert_eq!(
        window,
        [
            "videoproc_stop",
            "videoenc_stop",
            "videoproc_set_out",
            "videoenc_retune",
            "videoenc_start",
            "videoproc_start"
        ]
    );
    assert_eq!(
        hw.proc_out.last(),
        Some(&(0, hdal::Dim { w: 1280, h: 960 }, 10))
    );
    assert_eq!(hw.enc_specs.last().unwrap(), &(0, small().spec()));
    // Nothing else restarted: one start each for capture, the sub path and audio.
    for c in ["videocap_start", "audio_cap_start", "audio_out_start"] {
        assert_eq!(hw.calls.iter().filter(|x| **x == c).count(), 1, "{c}");
    }
    // Main, sub and the snapshot encoder at startup, main again for the retune.
    assert_eq!(
        hw.calls.iter().filter(|c| **c == "videoenc_start").count(),
        4
    );
    // First main frame after the restart is a key frame; the sub stream continued meanwhile.
    // Each loop turn polls the snapshot encoder (no wait) and then the video encoders (10 ms).
    let recv_before = hw.calls[..at]
        .iter()
        .filter(|c| **c == "videoenc_recv")
        .count()
        / 2;
    let main_after: Vec<_> = frames
        .iter()
        .filter(|f| f.stream == 0 && f.pts_us > 0)
        .skip_while(|f| f.pts_us / 1000 < (recv_before as u64) * 10)
        .collect();
    assert!(main_after.first().is_some_and(|f| f.key));
    assert!(matches!(
        tuner.reports.last(),
        Some(Tuned::Main { applied, refused: None, .. }) if *applied == small()
    ));
}

#[test]
fn a_refused_main_retune_restores_the_previous_stream() {
    // videoproc_set_out: three at build (main, sub, snapshot), the fourth is the retune.
    let mut hw = Fake::default().failing_nth(Step::VideoprocSetOut, 4, -22);
    let mut tuner = Script::new(vec![(
        5,
        MediaTuning {
            audio: None,
            main: Some(small()),
            ..Default::default()
        },
    )]);
    run_tuned(&mut hw, &mut tuner, 20).expect("a refusal is not a media error");
    let stock = MainStream::of(&PipelineConfig::e1_zoom().streams[0]);
    assert!(matches!(
        tuner.reports.last(),
        Some(Tuned::Main { applied, refused: Some(_), .. }) if *applied == stock
    ));
    assert_eq!(hw.enc_specs.last().unwrap().1, stock.spec());
}

#[test]
fn a_main_path_left_stopped_is_a_media_error_with_exact_cleanup() {
    // videoenc_start: main and sub at build, the snapshot encoder, then the fourth restarts main.
    let mut hw = Fake::default().failing_nth(Step::VideoencStart, 4, -5);
    let mut tuner = Script::new(vec![(
        5,
        MediaTuning {
            audio: None,
            main: Some(small()),
            ..Default::default()
        },
    )]);
    let err = run_tuned(&mut hw, &mut tuner, 20).unwrap_err();
    assert_eq!(err.primary.step, Step::VideoencStart);
    assert!(err.cleanup.is_empty(), "{:?}", err.cleanup);
    // main was stopped by the retune and is not stopped again; sub and the snapshot path are stopped once
    // by the teardown.
    assert_eq!(
        hw.calls.iter().filter(|c| **c == "videoenc_stop").count(),
        3
    );
    assert_eq!(
        hw.calls.iter().filter(|c| **c == "videoproc_stop").count(),
        3
    );
    assert_eq!(hw.calls.last(), Some(&"common_uninit"));
}

#[test]
fn a_persisted_main_stream_the_driver_refuses_falls_back_to_stock_at_build() {
    let mut hw = Fake::default().failing_nth(Step::VideoencConfigure, 1, -22);
    let mut tuner = Script::new(vec![]);
    tuner.initial.main = Some(MainStream {
        codec: hdal::enc::Codec::H264,
        dim: hdal::Dim { w: 2592, h: 1944 },
        bitrate_bps: 8_000_000,
        fps: 30,
        gdr: false,
        slices: false,
        tuning: hdal::enc::Tuning::default(),
    });
    run_tuned(&mut hw, &mut tuner, 5).expect("boot never fails on a setting");
    let stock = PipelineConfig::e1_zoom().streams[0];
    assert_eq!(
        hw.enc_specs.iter().rfind(|(i, _)| *i == 0).unwrap().1,
        stock
    );
    assert!(matches!(
        tuner.reports.first(),
        Some(Tuned::Main { applied, refused: Some(_), .. }) if *applied == MainStream::of(&stock)
    ));
}

#[test]
fn an_unchanged_main_request_does_nothing() {
    let mut hw = Fake::default();
    let stock = MainStream::of(&PipelineConfig::e1_zoom().streams[0]);
    let mut tuner = Script::new(vec![(
        3,
        MediaTuning {
            audio: None,
            main: Some(stock),
            ..Default::default()
        },
    )]);
    run_tuned(&mut hw, &mut tuner, 10).unwrap();
    assert!(!hw.calls.contains(&"videoenc_retune"));
}

#[test]
fn a_capture_that_cannot_restart_at_all_is_a_media_error_without_a_second_stop() {
    let mut hw = Fake::default()
        .failing_nth(Step::AudioCapStart, 2, -22)
        .failing_nth(Step::AudioCapStart, 3, -22);
    let mut tuner = Script::new(vec![(
        3,
        MediaTuning {
            audio: Some(quiet()),
            main: None,
            ..Default::default()
        },
    )]);
    let err = run_tuned(&mut hw, &mut tuner, 10).unwrap_err();
    assert_eq!(err.primary.step, Step::AudioCapStart);
    assert_eq!(
        hw.calls.iter().filter(|c| **c == "audio_cap_stop").count(),
        1
    );
    assert_eq!(hw.calls.last(), Some(&"common_uninit"));
}

/// A 30 fps stream the plain graph does not cap (it is no wider than 1280), for the stall guard.
fn fast_main() -> MainStream {
    MainStream {
        codec: hdal::enc::Codec::H264,
        dim: hdal::Dim { w: 1280, h: 960 },
        bitrate_bps: 4_096_000,
        fps: 30,
        gdr: false,
        slices: false,
        tuning: hdal::enc::Tuning::default(),
    }
}

#[test]
fn a_main_change_that_starves_the_sub_stream_is_reverted_before_the_watchdog_budget() {
    let mut hw = Fake::default();
    hw.starve_sub_above_fps = Some(15);
    let mut tuner = Script::new(vec![(
        100,
        MediaTuning {
            audio: None,
            main: Some(fast_main()),
            ..Default::default()
        },
    )]);
    let frames = run_tuned(&mut hw, &mut tuner, 1500).unwrap();
    let stock = MainStream::of(&PipelineConfig::e1_zoom().streams[0]);
    assert!(matches!(
        tuner.reports.last(),
        Some(Tuned::Main { applied, refused: Some(e), .. }) if *applied == stock && e.code == STALLED
    ));
    assert_eq!(hw.enc_specs.last().unwrap(), &(0, stock.spec()));
    // The longest sub-stream silence stayed under the revert threshold plus one frame period.
    let sub: Vec<u64> = frames
        .iter()
        .filter(|f| f.stream == 1)
        .map(|f| f.pts_us / 1000)
        .collect();
    let gap = sub.windows(2).map(|w| w[1] - w[0]).max().unwrap();
    assert!(gap <= STALL_REVERT_MS + 200, "sub silent {gap} ms");
}

#[test]
fn a_persisted_main_stream_that_starves_the_sub_stream_reverts_to_stock_at_startup() {
    let mut hw = Fake::default();
    hw.starve_sub_above_fps = Some(15);
    let mut tuner = Script::new(vec![]);
    tuner.initial.main = Some(fast_main());
    run_tuned(&mut hw, &mut tuner, 1500).unwrap();
    let stock = MainStream::of(&PipelineConfig::e1_zoom().streams[0]);
    assert!(matches!(
        tuner.reports.last(),
        Some(Tuned::Main { applied, refused: Some(_), at_start: true, .. }) if *applied == stock
    ));
}

fn wide_fast_main() -> MainStream {
    MainStream {
        dim: hdal::Dim { w: 2592, h: 1944 },
        ..fast_main()
    }
}

#[test]
fn the_plain_graph_starts_a_wide_main_stream_at_15_fps_and_reports_no_refusal() {
    let mut hw = Fake::default();
    hw.starve_sub_above_fps = Some(15);
    let mut tuner = Script::new(vec![]);
    tuner.initial.main = Some(wide_fast_main());
    run_tuned(&mut hw, &mut tuner, 1500).unwrap();
    let (_, main) = hw.enc_specs.iter().rfind(|(i, _)| *i == 0).unwrap();
    assert_eq!((main.dim.w, main.fps, main.gop), (2592, 15, 15));
    assert!(
        tuner
            .reports
            .iter()
            .all(|r| matches!(r, Tuned::Main { refused: None, .. } | Tuned::Audio { .. })),
        "{:?}",
        tuner.reports
    );
}

#[test]
fn the_plain_graph_caps_a_live_change_and_reports_what_runs() {
    let mut hw = Fake::default();
    hw.starve_sub_above_fps = Some(15);
    let mut tuner = Script::new(vec![(
        100,
        MediaTuning {
            main: Some(wide_fast_main()),
            ..Default::default()
        },
    )]);
    run_tuned(&mut hw, &mut tuner, 1500).unwrap();
    assert!(matches!(
        tuner.reports.last(),
        Some(Tuned::Main { applied, refused: None, at_start: false, .. })
            if applied.fps == PLAIN_MAX_FPS && applied.dim.w == 2592
    ));
}

#[test]
fn with_3d_noise_reduction_a_wide_main_stream_keeps_30_fps() {
    let mut hw = Fake::default();
    let mut tuner = denoising(full_main(30));
    run_tuned(&mut hw, &mut tuner, 30).expect("runs");
    let (_, main) = hw.enc_specs.iter().find(|(i, _)| *i == 0).unwrap();
    assert_eq!(main.fps, 30);
}

#[test]
fn a_held_back_start_runs_plain_and_still_reports_when_it_has_proven_itself() {
    let mut hw = Fake::default();
    let mut tuner = Script::new(vec![]);
    tuner.initial.main = Some(full_main(15));
    // Something is held back: the tuner took it out of the wish and waits to hear that this graph works.
    tuner.on_trial = true;
    run_tuned(&mut hw, &mut tuner, 18_500).expect("runs");
    assert_eq!(count(&hw, "videoproc_set_ref_out"), 0, "the plain graph");
    assert_eq!(tuner.proven, 1);
}

#[test]
fn a_sustainable_main_change_survives_probation() {
    let mut hw = Fake::default();
    hw.starve_sub_above_fps = Some(15);
    let mut tuner = Script::new(vec![(
        100,
        MediaTuning {
            audio: None,
            main: Some(MainStream {
                fps: 15,
                ..fast_main()
            }),
            ..Default::default()
        },
    )]);
    run_tuned(&mut hw, &mut tuner, 2500).unwrap();
    assert!(matches!(
        tuner.reports.last(),
        Some(Tuned::Main { applied, refused: None, .. }) if applied.fps == 15 && applied.dim.w == 1280
    ));
}

fn count(hw: &Fake, call: &str) -> usize {
    hw.calls.iter().filter(|c| **c == call).count()
}

#[test]
fn snapshots_are_the_next_picture_of_the_running_jpeg_path() {
    let mut hw = Fake::default();
    let mut tuner = Script::snapshots_at(&[3, 60]);
    let frames = run_tuned(&mut hw, &mut tuner, 120).expect("media");
    assert_eq!(tuner.snapshots.len(), 2);
    for shot in &tuner.snapshots {
        assert!(
            shot.as_ref().is_ok_and(|j| j.starts_with(&[0xff, 0xd8])),
            "{shot:?}"
        );
    }
    assert!(
        frames.iter().all(|f| f.stream < 2),
        "no JPEG reaches the video consumer"
    );
    assert_eq!(hw.jpegs, [(2, hdal::Dim { w: 1280, h: 960 }, 70)]);
    // Started once with the stream, stopped once with the graph.
    assert_eq!(count(&hw, "videoenc_start"), 3);
    assert_eq!(count(&hw, "videoenc_stop"), 3);
    assert!(hw.running.is_empty());
}

#[test]
fn a_refused_snapshot_path_keeps_video_and_refuses_snapshots() {
    let mut hw = Fake::failing(Step::VideoencConfigureJpeg, -35);
    let mut tuner = Script::snapshots_at(&[3]);
    let frames = run_tuned(&mut hw, &mut tuner, 40).expect("video still runs");
    assert!(frames.iter().any(|f| f.stream == 0) && frames.iter().any(|f| f.stream == 1));
    assert!(matches!(tuner.snapshots.as_slice(), [Err(_)]));
    // What was opened of the snapshot path is closed with the graph.
    assert_eq!(count(&hw, "videoenc_close"), 3);
    assert_eq!(count(&hw, "videoproc_close"), 4);
}

#[test]
fn a_silent_jpeg_encoder_refuses_the_wait_and_video_runs_on() {
    let control = std::sync::Arc::new(hdal::fake::Control::default());
    control
        .muted
        .store(1 << 2, std::sync::atomic::Ordering::Release);
    let mut hw = Fake::default();
    hw.control = Some(control);
    let mut tuner = Script::snapshots_at(&[3]);
    let frames = run_tuned(&mut hw, &mut tuner, 400).expect("media");
    assert!(matches!(tuner.snapshots.as_slice(), [Err(_)]));
    assert!(frames.iter().any(|f| f.stream == 0 && f.pts_us > 2_000_000));
}

#[test]
fn a_failing_jpeg_encoder_turns_snapshots_off_and_video_runs_on() {
    // The first receive of the loop is the snapshot encoder's.
    let mut hw = Fake::default().failing_nth(Step::VideoencRecv, 1, -5);
    let mut tuner = Script::snapshots_at(&[3]);
    let frames = run_tuned(&mut hw, &mut tuner, 40).expect("video is not a snapshot's casualty");
    assert!(frames.iter().any(|f| f.stream == 0) && frames.iter().any(|f| f.stream == 1));
    assert!(matches!(tuner.snapshots.as_slice(), [Err(_)]));
}

fn full_main(fps: u32) -> MainStream {
    MainStream {
        fps,
        ..wide_fast_main()
    }
}

/// A tuner that builds the graph with 3D noise reduction and the given main stream.
fn denoising(main: MainStream) -> Script {
    let mut tuner = Script::new(vec![]);
    tuner.initial.main = Some(main);
    tuner.initial.graph = Some(DENOISE);
    tuner
}

const DENOISE: GraphWish = GraphWish {
    hdr: false,
    denoise: true,
    direct: false,
};
const HDR: GraphWish = GraphWish {
    hdr: true,
    denoise: false,
    direct: false,
};

#[test]
fn denoise_makes_the_main_output_the_compressed_reference_that_the_main_encoder_reads() {
    let mut hw = Fake::default();
    let mut tuner = denoising(full_main(15));
    let frames = run_tuned(&mut hw, &mut tuner, 60).expect("runs");
    assert!(hw.denoise_allowed);
    // Per-output pools, smallest first: one pool of identical blocks would leave none for the sub stream.
    assert_eq!(hw.pools, PipelineConfig::e1_zoom().denoise_pools);
    assert!(hw.pools.windows(2).all(|w| w[0].blk_size < w[1].blk_size));
    // Output 0 is the whole sensor frame, the reference, and no plain output 0 is configured.
    assert_eq!(hw.ref_out, Some((0, hdal::Dim { w: 2592, h: 1944 })));
    assert_eq!(hw.denoise_ref, Some(0));
    assert!(
        hw.proc_out.iter().all(|(out, _, _)| *out != 0),
        "{:?}",
        hw.proc_out
    );
    // The main encoder takes the 30 fps compressed frames at its 15 fps; the sub stream is plain.
    let (_, main) = hw.enc_specs.iter().find(|(i, _)| *i == 0).unwrap();
    assert_eq!((main.dim.w, main.fps, main.src_fps), (2592, 15, Some(30)));
    let (_, sub) = hw.enc_specs.iter().find(|(i, _)| *i == 1).unwrap();
    assert_eq!(sub.src_fps, None);
    // Order: the reference is switched on after everything is configured and bound, before anything starts.
    let calls: Vec<&str> = hw
        .calls
        .iter()
        .copied()
        .filter(|c| *c != "videoenc_recv")
        .collect();
    let at = |name: &str| calls.iter().position(|c| *c == name).unwrap();
    assert!(at("videoproc_set_ref_out") < at("videoenc_configure"));
    assert!(at("bind_proc_enc") < at("videoproc_enable_3dnr"));
    assert!(at("videoproc_enable_3dnr") < at("videoenc_start"));
    assert!(frames.iter().any(|f| f.stream == 0) && frames.iter().any(|f| f.stream == 1));
}

#[test]
fn denoise_needs_the_full_size_main_stream_and_otherwise_the_graph_is_plain() {
    let mut hw = Fake::default();
    let mut tuner = denoising(MainStream {
        dim: hdal::Dim { w: 1920, h: 1440 },
        ..full_main(15)
    });
    run_tuned(&mut hw, &mut tuner, 20).expect("runs");
    assert!(!hw.denoise_allowed);
    assert_eq!(hw.pools, [PipelineConfig::e1_zoom().cap.pool]);
    assert_eq!(hw.ref_out, None);
    assert_eq!(hw.denoise_ref, None);
    assert!(hw.enc_specs.iter().all(|(_, s)| s.src_fps.is_none()));
    assert_eq!(count(&hw, "videoproc_set_ref_out"), 0);
}

#[test]
fn a_setting_that_is_off_builds_the_plain_graph() {
    let mut hw = Fake::default();
    let mut tuner = Script::new(vec![]);
    tuner.initial.main = Some(full_main(15));
    run_tuned(&mut hw, &mut tuner, 20).expect("runs");
    assert!(!hw.denoise_allowed);
    assert_eq!(hw.ref_out, None);
}

#[test]
fn with_denoise_a_smaller_main_stream_rebuilds_without_it_and_full_size_brings_it_back() {
    let mut hw = Fake::default();
    let mut tuner = denoising(full_main(15));
    let main = |m| MediaTuning {
        main: Some(m),
        ..Default::default()
    };
    tuner.requests = vec![(20, main(small())), (60, main(full_main(15)))];
    let frames = run_tuned(&mut hw, &mut tuner, 400).expect("runs");
    assert_eq!(count(&hw, "common_init"), 3, "built three times");
    assert_eq!(count(&hw, "videoproc_set_ref_out"), 2, "first and last");
    assert_eq!(count(&hw, "videoenc_retune"), 0);
    let ran: Vec<_> = tuner
        .reports
        .iter()
        .filter_map(|r| match r {
            Tuned::Main {
                applied, refused, ..
            } => Some((applied.dim.w, refused.is_some())),
            Tuned::Audio { .. } => None,
        })
        .collect();
    assert_eq!(ran, [(2592, false), (small().dim.w, false), (2592, false)]);
    assert!(frames.iter().filter(|f| f.stream == 0).count() > 10);
}

#[test]
fn a_wish_that_gives_the_same_graph_does_not_rebuild_it() {
    let mut hw = Fake::default();
    let mut tuner = Script::new(vec![]);
    tuner.initial.main = Some(small());
    // Noise reduction cannot run with this size, so asking for it changes nothing.
    tuner.requests = vec![(
        20,
        MediaTuning {
            graph: Some(DENOISE),
            ..Default::default()
        },
    )];
    run_tuned(&mut hw, &mut tuner, 100).expect("runs");
    assert_eq!(count(&hw, "common_init"), 1);
}

#[test]
fn snapshots_stop_with_hdr_and_noise_reduction_and_come_back_after_it() {
    let mut hw = Fake::default();
    let mut tuner = Script::snapshots_at(&[10, 60, 120]);
    tuner.initial.main = Some(full_main(15));
    let wish = |graph| MediaTuning {
        graph: Some(graph),
        ..Default::default()
    };
    let both = GraphWish {
        denoise: true,
        ..HDR
    };
    tuner.requests = vec![(40, wish(both)), (100, wish(DENOISE))];
    run_tuned(&mut hw, &mut tuner, 600).expect("runs");
    let got: Vec<_> = tuner.snapshots.iter().map(Result::is_ok).collect();
    assert_eq!(got, [true, false, true], "{:?}", tuner.snapshots);
}

#[test]
fn hdr_with_noise_reduction_has_no_direct_capture() {
    let both = GraphWish {
        hdr: true,
        denoise: true,
        direct: true,
    };
    assert!(!both.shape(true).direct);
    assert!(both.shape(false).direct, "no noise reduction at this size");
    assert!(GraphWish { hdr: false, ..both }.shape(true).direct);
}

#[test]
fn a_frame_rate_change_with_denoise_restarts_only_the_encoder() {
    let mut hw = Fake::default();
    let mut tuner = denoising(full_main(15));
    tuner.requests = vec![(
        20,
        MediaTuning {
            main: Some(full_main(10)),
            ..Default::default()
        },
    )];
    run_tuned(&mut hw, &mut tuner, 120).expect("runs");
    let (_, main) = hw.enc_specs.iter().rfind(|(i, _)| *i == 0).unwrap();
    assert_eq!((main.fps, main.src_fps), (10, Some(30)));
    // The reference output keeps running: only teardown stops the two outputs and the JPEG output.
    assert_eq!(count(&hw, "videoproc_stop"), 3);
    assert_eq!(count(&hw, "videoenc_retune"), 1);
    assert!(tuner.reports.iter().any(|r| matches!(
        r,
        Tuned::Main { applied, refused: None, .. } if applied.fps == 10
    )));
}

#[test]
fn a_refused_reference_configuration_fails_the_start_it_never_stalls_video() {
    for step in [
        Step::VideoprocSetRefOut,
        Step::VideoprocEnable3dnr,
        Step::VideoprocSetDevConfig,
    ] {
        let mut hw = Fake::failing(step, -22);
        let mut tuner = denoising(full_main(15));
        let err = run_tuned(&mut hw, &mut tuner, 20).expect_err("start fails");
        assert_eq!(err.primary.step, step);
        // The graph was torn down in full.
        assert_eq!(count(&hw, "common_uninit"), 1, "{step:?}");
    }
}

#[test]
fn a_trial_is_proven_after_three_minutes_of_both_streams() {
    let mut hw = Fake::default();
    let mut tuner = denoising(full_main(15));
    // Each loop turn takes at least 10 ms of the fake's clock.
    run_tuned(&mut hw, &mut tuner, 18_500).expect("runs");
    assert_eq!(tuner.proven, 1);
    // A graph without 3D noise reduction has no trial.
    let mut hw = Fake::default();
    let mut tuner = Script::new(vec![]);
    run_tuned(&mut hw, &mut tuner, 18_500).expect("runs");
    assert_eq!(tuner.proven, 0);
}

#[test]
fn a_silent_stream_keeps_the_trial_from_being_proven() {
    let mut hw = Fake::default();
    hw.starve_sub_above_fps = Some(10);
    let mut tuner = denoising(full_main(15));
    run_tuned(&mut hw, &mut tuner, 18_500).expect("runs");
    assert_eq!(tuner.proven, 0);
}

fn gradual(fps: u32) -> MainStream {
    MainStream {
        codec: hdal::enc::Codec::H264,
        dim: hdal::Dim { w: 1920, h: 1440 },
        bitrate_bps: 1_024_000,
        fps,
        gdr: true,
        slices: false,
        tuning: hdal::enc::Tuning::default(),
    }
}

#[test]
fn gradual_refresh_asks_the_encoder_for_rows_per_frame_and_a_long_key_frame_interval() {
    let mut hw = Fake::default();
    let mut tuner = Script::new(vec![]);
    tuner.initial.main = Some(gradual(15));
    run_tuned(&mut hw, &mut tuner, 20).expect("runs");
    let (_, main) = hw.enc_specs.iter().find(|(i, _)| *i == 0).unwrap();
    // 1440 lines are 90 macroblock rows, refreshed over 15 frames: 6 rows a frame.
    assert_eq!(
        main.gdr,
        Some(hdal::enc::Gdr {
            period: 15,
            rows: 6
        })
    );
    assert_eq!(main.gop, 15 * GDR_GOP_SECONDS);
    // The sub stream keeps its key frame every second.
    let (_, sub) = hw.enc_specs.iter().find(|(i, _)| *i == 1).unwrap();
    assert_eq!((sub.gdr, sub.gop), (None, 10));
    assert!(
        tuner
            .reports
            .iter()
            .any(|r| matches!(r, Tuned::Main { applied, .. } if applied.gdr))
    );
}

#[test]
fn the_rows_per_frame_cover_the_picture_within_one_cycle() {
    for (h, fps) in [
        (1944u32, 15u32),
        (1440, 15),
        (960, 10),
        (1944, 30),
        (1440, 5),
    ] {
        let g = hdal::enc::Gdr::per_second(hdal::Dim { w: 4 * h / 3, h }, fps);
        assert_eq!(g.period, fps);
        assert!(
            g.rows >= 1 && g.rows * g.period >= h.div_ceil(16),
            "{h} lines at {fps} fps: {g:?}"
        );
        assert!(
            (g.rows - 1) * g.period < h.div_ceil(16),
            "no more rows than needed: {g:?}"
        );
    }
}

/// `(starts, stops)` of encoders in a run of the scripted tuner.
fn encoder_cycles(main: Option<MainStream>, joins: &[usize], polls: usize) -> (usize, usize) {
    let mut hw = Fake::default();
    let mut tuner = Script::new(vec![]);
    tuner.initial.main = main;
    tuner.viewer_joins_at = joins.to_vec();
    run_tuned(&mut hw, &mut tuner, polls).expect("runs");
    (count(&hw, "videoenc_start"), count(&hw, "videoenc_stop"))
}

#[test]
fn a_joining_viewer_gets_a_key_frame_by_a_restart_of_the_main_encoder_with_gradual_refresh() {
    let (starts, stops) = encoder_cycles(Some(gradual(15)), &[], 80);
    assert_eq!(
        encoder_cycles(Some(gradual(15)), &[30], 80),
        (starts + 1, stops + 1),
        "one stop and one start more"
    );
}

#[test]
fn key_frame_requests_are_rate_limited_and_not_lost() {
    let (starts, stops) = encoder_cycles(Some(gradual(15)), &[], 400);
    // Three viewers within a few loop turns: the first is served at once, the others share one later restart.
    assert_eq!(
        encoder_cycles(Some(gradual(15)), &[30, 31, 32], 400),
        (starts + 2, stops + 2)
    );
}

#[test]
fn without_gradual_refresh_a_joining_viewer_changes_nothing() {
    let plain = encoder_cycles(
        Some(MainStream {
            gdr: false,
            ..gradual(15)
        }),
        &[],
        80,
    );
    assert_eq!(
        encoder_cycles(
            Some(MainStream {
                gdr: false,
                ..gradual(15)
            }),
            &[30],
            80
        ),
        plain
    );
}

#[test]
fn gradual_refresh_switches_live_by_restarting_only_the_main_path() {
    let mut hw = Fake::default();
    let mut tuner = Script::new(vec![(
        20,
        MediaTuning {
            main: Some(gradual(15)),
            ..Default::default()
        },
    )]);
    tuner.initial.main = Some(MainStream {
        gdr: false,
        ..gradual(15)
    });
    run_tuned(&mut hw, &mut tuner, 100).expect("runs");
    let (_, main) = hw.enc_specs.iter().rfind(|(i, _)| *i == 0).unwrap();
    assert_eq!((main.gdr.is_some(), main.gop), (true, 120));
    assert_eq!(count(&hw, "videoenc_retune"), 1);
    assert!(
        tuner
            .reports
            .iter()
            .any(|r| matches!(r, Tuned::Main { applied, refused: None, .. } if applied.gdr))
    );
    // And back: the encoder is told it is off, not left on.
    let mut hw = Fake::default();
    let mut tuner = Script::new(vec![(
        20,
        MediaTuning {
            main: Some(MainStream {
                gdr: false,
                ..gradual(15)
            }),
            ..Default::default()
        },
    )]);
    tuner.initial.main = Some(gradual(15));
    run_tuned(&mut hw, &mut tuner, 100).expect("runs");
    let (_, main) = hw.enc_specs.iter().rfind(|(i, _)| *i == 0).unwrap();
    assert_eq!((main.gdr, main.gop), (None, 15));
}

#[test]
fn gradual_refresh_works_with_3d_noise_reduction_too() {
    let mut hw = Fake::default();
    let mut tuner = denoising(MainStream {
        gdr: true,
        ..full_main(15)
    });
    run_tuned(&mut hw, &mut tuner, 30).expect("runs");
    let (_, main) = hw.enc_specs.iter().find(|(i, _)| *i == 0).unwrap();
    assert_eq!((main.src_fps, main.gdr.is_some()), (Some(30), true));
}

#[test]
fn slice_split_cuts_only_the_main_stream_into_eight_row_slices() {
    let mut hw = Fake::default();
    let mut tuner = Script::new(vec![]);
    tuner.initial.main = Some(MainStream {
        slices: true,
        gdr: false,
        ..gradual(15)
    });
    run_tuned(&mut hw, &mut tuner, 20).expect("runs");
    let (_, main) = hw.enc_specs.iter().find(|(i, _)| *i == 0).unwrap();
    assert_eq!(main.slice_rows, Some(SLICE_ROWS));
    let (_, sub) = hw.enc_specs.iter().find(|(i, _)| *i == 1).unwrap();
    assert_eq!(sub.slice_rows, None);
    assert!(
        tuner
            .reports
            .iter()
            .any(|r| matches!(r, Tuned::Main { applied, .. } if applied.slices))
    );
}

#[test]
fn slice_split_switches_live_both_ways() {
    for (from, to) in [(false, true), (true, false)] {
        let start = MainStream {
            slices: from,
            gdr: false,
            ..gradual(15)
        };
        let mut hw = Fake::default();
        let mut tuner = Script::new(vec![(
            20,
            MediaTuning {
                main: Some(MainStream {
                    slices: to,
                    ..start
                }),
                ..Default::default()
            },
        )]);
        tuner.initial.main = Some(start);
        run_tuned(&mut hw, &mut tuner, 100).expect("runs");
        let (_, main) = hw.enc_specs.iter().rfind(|(i, _)| *i == 0).unwrap();
        assert_eq!(main.slice_rows, to.then_some(SLICE_ROWS), "{from} -> {to}");
        assert_eq!(count(&hw, "videoenc_retune"), 1);
    }
}

#[test]
fn slice_split_and_gradual_refresh_and_3d_noise_reduction_combine() {
    let mut hw = Fake::default();
    let mut tuner = denoising(MainStream {
        gdr: true,
        slices: true,
        ..full_main(15)
    });
    run_tuned(&mut hw, &mut tuner, 30).expect("runs");
    let (_, main) = hw.enc_specs.iter().find(|(i, _)| *i == 0).unwrap();
    assert_eq!(
        (main.src_fps, main.gdr.is_some(), main.slice_rows),
        (Some(30), true, Some(SLICE_ROWS))
    );
}

fn h265(m: MainStream) -> MainStream {
    MainStream {
        codec: hdal::enc::Codec::H265,
        ..m
    }
}

#[test]
fn h265_counts_slice_and_refresh_rows_in_64_line_units() {
    // H.265 rows are coding tree units of 64 lines, a quarter of the 16-line macroblock rows of H.264: the same
    // slice height is 2 rows instead of 8 (16 slices at 2592x1944 either way), and the 30 refresh steps of a
    // 1944-line picture need 2 rows a frame instead of 5.
    let full = MainStream {
        gdr: true,
        slices: true,
        ..full_main(30)
    };
    let a = full.spec();
    let b = h265(full).spec();
    assert_eq!((a.codec, a.slice_rows), (hdal::enc::Codec::H264, Some(8)));
    assert_eq!((b.codec, b.slice_rows), (hdal::enc::Codec::H265, Some(2)));
    assert_eq!(a.gdr.map(|g| g.rows), Some(5)); // ceil(ceil(1944 / 16) / 30)
    assert_eq!(b.gdr.map(|g| g.rows), Some(2)); // ceil(ceil(1944 / 64) / 30)
    assert_eq!(MainStream::of(&b), h265(full));
}

#[test]
fn the_codec_switches_live_both_ways_by_restarting_only_the_main_path() {
    for (from, to) in [
        (hdal::enc::Codec::H264, hdal::enc::Codec::H265),
        (hdal::enc::Codec::H265, hdal::enc::Codec::H264),
    ] {
        let start = MainStream {
            codec: from,
            gdr: false,
            ..gradual(15)
        };
        let mut hw = Fake::default();
        let mut tuner = Script::new(vec![(
            20,
            MediaTuning {
                main: Some(MainStream { codec: to, ..start }),
                ..Default::default()
            },
        )]);
        tuner.initial.main = Some(start);
        run_tuned(&mut hw, &mut tuner, 100).expect("runs");
        let (_, main) = hw.enc_specs.iter().rfind(|(i, _)| *i == 0).unwrap();
        assert_eq!(main.codec, to, "{from:?} -> {to:?}");
        let (_, sub) = hw.enc_specs.iter().rfind(|(i, _)| *i == 1).unwrap();
        assert_eq!(
            sub.codec,
            hdal::enc::Codec::H264,
            "the sub stream stays H.264"
        );
        assert_eq!(count(&hw, "videoenc_retune"), 1);
        assert!(tuner.reports.iter().any(
            |r| matches!(r, Tuned::Main { applied, refused: None, .. } if applied.codec == to)
        ));
    }
}

#[test]
fn h265_combines_with_3d_noise_reduction_gradual_refresh_and_slices() {
    let mut hw = Fake::default();
    let mut tuner = denoising(h265(MainStream {
        gdr: true,
        slices: true,
        ..full_main(30)
    }));
    run_tuned(&mut hw, &mut tuner, 30).expect("runs");
    let (_, main) = hw.enc_specs.iter().find(|(i, _)| *i == 0).unwrap();
    assert_eq!(
        (
            main.codec,
            main.src_fps,
            main.gdr.is_some(),
            main.slice_rows
        ),
        (hdal::enc::Codec::H265, Some(30), true, Some(2))
    );
}

#[test]
fn rate_control_settings_reach_the_main_encoder_and_a_retune_changes_them_live() {
    use hdal::enc::{Aq, RateMode, Tuning};
    let mut hw = Fake::default();
    let vbr = Tuning {
        mode: RateMode::Vbr,
        max_qp: 40,
        aq: Some(Aq {
            i_str: 6,
            ..Aq::DRIVER
        }),
        ..Tuning::default()
    };
    let mut tuner = Script::new(vec![]);
    tuner.initial.main = Some(MainStream {
        tuning: vbr,
        ..fast_main()
    });
    run_tuned(&mut hw, &mut tuner, 20).expect("runs");
    let (_, main) = hw.enc_specs.iter().find(|(i, _)| *i == 0).unwrap();
    assert_eq!(main.tuning, vbr);
    // The sub stream is untouched: constant bitrate, the driver's quality parameters.
    let (_, sub) = hw.enc_specs.iter().find(|(i, _)| *i == 1).unwrap();
    assert_eq!(sub.tuning, Tuning::default());
    // `MainStream::of` reads the same back, so an applied stream reports what runs.
    assert_eq!(MainStream::of(main).tuning, vbr);
}

fn hdr_tuner(main: MainStream) -> Script {
    let mut tuner = Script::new(vec![]);
    tuner.initial.main = Some(main);
    tuner.initial.graph = Some(HDR);
    tuner
}

#[test]
fn hdr_builds_the_plain_graph_with_its_own_pools_and_a_main_stream_it_can_hold() {
    let mut hw = Fake::default();
    // The full size at 30 fps is more than the HDR graph holds: 1920x1440 at 15 fps runs instead.
    let mut tuner = hdr_tuner(full_main(30));
    let frames = run_tuned(&mut hw, &mut tuner, 40).expect("runs");
    assert_eq!(hw.pools, PipelineConfig::e1_zoom().hdr_pools);
    assert!(!hw.denoise_allowed);
    assert_eq!(hw.ref_out, None);
    let (_, main) = hw.enc_specs.iter().find(|(i, _)| *i == 0).unwrap();
    assert_eq!((main.dim.w, main.dim.h, main.fps), (1920, 1440, 15));
    assert!(frames.iter().any(|f| f.stream == 0) && frames.iter().any(|f| f.stream == 1));
    // It is a start on trial: the proven report comes after the trial window.
    assert!(matches!(
        tuner.reports.first(),
        Some(Tuned::Main { at_start: true, .. })
    ));
}

#[test]
fn a_live_request_in_the_hdr_graph_is_held_to_what_it_can_run() {
    let mut hw = Fake::default();
    let want = MainStream {
        dim: hdal::Dim { w: 2592, h: 1944 },
        fps: 25,
        ..small()
    };
    let mut tuner = hdr_tuner(small());
    tuner.requests = vec![(
        5,
        MediaTuning {
            main: Some(want),
            ..Default::default()
        },
    )];
    run_tuned(&mut hw, &mut tuner, 30).expect("runs");
    let Some(Tuned::Main { applied, .. }) = tuner.reports.last() else {
        panic!("{:?}", tuner.reports)
    };
    assert_eq!((applied.dim.w, applied.fps), (1920, 15));
}

#[test]
fn without_hdr_the_graph_does_not_use_the_hdr_pools() {
    let mut hw = Fake::default();
    let mut tuner = Script::new(vec![]);
    tuner.initial.main = Some(small());
    run_tuned(&mut hw, &mut tuner, 20).expect("runs");
    assert_ne!(hw.pools, PipelineConfig::e1_zoom().hdr_pools);
}

#[test]
fn a_request_for_hdr_tears_the_graph_down_and_builds_it_again_with_the_hdr_pools_and_back() {
    let mut hw = Fake::default();
    let mut tuner = Script::new(vec![]);
    tuner.initial.main = Some(small());
    tuner.requests = vec![
        (
            10,
            MediaTuning {
                graph: Some(HDR),
                ..Default::default()
            },
        ),
        (
            40,
            MediaTuning {
                graph: Some(GraphWish::default()),
                ..Default::default()
            },
        ),
    ];
    let frames = run_tuned(&mut hw, &mut tuner, 400).expect("runs");
    assert_eq!(count(&hw, "common_init"), 3, "built three times");
    assert_eq!(count(&hw, "common_uninit"), 3);
    assert_eq!(count(&hw, "audio_cap_start"), 3);
    assert_eq!(count(&hw, "audio_cap_stop"), 3);
    assert_eq!(count(&hw, "audio_out_start"), 3);
    // Frames flow after each build.
    assert!(frames.iter().filter(|f| f.stream == 0).count() > 3);
    // The last graph is the plain one again.
    assert_ne!(hw.pools, PipelineConfig::e1_zoom().hdr_pools);
    let reports: Vec<_> = tuner
        .reports
        .iter()
        .filter(|t| matches!(t, Tuned::Main { at_start: true, .. }))
        .collect();
    assert_eq!(
        reports.len(),
        3,
        "each build reports the main stream it runs"
    );
}

#[test]
fn direct_mode_drops_the_raw_pool_and_adds_one_for_the_small_blocks() {
    let sizes = |p: &[MemPool]| {
        p.iter()
            .map(|p| (p.blk_size, p.blk_cnt))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        sizes(&direct_pools(&denoise_pools(), true, false)),
        [(16_384, 4), (480_000, 3), (1_900_000, 2), (5_800_000, 2)]
    );
    assert_eq!(
        sizes(&direct_pools(&hdr_pools(), false, true)),
        [(16_384, 4), (7_558_272, 3), (1_900_000, 2)]
    );
    let single = [PipelineConfig::e1_zoom().cap.pool];
    assert_eq!(
        sizes(&direct_pools(&single, false, false)),
        [(16_384, 4), (480_000, 3), (1_900_000, 2), (7_558_272, 3)]
    );
}

#[test]
fn hdr_with_noise_reduction_caps_the_frame_rate_and_the_bitrate_only() {
    let asked = MainStream {
        fps: 30,
        bitrate_bps: 8_192_000,
        dim: MAIN_SIZES[0],
        ..MainStream::of(&PipelineConfig::e1_zoom().streams[0])
    }
    .spec();
    let runs = hdr_denoise_main(asked);
    assert_eq!(
        (runs.dim, runs.fps, runs.bitrate_bps),
        (MAIN_SIZES[0], 10, 6_144_000)
    );
    assert_eq!(hdr_denoise_main(runs), runs);
}
