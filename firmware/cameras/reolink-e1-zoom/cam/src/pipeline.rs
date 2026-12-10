//! The capture → videoproc → two H.264 encoders graph, plus a slow JPEG encoder for snapshots: built
//! from a config, run, and torn down in reverse whatever fails. All hardware access goes through the `hdal` backend traits.

use std::io::Write;

use hdal::audio::Tuning;
use hdal::enc::{Codec, EncBackend, EncFrame, EncSpec};
use hdal::{Backend, Dim, Error, MemPool, PathId, ProbeConfig, Step};

use crate::annexb::{AnnexB, Stats};

/// The 4:3 full-sensor-frame sizes the main stream may use (never a crop: videoproc scales the whole
/// 2592×1944 frame).
pub const MAIN_SIZES: [Dim; 3] = [
    Dim { w: 2592, h: 1944 },
    Dim { w: 1920, h: 1440 },
    Dim { w: 1280, h: 960 },
];
/// Top of the main bitrate range; the encoder ring is sized for it at startup so a raise never re-opens.
pub const MAIN_MAX_BITRATE: u32 = 8_192_000;

/// Main and sub, in `streams` order: proc output `i` feeds encoder `i`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PipelineConfig {
    pub cap: ProbeConfig,
    pub streams: [EncSpec; 2],
    /// Largest size and bitrate each encoder may later be retuned to (its path config).
    pub envelopes: [EncSpec; 2],
    /// Snapshots: proc output 2 feeds JPEG encoder 2 at this size, [`SNAPSHOT_FPS`] pictures a second
    /// while the camera streams; a wanted snapshot is the next picture.
    pub snapshot: Option<Dim>,
    /// The memory pools of the graph with 3D noise reduction, in the order the driver searches them. One
    /// pool of identical blocks cannot serve it: the raw capture frames and the compressed reference frames
    /// would take every block and leave none for the sub stream and the snapshots.
    pub denoise_pools: Vec<MemPool>,
    /// Experiment only (`CAM_DIAG_POOL`): the pools of the plain graph, when not empty, in place of the one capture pool.
    pub plain_pools: Vec<MemPool>,
    /// The memory pools of the HDR graph: its two-plane raw input would take every block of a shared pool and leave
    /// the processor none for its outputs.
    pub hdr_pools: Vec<MemPool>,
}

/// Main-stream parameters that may change while the graph runs. The GOP follows the frame rate (one
/// key frame per second).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MainStream {
    /// H.264 or H.265. The encoder takes either at any size, rate and bitrate here, with 3D noise reduction,
    /// gradual refresh and slices; H.265 needs about half the bitrate for the same picture [V].
    pub codec: Codec,
    pub dim: Dim,
    pub bitrate_bps: u32,
    pub fps: u32,
    /// Gradual decoder refresh instead of a key frame every second: no key-frame spike on the network. New
    /// viewers get their key frame on request, and one more comes every [`GDR_GOP_SECONDS`].
    pub gdr: bool,
    /// Each frame cut into slices of [`SLICE_ROWS`] macroblock rows: a lost packet damages its slice only.
    pub slices: bool,
    /// Rate control and picture quality of the encoder (constant bitrate and the driver's defaults unless set).
    pub tuning: hdal::enc::Tuning,
}

/// Macroblock rows per slice with slice split on: 16 slices a frame at 2592x1944, 12 at 1920x1440, 8 at 1280x960.
/// The size measured on the camera ([`MainStream::slices`]). H.265 counts coding tree unit rows of 64 lines instead
/// of 16, so it gets a quarter of the rows for the same slice height (see [`MainStream::spec`]).
pub const SLICE_ROWS: u32 = 8;

/// With gradual decoder refresh the encoder still makes a full key frame this often (seconds): the encoder takes no
/// interval of 0 (`HD_RESULT -2` [V]), and recorders that cut at key frames need some.
pub const GDR_GOP_SECONDS: u32 = 8;
/// The graph without 3D noise reduction gives every processor output one pool of four sensor-size buffers, and a
/// main stream wider than this above [`PLAIN_MAX_FPS`] keeps them all busy until the sub stream stops [V].
const PLAIN_UNCAPPED_WIDTH: u32 = 1280;
pub const PLAIN_MAX_FPS: u32 = 15;

/// `spec` as the plain graph can run it: [`PLAIN_MAX_FPS`] at most for a wide main stream.
fn plain_graph_main(spec: EncSpec) -> EncSpec {
    if spec.dim.w <= PLAIN_UNCAPPED_WIDTH || spec.fps <= PLAIN_MAX_FPS {
        return spec;
    }
    MainStream {
        fps: PLAIN_MAX_FPS,
        ..MainStream::of(&spec)
    }
    .spec()
}

/// Key frames asked for on behalf of joining viewers are at least this far apart.
const KEY_REQUEST_GAP_MS: u64 = 1000;

impl MainStream {
    /// Frames between the encoder's own key frames.
    pub fn gop(&self) -> u32 {
        if self.gdr {
            self.fps * GDR_GOP_SECONDS
        } else {
            self.fps
        }
    }

    pub fn spec(&self) -> EncSpec {
        EncSpec {
            codec: self.codec,
            dim: self.dim,
            fps: self.fps,
            bitrate_bps: self.bitrate_bps,
            gop: self.gop(),
            src_fps: None,
            gdr: self
                .gdr
                .then(|| hdal::enc::Gdr::per_second_of(self.codec, self.dim, self.fps)),
            slice_rows: self
                .slices
                .then(|| (SLICE_ROWS * Codec::H264.row_px()).div_ceil(self.codec.row_px())),
            tuning: self.tuning,
        }
    }

    pub fn of(spec: &EncSpec) -> Self {
        Self {
            codec: spec.codec,
            dim: spec.dim,
            bitrate_bps: spec.bitrate_bps,
            fps: spec.fps,
            gdr: spec.gdr.is_some(),
            slices: spec.slice_rows.is_some(),
            tuning: spec.tuning,
        }
    }
}

/// A request to the media thread; absent parts stay as they are.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MediaTuning {
    pub audio: Option<Tuning>,
    pub main: Option<MainStream>,
    /// The features the user wants the graph built with. A change that gives another [`Shape`] rebuilds it.
    pub graph: Option<GraphWish>,
}

/// The features the video graph is asked for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GraphWish {
    /// Two-frame HDR.
    pub hdr: bool,
    /// The video processor's 3D noise reduction.
    pub denoise: bool,
    /// The sensor's lines go straight into the video processor, so no raw frames take up memory.
    pub direct: bool,
}

/// The features a graph is built with: what of a [`GraphWish`] can run together with the main stream's size.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Shape {
    pub hdr: bool,
    pub denoise: bool,
    pub direct: bool,
}

impl GraphWish {
    /// 3D noise reduction needs the full-size main stream (its reference frame must be the processor's input size,
    /// and the main encoder cannot scale). With HDR on top, the processor cannot keep up with the sensor line by
    /// line, so that pair runs without direct capture (`docs/hardware/direct-mode.md`).
    pub fn shape(self, full_size_main: bool) -> Shape {
        let denoise = self.denoise && full_size_main;
        Shape {
            hdr: self.hdr,
            denoise,
            direct: self.direct && !(self.hdr && denoise),
        }
    }
}

/// What runs after startup or a request. `refused` says why the requested values are not the applied ones.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tuned {
    Audio {
        applied: Tuning,
        refused: Option<Error>,
    },
    Main {
        applied: MainStream,
        refused: Option<Error>,
        /// The report is about the stream the camera started with: whatever replaced the persisted values
        /// there runs now but is not saved over them.
        at_start: bool,
        /// How long the main path was stopped (0 at startup).
        restart_ms: u64,
    },
}

/// The settings owner's side of the media thread: persisted values at startup, then latest-wins requests.
pub trait Tuner {
    /// Values to build with; absent parts use the config's stock values.
    fn initial(&mut self) -> MediaTuning;
    /// Polled once per media-loop iteration.
    fn next(&mut self) -> Option<MediaTuning>;
    fn report(&mut self, tuned: Tuned);
    /// Every microphone capture frame's level (dBFS RMS), for homing by ear.
    fn hear(&mut self, _dbfs: f32) {}
    /// Someone waits for a JPEG of the main stream.
    fn snapshot_wanted(&mut self) -> bool {
        false
    }
    /// The JPEG (or why there is none) for everyone waiting.
    fn snapshot_done(&mut self, _result: Result<Vec<u8>, String>) {}
    /// Asked before a graph is built (and again for every request): which of the wished features may run. A feature
    /// that is on trial is recorded here, so that a graph which takes the camera down is not built for ever
    /// (`crate::denoise`). `full_size_main` says whether 3D noise reduction would be used at all.
    fn allow(&mut self, wish: GraphWish, _full_size_main: bool) -> GraphWish {
        wish
    }
    /// The running graph delivered both streams for [`TRIAL_PROVEN_MS`]: what it has on trial has proven itself.
    fn proven(&mut self) {}
    /// A live switch built a new graph and it streams: the ISP started over, so its owner applies the picture
    /// settings (orientation first of all) again.
    fn graph_rebuilt(&mut self) {}
    /// Whether the graph has a feature on trial, to be told through [`Tuner::proven`] once the streams have
    /// delivered long enough.
    fn on_trial(&mut self) -> bool {
        false
    }
    /// A viewer joined the main stream and waits for a key frame. Read (and cleared) only while the main stream
    /// uses gradual decoder refresh, whose key frames are rare.
    fn key_frame_wanted(&mut self) -> bool {
        false
    }
}

/// JPEG quality of snapshots (1–100).
const SNAPSHOT_QUALITY: u32 = 70;
/// The snapshot encoder's rate: a snapshot waits at most one period. It runs all the time because a
/// stopped and restarted JPEG path delivered no picture for about half of the restarts on the camera.
pub const SNAPSHOT_FPS: u32 = 2;
/// A wanted snapshot with no picture this long is refused.
const SNAPSHOT_WAIT_MS: u64 = 1500;
/// The snapshot path's proc output and encoder index.
const SNAPSHOT_SLOT: u32 = 2;
/// How long both streams must keep delivering before a 3D noise reduction trial counts as proven (the
/// runtime's sustained-health window).
pub const TRIAL_PROVEN_MS: u64 = 180_000;

/// Stock values throughout, for the dump, the diagnostic serve and tests that do not tune.
pub struct Untuned;

impl Tuner for Untuned {
    fn initial(&mut self) -> MediaTuning {
        MediaTuning::default()
    }
    fn next(&mut self) -> Option<MediaTuning> {
        None
    }
    fn report(&mut self, _: Tuned) {}
}

/// What the graph with 3D noise reduction holds, as measured in `/proc/hdal/comm/info` [V]: two raw sensor
/// frames (0x605480 bytes each), two compressed full-size frames (0x567f80, the reference's single-buffer
/// mode takes two), the sub stream's 640x480 frames (stock gives them three blocks of 0x70a00) and the
/// snapshot's 1280x960 frames. Smallest first, so a request lands in the smallest block that fits. The total
/// stays within a megabyte of the one 4 x 7.2 MiB pool of the plain graph.
fn denoise_pools() -> Vec<MemPool> {
    vec![
        MemPool {
            blk_size: 480_000,
            blk_cnt: 3,
        },
        MemPool {
            blk_size: 1_900_000,
            blk_cnt: 2,
        },
        MemPool {
            blk_size: 5_800_000,
            blk_cnt: 2,
        },
        MemPool {
            blk_size: 6_400_000,
            blk_cnt: 2,
        },
    ]
}

/// The HDR graph's pools as measured on the camera (`docs/hardware/wdr-and-lens-correction.md`): two compressed
/// two-plane raw frames, three outputs of the 1920x1440 main stream and two of the sub stream and the snapshots,
/// 33.6 MB with the encoder ring in an area of 47.5 MiB. In the order that was measured; without direct capture the
/// main output cannot be bigger than 1920x1440 ([`hdr_graph_main`]).
fn hdr_pools() -> Vec<MemPool> {
    vec![
        MemPool {
            blk_size: 8_600_000,
            blk_cnt: 2,
        },
        MemPool {
            blk_size: 4_200_000,
            blk_cnt: 3,
        },
        MemPool {
            blk_size: 1_900_000,
            blk_cnt: 2,
        },
    ]
}

/// The pools of HDR with 3D noise reduction, which runs without direct capture (the processor cannot keep up with the
/// sensor line by line, `docs/hardware/direct-mode.md`) and so holds two two-plane raw frames (7.57 and 3.84 MB a
/// frame) beside the two compressed reference frames and the sub stream. It leaves about 180 kB of the area free, and
/// only without the snapshot path and with a smaller main encoder ring.
fn hdr_denoise_pools() -> Vec<MemPool> {
    [(480_000, 2), (3_850_000, 2), (5_680_000, 2), (7_580_000, 2)]
        .map(|(blk_size, blk_cnt)| MemPool { blk_size, blk_cnt })
        .to_vec()
}

/// What the main stream of HDR with 3D noise reduction can be: the rate the buffers sustain, and a bitrate its
/// smaller ring is sized for.
pub const HDR_DENOISE_MAX_FPS: u32 = 10;
const HDR_DENOISE_MAX_BITRATE: u32 = 6_144_000;
/// The sensor's rate in that graph. The processor takes only about 20 frames a second there, and the output frame
/// rates are ratios of the sensor's: at 30 the missed frames came off the top, and 10 fps came out as 6.7.
const HDR_DENOISE_SENSOR_FPS: u32 = 20;
/// The main encoder ring of that graph (the driver wants at least 1500 ms).
const HDR_DENOISE_RING_MS: u32 = 1600;

/// `spec` as HDR with 3D noise reduction can run it.
fn hdr_denoise_main(spec: EncSpec) -> EncSpec {
    if spec.fps <= HDR_DENOISE_MAX_FPS && spec.bitrate_bps <= HDR_DENOISE_MAX_BITRATE {
        return spec;
    }
    let main = MainStream::of(&spec);
    MainStream {
        fps: main.fps.min(HDR_DENOISE_MAX_FPS),
        bitrate_bps: main.bitrate_bps.min(HDR_DENOISE_MAX_BITRATE),
        ..main
    }
    .spec()
}

/// The pools of a graph in direct mode (`docs/hardware/direct-mode.md`), made from those of the normal one. No raw
/// frames are written, so their pool goes: the biggest one with 3D noise reduction (two 6.4 MB frames) and with HDR
/// (two 8.6 MB two-plane frames). The capture still asks for a few 14 kB blocks, which get a pool of their own so
/// they do not each occupy a block meant for a picture. The graph with neither has one pool of full frames, which
/// becomes three of them for the processor's output beside the small pictures'.
fn direct_pools(normal: &[MemPool], denoise: bool, hdr: bool) -> Vec<MemPool> {
    let small = MemPool {
        blk_size: 16_384,
        blk_cnt: 4,
    };
    let mut pools = vec![small];
    if hdr || denoise {
        let raw = normal.iter().map(|p| p.blk_size).max().unwrap_or(0);
        pools.extend(normal.iter().copied().filter(|p| p.blk_size != raw));
        if hdr {
            // The room the raw frames leave holds a full-size main output: its blocks (the biggest left) grow.
            if let Some(main) = pools.iter_mut().max_by_key(|p| p.blk_size) {
                main.blk_size = FULL_YUV_BYTES;
            }
        }
    } else {
        pools.extend(denoise_pools().into_iter().take(2));
        pools.extend(normal.iter().map(|p| MemPool { blk_cnt: 3, ..*p }));
    }
    pools
}

/// One full-size picture out of the processor: 2592x1944, 12 bits a pixel.
const FULL_YUV_BYTES: u32 = 2592 * 1944 * 3 / 2;
/// The HDR graph makes one picture from two sensor frames: half the sensor's rate.
pub const HDR_MAX_FPS: u32 = 15;

/// The widest main stream of the HDR graph: the full frame with direct capture, which frees the memory for it.
fn hdr_max_width(direct: bool) -> u32 {
    MAIN_SIZES[if direct { 0 } else { 1 }].w
}

/// `spec` as the HDR graph can run it: at most [`hdr_max_width`] and [`HDR_MAX_FPS`].
fn hdr_graph_main(spec: EncSpec, direct: bool) -> EncSpec {
    let widest = hdr_max_width(direct);
    if spec.dim.w <= widest && spec.fps <= HDR_MAX_FPS {
        return spec;
    }
    MainStream {
        dim: if spec.dim.w > widest {
            MAIN_SIZES[1]
        } else {
            spec.dim
        },
        fps: spec.fps.min(HDR_MAX_FPS),
        ..MainStream::of(&spec)
    }
    .spec()
}

impl PipelineConfig {
    /// The same graph with the sub stream encoded as `codec` under `mode` (its size, frame rate and bitrate stay
    /// stock's; the bitrate is the target of a variable rate control).
    pub fn with_sub(mut self, codec: Codec, mode: hdal::enc::RateMode) -> Self {
        for spec in [&mut self.streams[1], &mut self.envelopes[1]] {
            spec.codec = codec;
            spec.tuning.mode = mode;
        }
        self
    }

    /// The vendor's encoders (`0_0_enc.cfg`, `0_1_enc.cfg`) without its 16:9 crop: main 1920×1440@15
    /// 1024 kbps (the full 4:3 frame, scaled), sub 640×480@10 512 kbps, one-second GOPs, from the full
    /// 2592×1944@30 sensor frame.
    pub fn e1_zoom() -> Self {
        let mut cap = ProbeConfig::os05a10();
        // The camera's `nvtmpp` area is ~47.5 MiB. See docs/hdal-abi.md.
        cap.pool = MemPool {
            blk_size: 2592 * 1944 * 3 / 2,
            blk_cnt: 4,
        };
        let main = EncSpec {
            codec: Codec::H264,
            dim: MAIN_SIZES[1],
            fps: 15,
            bitrate_bps: 1_024_000,
            gop: 15,
            src_fps: None,
            gdr: None,
            slice_rows: None,
            tuning: hdal::enc::Tuning::default(),
        };
        let sub = EncSpec {
            codec: Codec::H264,
            dim: Dim { w: 640, h: 480 },
            fps: 10,
            bitrate_bps: 512_000,
            gop: 10,
            src_fps: None,
            gdr: None,
            slice_rows: None,
            tuning: hdal::enc::Tuning::default(),
        };
        Self {
            cap,
            streams: [main, sub],
            envelopes: [
                EncSpec {
                    dim: MAIN_SIZES[0],
                    bitrate_bps: MAIN_MAX_BITRATE,
                    ..main
                },
                sub,
            ],
            snapshot: Some(MAIN_SIZES[2]),
            denoise_pools: denoise_pools(),
            plain_pools: Vec::new(),
            hdr_pools: hdr_pools(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DumpReport {
    pub elapsed_ms: u64,
    pub streams: [Stats; 2],
}

/// The initiating error and every later teardown failure, in attempted order.
#[derive(Debug)]
pub struct PipelineError {
    pub primary: Error,
    pub cleanup: Vec<Error>,
}

impl std::fmt::Display for PipelineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.primary)?;
        for error in &self.cleanup {
            write!(f, "; cleanup: {error}")?;
        }
        Ok(())
    }
}

impl std::error::Error for PipelineError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.primary)
    }
}

fn complete<T>(
    result: Result<T, Error>,
    cleanup: impl IntoIterator<Item = Error>,
) -> Result<T, PipelineError> {
    let mut cleanup = cleanup.into_iter();
    let primary = match result {
        Err(error) => error,
        Ok(value) => match cleanup.next() {
            Some(error) => error,
            None => return Ok(value),
        },
    };
    Err(PipelineError {
        primary,
        cleanup: cleanup.collect(),
    })
}

/// Everything that was brought up, so a failure at any point unwinds exactly that.
#[derive(Default)]
struct Graph {
    common: bool,
    mem: bool,
    cap_init: bool,
    proc_init: bool,
    enc_init: bool,
    cap_ctrl: Option<PathId>,
    cap_io: Option<PathId>,
    proc_ctrl: Option<PathId>,
    proc_out: Vec<PathId>,
    enc: Vec<PathId>,
    cap_proc_bound: bool,
    /// Proc outputs bound to an encoder.
    enc_bound: Vec<u32>,
    cap_started: bool,
    proc_started: Vec<PathId>,
    enc_started: Vec<PathId>,
    /// What the main encoder runs.
    main: Option<EncSpec>,
    /// Why the requested main stream was replaced by the stock one at build.
    main_refused: Option<Error>,
    jpeg: Jpeg,
    /// 3D noise reduction is on: proc output 0 is the compressed reference path and the main encoder
    /// reads it, so the main stream stays the full sensor frame.
    denoise: bool,
    /// The two-frame HDR graph: its own pools, and a main stream of at most 1920x1440 at 15 fps.
    hdr: bool,
    /// Built in direct mode ([`hdal::set_direct`]), which the teardown order depends on.
    direct: bool,
    cap_dim: Dim,
    cap_fps: u32,
}

/// The snapshot path, opened and bound with the graph and started once the camera streams.
#[derive(Default)]
struct Jpeg {
    proc: Option<PathId>,
    enc: Option<PathId>,
    bound: bool,
    /// Fully configured and bound.
    ready: bool,
    running: bool,
}

impl Graph {
    /// `main` replaces the stock main stream; if the driver refuses it, the stock one is used instead
    /// (recorded in `main_refused`), so a persisted value can never stop the graph from coming up.
    fn build<B: Backend + EncBackend>(
        &mut self,
        hw: &mut B,
        cfg: &PipelineConfig,
        main: Option<&EncSpec>,
        shape: Shape,
        keep_going: &mut dyn FnMut() -> bool,
    ) -> Result<bool, Error> {
        // Record each successful acquisition before observing cancellation again.
        // An in-flight driver call cannot be interrupted; no later call starts after refusal.
        macro_rules! step {
            ($call:expr) => {{
                if !keep_going() {
                    return Ok(false);
                }
                $call?
            }};
        }
        let mut streams = cfg.streams;
        if let Some(m) = main {
            streams[0] = *m;
        }
        // The reference frame must be the processor's input size and the main encoder cannot scale, so
        // only a full-size main stream can have it; anything else runs the plain graph.
        let Shape { hdr, direct, .. } = shape;
        let denoise = shape.denoise && streams[0].dim == cfg.cap.dim;
        self.hdr = hdr;
        self.direct = direct;
        // The capture mode and the way it feeds the processor are global to the driver library. A sensor mode the
        // diagnostic asked for (`--sensor`) is left alone.
        if hdr {
            hdal::set_sensor_override(Some(hdal::SensorOverride::HDR));
        } else if hdal::sensor_override() == Some(hdal::SensorOverride::HDR) {
            hdal::set_sensor_override(None);
        }
        hdal::set_direct(direct);
        let both = hdr && denoise;
        hdal::set_encoder_ring_ms(if both {
            HDR_DENOISE_RING_MS
        } else {
            hdal::ENCODER_RING_DEFAULT_MS
        });
        if both {
            eprintln!("direct capture: off while HDR runs with 3D noise reduction");
            let capped = hdr_denoise_main(streams[0]);
            if capped != streams[0] {
                eprintln!(
                    "main stream: HDR with 3D noise reduction runs at most {HDR_DENOISE_MAX_FPS} fps and {} kbit/s; running {} fps {} kbit/s",
                    HDR_DENOISE_MAX_BITRATE / 1000,
                    capped.fps,
                    capped.bitrate_bps / 1000
                );
                streams[0] = capped;
            }
        } else if hdr {
            let capped = hdr_graph_main(streams[0], self.direct);
            if capped != streams[0] {
                eprintln!(
                    "main stream: HDR runs at most {} wide and {HDR_MAX_FPS} fps; running {}x{} {} fps",
                    hdr_max_width(self.direct),
                    capped.dim.w,
                    capped.dim.h,
                    capped.fps
                );
                streams[0] = capped;
            }
        } else if !denoise && main.is_some() {
            let capped = plain_graph_main(streams[0]);
            if capped != streams[0] {
                eprintln!(
                    "main stream: {} fps needs 3D noise reduction at this size; running {} fps",
                    streams[0].fps, capped.fps
                );
                streams[0] = capped;
            }
        }
        let single = [cfg.cap.pool];
        let both_pools = hdr_denoise_pools();
        let pools: &[MemPool] = if both {
            &both_pools
        } else if hdr {
            &cfg.hdr_pools
        } else if denoise {
            &cfg.denoise_pools
        } else if !cfg.plain_pools.is_empty() {
            &cfg.plain_pools
        } else {
            &single
        };
        let resized;
        let pools = if self.direct {
            resized = direct_pools(pools, denoise, hdr);
            &resized[..]
        } else {
            pools
        };
        step!(hw.common_init());
        self.common = true;
        step!(hw.common_mem_init(pools));
        self.mem = true;
        step!(hw.videocap_init());
        self.cap_init = true;
        step!(hw.videoproc_init());
        self.proc_init = true;
        step!(hw.videoenc_init());
        self.enc_init = true;

        let ctrl = step!(hw.videocap_open());
        self.cap_ctrl = Some(ctrl);
        step!(hw.videocap_set_sensor(ctrl, &cfg.cap.sensor));
        let io = step!(hw.videocap_open_io());
        self.cap_io = Some(io);
        let sensor_fps = if both {
            HDR_DENOISE_SENSOR_FPS
        } else {
            cfg.cap.fps
        };
        step!(hw.videocap_set_in(io, cfg.cap.dim, sensor_fps));
        step!(hw.videocap_set_out(io, cfg.cap.dim, 0));

        let pctrl = step!(hw.videoproc_open_ctrl());
        self.proc_ctrl = Some(pctrl);
        if denoise {
            streams[0].src_fps = Some(sensor_fps);
        }
        self.denoise = denoise;
        self.cap_dim = cfg.cap.dim;
        self.cap_fps = sensor_fps;
        step!(hw.videoproc_set_dev_config(pctrl, cfg.cap.dim, denoise));
        for i in 0..streams.len() {
            let s = streams[i];
            let p = step!(hw.videoproc_open_out(i as u32));
            self.proc_out.push(p);
            if !keep_going() {
                return Ok(false);
            }
            if i == 0 && denoise {
                // No fallback to stock here: the stock main stream has another size.
                step!(hw.videoproc_set_ref_out(p, cfg.cap.dim));
                continue;
            }
            match hw.videoproc_set_out(p, s.dim, s.fps) {
                Err(e) if i == 0 && streams[0] != cfg.streams[0] => {
                    self.main_refused = Some(e);
                    streams[0] = cfg.streams[0];
                    step!(hw.videoproc_set_out(p, streams[0].dim, streams[0].fps));
                }
                r => r?,
            }
        }
        for i in 0..streams.len() {
            let s = streams[i];
            let e = step!(hw.videoenc_open(i as u32));
            self.enc.push(e);
            if !keep_going() {
                return Ok(false);
            }
            let mut envelope = cfg.envelopes[i];
            if i == 0 && both {
                envelope.bitrate_bps = HDR_DENOISE_MAX_BITRATE;
            }
            match hw.videoenc_configure(e, &s, &envelope) {
                Err(err) if i == 0 && !denoise && streams[0] != cfg.streams[0] => {
                    self.main_refused = Some(err);
                    streams[0] = cfg.streams[0];
                    step!(hw.videoproc_set_out(self.proc_out[0], streams[0].dim, streams[0].fps));
                    step!(hw.videoenc_configure(e, &streams[0], &cfg.envelopes[0]));
                }
                r => r?,
            }
        }
        self.main = Some(streams[0]);

        step!(hw.bind_cap_proc());
        self.cap_proc_bound = true;
        for i in 0..cfg.streams.len() as u32 {
            step!(hw.bind_proc_enc(i, i));
            self.enc_bound.push(i);
        }
        // A snapshot path the driver refuses costs snapshots, never video. HDR with noise reduction has no memory
        // for one.
        if both {
            eprintln!("snapshot: off while HDR runs with 3D noise reduction");
        }
        if let Some(dim) = cfg.snapshot.filter(|_| !both) {
            if !keep_going() {
                return Ok(false);
            }
            if let Err(e) = self.build_jpeg(hw, dim) {
                eprintln!("snapshot: path unavailable: {e}");
            }
        }

        if denoise {
            // Last configuration step: the reference path (output 0) is configured and bound to its encoder.
            step!(hw.videoproc_enable_3dnr(pctrl, self.proc_out[0]));
            eprintln!(
                "denoise: 3D noise reduction on, main stream is the compressed reference path"
            );
        }

        // Downstream first, so no frame is produced before its consumer runs.
        for e in self.enc.clone() {
            step!(hw.videoenc_start(e));
            self.enc_started.push(e);
        }
        for p in self.proc_out.clone() {
            step!(hw.videoproc_start(p));
            self.proc_started.push(p);
        }
        step!(hw.videocap_start(io));
        self.cap_started = true;
        Ok(true)
    }

    fn build_jpeg<B: Backend + EncBackend>(&mut self, hw: &mut B, dim: Dim) -> Result<(), Error> {
        let p = hw.videoproc_open_out(SNAPSHOT_SLOT)?;
        self.jpeg.proc = Some(p);
        hw.videoproc_set_out(p, dim, SNAPSHOT_FPS)?;
        let e = hw.videoenc_open(SNAPSHOT_SLOT)?;
        self.jpeg.enc = Some(e);
        hw.videoenc_configure_jpeg(e, dim, SNAPSHOT_QUALITY)?;
        hw.bind_proc_enc(SNAPSHOT_SLOT, SNAPSHOT_SLOT)?;
        self.jpeg.bound = true;
        self.jpeg.ready = true;
        Ok(())
    }

    /// Starts the snapshot path, returning its encoder.
    fn start_jpeg<B: Backend + EncBackend>(&mut self, hw: &mut B) -> Result<PathId, Error> {
        let (true, Some(p), Some(e)) = (self.jpeg.ready, self.jpeg.proc, self.jpeg.enc) else {
            return Err(Error {
                step: Step::VideoencConfigureJpeg,
                code: -19,
            });
        };
        // Downstream first; whatever started is stopped at teardown.
        self.jpeg.running = true;
        hw.videoenc_start(e)?;
        hw.videoproc_start(p)?;
        Ok(e)
    }

    /// Makes the main encoder open a new GOP with a key frame, for a viewer that joins a stream whose key frames are
    /// rare. Stopping and starting the encoder does it (the first frame after a start is an IDR, and the GOP counts
    /// from there), as every live main-stream change already shows; the encoder's `REQUEST_IFRAME` parameter is
    /// accepted and ignored [V].
    fn force_main_key<B: Backend + EncBackend>(&mut self, hw: &mut B) -> Result<(), Error> {
        let Some(&e) = self.enc.first() else {
            return Ok(());
        };
        if self.enc_started.contains(&e) {
            hw.videoenc_stop(e)?;
            hw.videoenc_start(e)?;
        }
        Ok(())
    }

    /// Restarts the main path alone with `spec` (videoproc output size/rate and encoder parameters),
    /// leaving capture, the sub stream and audio running; the first frame after it is a key frame with
    /// the new SPS/PPS. A refused value restores the previous parameters and returns the refusal; an
    /// error while restoring (the path may be left stopped) is the outer error.
    fn retune_main<B: Backend + EncBackend>(
        &mut self,
        hw: &mut B,
        spec: &EncSpec,
    ) -> Result<Option<Error>, Error> {
        let (Some(&p), Some(&e), Some(old)) = (self.proc_out.first(), self.enc.first(), self.main)
        else {
            return Err(Error {
                step: Step::VideoencRetune,
                code: -22,
            });
        };
        let (denoise, cap_fps) = (self.denoise, self.cap_fps);
        if denoise && spec.dim != self.cap_dim {
            // The reference frame would no longer match the processor input: every output would stall.
            return Ok(Some(Error {
                step: Step::VideoencRetune,
                code: -22,
            }));
        }
        // With 3D noise reduction the main output is the reference path: it keeps running (and keeps its
        // rate and size), and only the encoder is restarted.
        if !denoise && self.proc_started.contains(&p) {
            hw.videoproc_stop(p)?;
            self.proc_started.retain(|x| *x != p);
        }
        if self.enc_started.contains(&e) {
            hw.videoenc_stop(e)?;
            self.enc_started.retain(|x| *x != e);
        }
        let apply = |hw: &mut B, s: &EncSpec| {
            if !denoise {
                hw.videoproc_set_out(p, s.dim, s.fps)?;
            }
            hw.videoenc_retune(
                e,
                &EncSpec {
                    src_fps: denoise.then_some(cap_fps),
                    ..*s
                },
            )
        };
        let refused = match apply(hw, spec) {
            Ok(()) => {
                self.main = Some(EncSpec {
                    src_fps: denoise.then_some(cap_fps),
                    ..*spec
                });
                None
            }
            Err(refusal) => {
                apply(hw, &old)?;
                Some(refusal)
            }
        };
        hw.videoenc_start(e)?;
        self.enc_started.push(e);
        if !denoise {
            hw.videoproc_start(p)?;
            self.proc_started.push(p);
        }
        Ok(refused)
    }

    /// The features it runs.
    fn shape(&self) -> Shape {
        Shape {
            hdr: self.hdr,
            denoise: self.denoise,
            direct: self.direct,
        }
    }

    /// Reverse of `build`, only for what was done. Failures are collected; they never stop the unwind.
    fn teardown<B: Backend + EncBackend>(mut self, hw: &mut B) -> Vec<Error> {
        let mut errs = Vec::new();
        let mut note = |r: Result<(), Error>| {
            if let Err(e) = r {
                errs.push(e);
            }
        };
        // The capture stops first, so nothing is produced into a stopped consumer; in direct mode the driver wants the
        // processor stopped before it.
        let direct = self.direct;
        let cap = self.cap_io.filter(|_| self.cap_started);
        if let Some(io) = cap.filter(|_| !direct) {
            note(hw.videocap_stop(io));
        }
        let jpeg = std::mem::take(&mut self.jpeg);
        if let (true, Some(p)) = (jpeg.running, jpeg.proc) {
            note(hw.videoproc_stop(p));
        }
        for p in self.proc_started.drain(..) {
            note(hw.videoproc_stop(p));
        }
        if let Some(io) = cap.filter(|_| direct) {
            note(hw.videocap_stop(io));
        }
        if let (true, Some(e)) = (jpeg.running, jpeg.enc) {
            note(hw.videoenc_stop(e));
        }
        for e in self.enc_started.drain(..) {
            note(hw.videoenc_stop(e));
        }
        if self.cap_proc_bound {
            note(hw.unbind_cap_proc());
        }
        for o in self.enc_bound.drain(..) {
            note(hw.unbind_proc_enc(o));
        }
        if jpeg.bound {
            note(hw.unbind_proc_enc(SNAPSHOT_SLOT));
        }
        for e in self.enc.drain(..).chain(jpeg.enc) {
            note(hw.videoenc_close(e));
        }
        for p in self.proc_out.drain(..).chain(jpeg.proc) {
            note(hw.videoproc_close(p));
        }
        if let Some(p) = self.proc_ctrl.take() {
            note(hw.videoproc_close(p));
        }
        if let Some(p) = self.cap_io.take() {
            note(hw.videocap_close(p));
        }
        if let Some(p) = self.cap_ctrl.take() {
            note(hw.videocap_close(p));
        }
        if self.enc_init {
            note(hw.videoenc_uninit());
        }
        if self.proc_init {
            note(hw.videoproc_uninit());
        }
        if self.cap_init {
            note(hw.videocap_uninit());
        }
        if self.mem {
            note(hw.common_mem_uninit());
        }
        if self.common {
            note(hw.common_uninit());
        }
        errs
    }
}

const RECV_WAIT_MS: u32 = 100;
/// After a main-stream change, either stream silent this long reverts the change: the encoders cannot
/// sustain it (the sub stream starves at main 20–30 fps), and a stream silent for 5 s resets
/// the camera through the watchdog's encoder budgets.
pub const STALL_REVERT_MS: u64 = 2000;
/// How long a main-stream change stays on probation.
pub const PROBATION_MS: u64 = 10_000;
/// The refusal a reverted main-stream change reports (`ETIMEDOUT`: a stream stopped delivering).
pub const STALLED: i32 = -110;

/// Builds the graph, writes both streams as Annex B for `seconds`, tears it down and flushes both sinks.
/// Write/flush errors use `videoenc_recv` with code -5 (EIO). Cleanup and both flushes are attempted
/// even after an earlier failure; flushing happens after hardware teardown.
pub fn dump<B, W>(
    hw: &mut B,
    cfg: &PipelineConfig,
    seconds: u32,
    sinks: &mut [AnnexB<W>; 2],
) -> Result<DumpReport, PipelineError>
where
    B: Backend + EncBackend,
    W: Write,
{
    // Diagnostics build no snapshot path.
    let cfg = &PipelineConfig {
        snapshot: None,
        ..cfg.clone()
    };
    let mut g = Graph::default();
    let ran = (|| {
        g.build(hw, cfg, None, Shape::default(), &mut || true)?;
        let start = hw.now_ms();
        let end = start + u64::from(seconds) * 1000;
        let paths = g.enc.clone();
        while hw.now_ms() < end {
            for f in hw.videoenc_recv(&paths, RECV_WAIT_MS)? {
                sinks[f.stream].write(&f).map_err(|_| Error {
                    step: Step::VideoencRecv,
                    code: -5,
                })?;
            }
        }
        Ok(hw.now_ms() - start)
    })();
    let mut cleanup = g.teardown(hw);
    for sink in sinks.iter_mut() {
        if sink.flush().is_err() {
            cleanup.push(Error {
                step: Step::VideoencRecv,
                code: -5,
            });
        }
    }
    let elapsed_ms = complete(ran, cleanup)?;
    Ok(DumpReport {
        elapsed_ms,
        streams: [sinks[0].stats(), sinks[1].stats()],
    })
}

/// Builds the graph and hands every encoded access unit to `on_frame` until `keep_going` returns false (it
/// is polled before startup operations and between receive batches), then tears the graph down.
pub fn stream<B>(
    hw: &mut B,
    cfg: &PipelineConfig,
    keep_going: &mut dyn FnMut() -> bool,
    on_frame: &mut dyn FnMut(EncFrame),
) -> Result<(), PipelineError>
where
    B: Backend + EncBackend,
{
    let cfg = &PipelineConfig {
        snapshot: None,
        ..cfg.clone()
    };
    let mut g = Graph::default();
    let ran = (|| {
        if !g.build(hw, cfg, None, Shape::default(), keep_going)? {
            return Ok(());
        }
        let paths = g.enc.clone();
        while keep_going() {
            for f in hw.videoenc_recv(&paths, RECV_WAIT_MS)? {
                on_frame(f);
            }
        }
        Ok(())
    })();
    let cleanup = g.teardown(hw);
    complete(ran, cleanup)
}

/// Applies `want`: speaker volume live on the running output; everything else by restarting the
/// capture path alone (stop, start with the new tuning), which leaves video and the speaker running.
/// The driver only takes AEC/ANR/volume at capture start: live sets were accepted but had no audible
/// effect on the camera (`docs/hardware/audio.md`). A refused start falls back to `current`; if even that fails
/// the capture is down and it is a media error.
fn retune_audio<B: hdal::AudioCap + hdal::AudioOut>(
    hw: &mut B,
    current: Tuning,
    want: Tuning,
    cap: &mut bool,
    tuner: &mut dyn Tuner,
) -> Result<Tuning, Error> {
    let mut applied = current;
    let mut refused = None;
    if want.speaker_volume != current.speaker_volume {
        match hw.audio_out_volume(want.speaker_volume) {
            Ok(()) => applied.speaker_volume = want.speaker_volume,
            Err(e) => refused = Some(e),
        }
    }
    let capture = Tuning {
        speaker_volume: applied.speaker_volume,
        ..want
    };
    let running = Tuning {
        speaker_volume: applied.speaker_volume,
        ..current
    };
    if capture != running {
        *cap = false;
        hw.audio_cap_stop()?;
        match hw.audio_cap_start(&capture) {
            Ok(()) => applied = capture,
            Err(e) => {
                refused = Some(e);
                hw.audio_cap_start(&running)?;
                applied = running;
            }
        }
        *cap = true;
    }
    tuner.report(Tuned::Audio { applied, refused });
    Ok(applied)
}

/// Samples per speaker push: the driver's frame size (`frame_sample_max`).
const SPEAKER_FRAME: usize = 1024;
/// Samples waiting for a full hardware buffer, at most (200 ms at 48 kHz).
const SPEAKER_BACKLOG: usize = 9600;

/// Capture frames and speaker blocks taken per loop turn at most (the capture ring holds ten frames).
const AUDIO_BLOCKS_PER_TURN: usize = 10;

/// Successful submissions are counters, not evidence of physical audibility or echo cancellation.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct AudioReport {
    pub mic_frames: u64,
    pub mic_samples: u64,
    pub speaker_samples: u64,
    pub speaker_dropped_samples: u64,
}

/// Starts real audio before `on_ready` can advertise it. Hardware polling is bounded to 10 ms for
/// video and nonblocking raw microphone receives (until the ring is empty) per iteration, so talkback stays
/// inside its 200 ms cap.
/// `keep_going` is also checked before each startup operation and before `on_ready`.
/// `on_stopping` must stop and join every service that can access hardware. It runs on normal exit,
/// startup failure and receive/push failure, before any audio/video teardown, even if `on_ready` was
/// never called. It must be safe with no workers and must not panic. A stuck join leaves the graph intact,
/// for the armed production watchdog to reset the boot.
///
/// `tuner` supplies persisted values for startup (a refused one falls back to stock, never failing the
/// start) and is polled once per loop iteration for live changes, which are applied here, on the media
/// thread, between frames. Every outcome is reported back to it.
#[allow(clippy::too_many_arguments)]
pub fn stream_with_audio<B>(
    hw: &mut B,
    cfg: &PipelineConfig,
    on_ready: &mut dyn FnMut(),
    on_stopping: &mut dyn FnMut(),
    keep_going: &mut dyn FnMut() -> bool,
    on_video: &mut dyn FnMut(EncFrame),
    on_audio: &mut dyn FnMut(hdal::audio::PcmFrame),
    next_pcm: &mut dyn FnMut() -> Option<Vec<i16>>,
    tuner: &mut dyn Tuner,
) -> Result<AudioReport, PipelineError>
where
    B: Backend + EncBackend + hdal::AudioCap + hdal::AudioOut,
{
    let mut g = Graph::default();
    let mut report = AudioReport::default();
    let mut speaker: Vec<i16> = Vec::with_capacity(SPEAKER_BACKLOG + SPEAKER_FRAME);
    let (mut speaker_last, mut burst_pushed, mut burst_dropped) = (0u64, 0u64, 0u64);
    let (mut cap, mut out) = (false, false);
    let initial = tuner.initial();
    // What the user asks for, as opposed to what the running graph makes of it.
    let mut wish = initial.graph.unwrap_or_default();
    let mut wanted = initial.main;
    let mut audio = initial.audio;
    let full_size =
        |main: Option<MainStream>| main.map_or(cfg.streams[0].dim, |m| m.dim) == cfg.cap.dim;
    let mut rebuilding_since: Option<u64> = None;
    let ran = (|| {
        // One turn per graph: a request that needs another shape tears the graph down and builds it again here, with
        // the services that use the media thread left running.
        'graph: loop {
            let full = full_size(wanted);
            let shape = tuner.allow(wish, full).shape(full);
            let main = wanted.map(|m| m.spec());
            if !g.build(hw, cfg, main.as_ref(), shape, keep_going)? || !keep_going() {
                return Ok(());
            }
            if let Some(applied) = g.main {
                tuner.report(Tuned::Main {
                    applied: MainStream::of(&applied),
                    refused: g.main_refused.take(),
                    at_start: true,
                    restart_ms: 0,
                });
            }
            let mut tuning = audio.unwrap_or_else(Tuning::stock);
            let mut refused = None;
            if let Err(e) = hw.audio_out_start(tuning.speaker_volume) {
                if tuning.speaker_volume == Tuning::stock().speaker_volume {
                    return Err(e);
                }
                refused = Some(e);
                tuning.speaker_volume = Tuning::stock().speaker_volume;
                hw.audio_out_start(tuning.speaker_volume)?;
            }
            out = true;
            if !keep_going() {
                return Ok(());
            }
            if let Err(e) = hw.audio_cap_start(&tuning) {
                let stock = Tuning {
                    speaker_volume: tuning.speaker_volume,
                    ..Tuning::stock()
                };
                if tuning == stock {
                    return Err(e);
                }
                refused = Some(e);
                tuning = stock;
                hw.audio_cap_start(&tuning)?;
            }
            cap = true;
            tuner.report(Tuned::Audio {
                applied: tuning,
                refused,
            });
            if !keep_going() {
                return Ok(());
            }
            if let Some(since) = rebuilding_since.take() {
                eprintln!(
                    "rebuild: streaming again {} ms after the request",
                    hw.now_ms() - since
                );
                tuner.graph_rebuilt();
            }
            on_ready();
            // A main stream other than stock, at startup or after a change, is on probation: the stream
            // it replaced comes back if either stream goes silent.
            let start = hw.now_ms();
            let mut last = [start; 2];
            let mut probation = g
                .main
                .filter(|m| *m != cfg.streams[0])
                .map(|_| (start, cfg.streams[0], true));
            // The snapshot encoder is polled on its own: whatever goes wrong with it costs snapshots only.
            let mut jpeg = if g.hdr && g.denoise {
                None
            } else {
                match g.start_jpeg(hw) {
                    Ok(e) => Some(e),
                    Err(e) => {
                        eprintln!("snapshot: path did not start: {e}");
                        None
                    }
                }
            };
            let mut snapshot_until: Option<u64> = None;
            // A graph with 3D noise reduction or HDR is on trial until both streams have delivered for a while; so
            // is whatever else the tuner says, such as a start that holds a feature back.
            let mut trial = (g.denoise || g.hdr || tuner.on_trial()).then_some(start);
            let mut last_key_request: Option<u64> = None;
            let mut rebuild: Option<u64> = None;
            while keep_going() {
                if let Some(e) = jpeg {
                    match hw.videoenc_recv(&[e], 0) {
                        // The next picture serves everyone waiting; the others are dropped.
                        Ok(pictures) => {
                            if let Some(f) = pictures.into_iter().last()
                                && snapshot_until.take().is_some()
                            {
                                tuner.snapshot_done(Ok(f.data));
                            }
                        }
                        Err(err) => {
                            eprintln!("snapshot: encoder failed, snapshots off: {err}");
                            jpeg = None;
                            if snapshot_until.take().is_some() {
                                tuner.snapshot_done(Err(format!("snapshot: {err}")));
                            }
                        }
                    }
                }
                for f in hw.videoenc_recv(&g.enc, 10)? {
                    if let Some(t) = last.get_mut(f.stream) {
                        *t = hw.now_ms();
                    }
                    on_video(f);
                }
                if snapshot_until.is_none() && tuner.snapshot_wanted() {
                    if jpeg.is_some() {
                        snapshot_until = Some(hw.now_ms() + SNAPSHOT_WAIT_MS);
                    } else {
                        tuner.snapshot_done(Err("snapshot: no snapshot encoder".into()));
                    }
                } else if snapshot_until.is_some_and(|until| hw.now_ms() > until) {
                    snapshot_until = None;
                    eprintln!("snapshot: no picture in {SNAPSHOT_WAIT_MS} ms");
                    tuner.snapshot_done(Err("snapshot: the encoder delivered no picture".into()));
                }
                if let Some((since, fallback, at_start)) = probation {
                    let now = hw.now_ms();
                    let silent = last
                        .iter()
                        .any(|t| now.saturating_sub((*t).max(since)) > STALL_REVERT_MS);
                    if silent {
                        let started = hw.now_ms();
                        let refused = g.retune_main(hw, &fallback)?;
                        probation = None;
                        last = [hw.now_ms(); 2];
                        tuner.report(Tuned::Main {
                            applied: MainStream::of(&g.main.unwrap_or(fallback)),
                            refused: Some(refused.unwrap_or(Error {
                                step: Step::VideoencRecv,
                                code: STALLED,
                            })),
                            at_start,
                            restart_ms: hw.now_ms() - started,
                        });
                    } else if now.saturating_sub(since) > PROBATION_MS {
                        probation = None;
                    }
                }
                if let Some(since) = trial {
                    let now = hw.now_ms();
                    if last
                        .iter()
                        .any(|t| now.saturating_sub(*t) > STALL_REVERT_MS)
                    {
                        trial = Some(now);
                    } else if now.saturating_sub(since) >= TRIAL_PROVEN_MS {
                        tuner.proven();
                        trial = None;
                    }
                }
                if g.main.is_some_and(|m| m.gdr.is_some())
                    && last_key_request
                        .is_none_or(|at| hw.now_ms().saturating_sub(at) >= KEY_REQUEST_GAP_MS)
                    && tuner.key_frame_wanted()
                {
                    last_key_request = Some(hw.now_ms());
                    g.force_main_key(hw)?;
                }
                if let Some(request) = tuner.next() {
                    wish = request.graph.unwrap_or(wish);
                    wanted = request.main.or(wanted);
                    let full = full_size(wanted);
                    if tuner.allow(wish, full).shape(full) != g.shape() {
                        audio = request.audio.or(Some(tuning));
                        rebuild = Some(hw.now_ms());
                        break;
                    }
                    if let Some(want) = request.audio {
                        tuning = retune_audio(hw, tuning, want, &mut cap, tuner)?;
                    }
                    if let Some(want) = request.main {
                        // The plain graph runs a capped frame rate; the persisted wish stays as the user set it.
                        let spec = if g.hdr && g.denoise {
                            hdr_denoise_main(want.spec())
                        } else if g.denoise {
                            want.spec()
                        } else if g.hdr {
                            hdr_graph_main(want.spec(), g.direct)
                        } else {
                            plain_graph_main(want.spec())
                        };
                        if spec.fps != want.fps || spec.dim != want.dim {
                            eprintln!(
                                "main stream: {}x{} {} fps is not available in this graph; running {}x{} {} fps",
                                want.dim.w, want.dim.h, want.fps, spec.dim.w, spec.dim.h, spec.fps
                            );
                        }
                        let unchanged =
                            g.main.map(|m| MainStream::of(&m)) == Some(MainStream::of(&spec));
                        let started = hw.now_ms();
                        let mut refused = None;
                        if !unchanged {
                            let previous = g.main.unwrap_or(cfg.streams[0]);
                            refused = g.retune_main(hw, &spec)?;
                            if refused.is_none() {
                                probation = Some((hw.now_ms(), previous, false));
                                last = [hw.now_ms(); 2];
                            }
                        }
                        // A capped request that changes nothing is still reported, so its state shows what runs.
                        if !unchanged || spec.fps != want.fps || spec.dim != want.dim {
                            tuner.report(Tuned::Main {
                                applied: MainStream::of(&g.main.unwrap_or(cfg.streams[0])),
                                refused,
                                at_start: false,
                                restart_ms: hw.now_ms() - started,
                            });
                        }
                    }
                }
                // Raw frames arrive every 21.3 ms, faster than a loop turn can take: drain what the driver's
                // ten-frame ring holds, or it overruns and drops whole stretches of microphone audio.
                for _ in 0..AUDIO_BLOCKS_PER_TURN {
                    let Some(f) = hw.audio_cap_recv()? else { break };
                    report.mic_frames += 1;
                    report.mic_samples += f.samples.len() as u64;
                    tuner.hear(crate::ptz::homing::level_dbfs(&f.samples));
                    on_audio(f);
                }
                // The talkback mixer emits a 20 ms block whenever its clock is due; take every due block.
                for _ in 0..AUDIO_BLOCKS_PER_TURN {
                    let Some(pcm) = next_pcm() else { break };
                    speaker.extend(pcm);
                    speaker_last = hw.now_ms();
                }
                // The driver plays whole 1,024-sample frames: shorter pushes lose samples at every frame
                // boundary. A burst's last partial frame is padded once the mixer has gone quiet.
                if !speaker.len().is_multiple_of(SPEAKER_FRAME)
                    && hw.now_ms().saturating_sub(speaker_last) > 40
                {
                    speaker.resize(speaker.len().next_multiple_of(SPEAKER_FRAME), 0);
                }
                while speaker.len() >= SPEAKER_FRAME {
                    if !hw.audio_out_push(&speaker[..SPEAKER_FRAME])? {
                        break;
                    }
                    report.speaker_samples += SPEAKER_FRAME as u64;
                    burst_pushed += SPEAKER_FRAME as u64;
                    speaker.drain(..SPEAKER_FRAME);
                }
                // A full hardware buffer keeps at most 200 ms waiting; older samples are dropped.
                let excess = speaker.len().saturating_sub(SPEAKER_BACKLOG);
                if excess > 0 {
                    speaker.drain(..excess);
                    report.speaker_dropped_samples += excess as u64;
                    burst_dropped += excess as u64;
                }
                if burst_pushed + burst_dropped > 0
                    && hw.now_ms().saturating_sub(speaker_last) > 1000
                {
                    eprintln!(
                        "speaker: burst ended played_ms={} dropped_ms={}",
                        burst_pushed / 48,
                        burst_dropped / 48
                    );
                    (burst_pushed, burst_dropped) = (0, 0);
                }
            }
            let Some(began) = rebuild else { break 'graph };
            eprintln!("rebuild: tearing the graph down");
            if cap {
                if let Err(e) = hw.audio_cap_stop() {
                    eprintln!("rebuild: audio capture stop: {e}");
                }
                cap = false;
            }
            if out {
                if let Err(e) = hw.audio_out_stop() {
                    eprintln!("rebuild: audio output stop: {e}");
                }
                out = false;
            }
            for e in std::mem::take(&mut g).teardown(hw) {
                eprintln!("rebuild: teardown: {e}");
            }
            eprintln!("rebuild: torn down after {} ms", hw.now_ms() - began);
            rebuilding_since = Some(began);
        }
        Ok(())
    })();
    on_stopping();
    let cap_cleanup = if cap { hw.audio_cap_stop() } else { Ok(()) };
    let out_cleanup = if out { hw.audio_out_stop() } else { Ok(()) };
    let cleanup = g.teardown(hw);
    complete(
        ran,
        cap_cleanup
            .err()
            .into_iter()
            .chain(out_cleanup.err())
            .chain(cleanup),
    )?;
    Ok(report)
}

#[cfg(test)]
mod tests;
