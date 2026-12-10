//! The video-processing and encoder half of the HDAL graph (capture → videoproc → videoenc), behind
//! [`EncBackend`] so `cam::pipeline` is unit-tested on the host with [`crate::fake::Fake`]. The capture
//! half and `common_*` stay in [`crate::Backend`].

use crate::{Dim, Error, PathId};

/// Largest access unit copied out of a ring (and accepted by the RTSP hub).
pub const MAX_AU_BYTES: usize = 7 * 1024 * 1024;
/// Largest encoder ring mapped: the main ring sized for 2592×1944 is about 9.4 MiB. The ring is
/// reserved HDAL memory, mapped, not copied; copies stay bounded by [`MAX_AU_BYTES`].
pub const MAX_RING_BYTES: usize = 16 * 1024 * 1024;
/// All rings together.
pub const MAX_RINGS_BYTES: usize = 20 * 1024 * 1024;
/// Largest JPEG a snapshot encoder is sized for.
pub const MAX_JPEG_BYTES: u32 = 1024 * 1024;

/// Gradual decoder refresh: instead of a full key frame every GOP, `rows` macroblock rows of every frame are
/// intra coded, so the whole picture is refreshed once every `period` frames and a viewer that lost data
/// recovers within one cycle. The encoder's own limits: `rows` is 1 to the number of macroblock rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gdr {
    pub period: u32,
    pub rows: u32,
}

impl Gdr {
    /// One refresh cycle per `fps` frames (a second, like the key-frame interval it replaces): the rows of a
    /// `dim`-high picture (16-line macroblock rows) spread evenly over the cycle.
    pub fn per_second(dim: crate::Dim, fps: u32) -> Self {
        Self::per_second_of(Codec::H264, dim, fps)
    }

    /// Like [`Gdr::per_second`] in `codec`'s row unit ([`Codec::row_px`]).
    pub fn per_second_of(codec: Codec, dim: crate::Dim, fps: u32) -> Self {
        let period = fps.max(1);
        Self {
            period,
            rows: dim.h.div_ceil(codec.row_px()).div_ceil(period).max(1),
        }
    }
}

/// The video codec of an encoder path.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Codec {
    /// High profile, level 5.1, CABAC (what the vendor stack runs).
    #[default]
    H264,
    /// Main profile, level 5.1 (`libhdal`'s `H265` entries [D]).
    H265,
}

impl Codec {
    /// Height of one "row" of the encoder's slice and gradual-refresh parameters, in picture lines: the 16-line
    /// macroblock of H.264, the 64-line coding tree unit of H.265. Slice split is measured to count H.265 rows
    /// that way (8 rows made 4 slices of a 1944-line picture [V]), and so does gradual refresh (2 rows over 30
    /// frames recovered the whole picture [V]).
    pub const fn row_px(self) -> u32 {
        match self {
            Self::H264 => 16,
            Self::H265 => 64,
        }
    }
}

/// How the encoder spends bits (`HD_VIDEOENC_RC_MODE`). The library has a fourth, fixed quantiser, that is left out
/// on purpose: with H.265 it dereferences a null pointer in the kernel (`MP_H265Enc_setInfo` into
/// `kdrv_videoenc_set`) and takes the whole encoder down until a reboot [V].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RateMode {
    /// The bitrate every second, whatever the picture needs: the quantiser moves between its limits to hit it.
    #[default]
    Cbr,
    /// The bitrate is an average: easy pictures spend less, hard ones more, within the quantiser limits.
    Vbr,
    /// Variable bitrate that notices still pictures and then codes them at a fixed, usually finer, quantiser.
    Evbr,
}

/// Adaptive quantisation (`HD_H26XENC_AQ`): the encoder shifts the quantiser per block by the picture's detail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Aq {
    pub enable: bool,
    /// Strength for intra and for inter frames, 1 to 8.
    pub i_str: u8,
    pub p_str: u8,
    /// The most the quantiser moves up (0 to 8) and down (-8 to 0).
    pub max_delta_qp: i8,
    pub min_delta_qp: i8,
}

impl Aq {
    /// What the driver starts with (read from `venc/info` on the camera [V]).
    pub const DRIVER: Self = Self {
        enable: true,
        i_str: 3,
        p_str: 3,
        max_delta_qp: 8,
        min_delta_qp: -8,
    };
}

/// The in-loop deblocking filter (`HD_H26XENC_DEBLOCK`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Deblock {
    /// 0 filters everywhere; other values (up to 6) switch it off in places, 1 altogether (H.264 meaning).
    pub dis_ilf_idc: u8,
    /// Filter strength offsets, -12 to 12.
    pub alpha: i8,
    pub beta: i8,
}

impl Deblock {
    pub const DRIVER: Self = Self {
        dis_ilf_idc: 0,
        alpha: 0,
        beta: 0,
    };
}

/// Rate control and picture-quality parameters of one encoder, beyond its codec, size and bitrate. `Default` is
/// what the daemon always did: constant bitrate, quantiser 10 to 45, and the driver's own adaptive quantisation,
/// row-level rate control and deblocking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tuning {
    pub mode: RateMode,
    /// Quantiser (0 to 51, higher is coarser): the first frame's, and the limits the rate control keeps to.
    pub init_qp: u8,
    pub min_qp: u8,
    pub max_qp: u8,
    /// Seconds a still picture is held before the rate control settles (0 to 20).
    pub static_time: u32,
    /// Bits of an intra frame against an inter frame, -100 to 100 (percent more or less).
    pub ip_weight: i32,
    /// Quantiser shift by motion, -15 to 15.
    pub motion_aq: i32,
    /// [`RateMode::Vbr`]: how soon after a change the rate control follows (0 to 100).
    pub change_pos: u32,
    /// [`RateMode::Evbr`]: frames of a still picture before the still quantiser applies (1 to 4096), the share of
    /// a frame that may move before it is not still (1 to 100 percent), and the quantiser of a still picture.
    pub still_frames: u32,
    pub motion_ratio: u32,
    pub still_qp: u8,
    /// `None` keeps what the driver starts with; a retune then writes the driver's values back.
    pub aq: Option<Aq>,
    pub deblock: Option<Deblock>,
    /// Row-level rate control: the quantiser adjusts within a frame, not only between frames.
    pub row_rc: bool,
}

impl Default for Tuning {
    fn default() -> Self {
        Self {
            mode: RateMode::Cbr,
            init_qp: 26,
            min_qp: 10,
            max_qp: 45,
            static_time: 4,
            ip_weight: 0,
            motion_aq: 0,
            change_pos: 50,
            still_frames: 30,
            motion_ratio: 50,
            still_qp: 30,
            aq: None,
            deblock: None,
            row_rc: true,
        }
    }
}

/// One stream, constant bitrate unless [`EncSpec::tuning`] says otherwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EncSpec {
    pub tuning: Tuning,
    pub codec: Codec,
    pub dim: Dim,
    pub fps: u32,
    pub bitrate_bps: u32,
    /// I-frame period in frames.
    pub gop: u32,
    /// `Some(rate)`: the encoder's input is the compressed `NVX2` frame of the video processor's 3D noise
    /// reduction reference path, arriving at `rate` fps, of which the encoder takes `fps` (its input frame-rate
    /// control). `None`: plain YUV420 from a processor output that already runs at `fps`.
    pub src_fps: Option<u32>,
    /// Gradual decoder refresh instead of periodic key frames; `None` keeps the key frame every `gop` frames.
    pub gdr: Option<Gdr>,
    /// Each frame cut into independently decodable slices of this many macroblock rows; `None` is one slice per
    /// frame. A lost packet then damages its slice only, not the rest of the frame.
    pub slice_rows: Option<u32>,
}

/// One access unit as the encoder returned it: Annex B, packs concatenated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncFrame {
    /// Index into the path list given to [`EncBackend::videoenc_recv`].
    pub stream: usize,
    pub data: Vec<u8>,
    pub key: bool,
    pub pts_us: u64,
    /// The codec the path was configured with when this frame came out.
    pub codec: Codec,
}

pub trait EncBackend {
    fn videoproc_init(&mut self) -> Result<(), Error>;
    /// Opens `HD_VIDEOPROC_0_CTRL`.
    fn videoproc_open_ctrl(&mut self) -> Result<PathId, Error>;
    /// `DEV_CONFIG`: the RAW-to-YUV pipe for a sensor frame of `cap_dim`. `denoise` allows the 3D noise
    /// reduction functions (see [`EncBackend::videoproc_enable_3dnr`]) in the control maximum.
    fn videoproc_set_dev_config(
        &mut self,
        ctrl: PathId,
        cap_dim: Dim,
        denoise: bool,
    ) -> Result<(), Error>;
    /// Opens `HD_VIDEOPROC_0_IN_0` → `OUT_<out>`.
    fn videoproc_open_out(&mut self, out: u32) -> Result<PathId, Error>;
    /// `HD_VIDEOPROC_PARAM_OUT`: YUV420 of `dim` at `fps`.
    fn videoproc_set_out(&mut self, path: PathId, dim: Dim, fps: u32) -> Result<(), Error>;
    /// `PARAM_OUT` of the 3D noise reduction reference path: the whole sensor frame `dim` at the capture
    /// rate in the compressed NVX2 format, with the output function the vendor stack gives its own. The
    /// path must feed an encoder with an [`EncSpec::src_fps`] input: a reference path nothing consumes is
    /// never enabled and every output stalls [V].
    fn videoproc_set_ref_out(&mut self, path: PathId, dim: Dim) -> Result<(), Error>;
    /// `PARAM_CTRL`: switches 3D noise reduction on, with `ref_out` (a configured reference path) as its
    /// reference. Before any path starts.
    fn videoproc_enable_3dnr(&mut self, ctrl: PathId, ref_out: PathId) -> Result<(), Error>;
    fn videoproc_start(&mut self, path: PathId) -> Result<(), Error>;
    fn videoproc_stop(&mut self, path: PathId) -> Result<(), Error>;
    fn videoproc_close(&mut self, path: PathId) -> Result<(), Error>;
    fn videoproc_uninit(&mut self) -> Result<(), Error>;

    fn videoenc_init(&mut self) -> Result<(), Error>;
    /// Opens `HD_VIDEOENC_0_IN_<idx>` → `OUT_<idx>`.
    fn videoenc_open(&mut self, idx: u32) -> Result<PathId, Error>;
    /// Path config (buffers, sized for `envelope`: the largest size and bitrate this path may later be
    /// retuned to), input, codec parameters and rate control of one encoder.
    fn videoenc_configure(
        &mut self,
        path: PathId,
        spec: &EncSpec,
        envelope: &EncSpec,
    ) -> Result<(), Error>;
    /// Input, codec parameters and rate control again, leaving the path config (and so the mapped
    /// bitstream ring) alone. `spec` must fit the configured envelope.
    fn videoenc_retune(&mut self, path: PathId, spec: &EncSpec) -> Result<(), Error>;
    fn videoenc_start(&mut self, path: PathId) -> Result<(), Error>;
    fn videoenc_stop(&mut self, path: PathId) -> Result<(), Error>;
    fn videoenc_close(&mut self, path: PathId) -> Result<(), Error>;
    fn videoenc_uninit(&mut self) -> Result<(), Error>;

    /// `videocap OUT_0 → videoproc IN_0`.
    fn bind_cap_proc(&mut self) -> Result<(), Error>;
    /// `videoproc OUT_<out> → videoenc IN_<enc>`.
    fn bind_proc_enc(&mut self, out: u32, enc: u32) -> Result<(), Error>;
    fn unbind_cap_proc(&mut self) -> Result<(), Error>;
    fn unbind_proc_enc(&mut self, out: u32) -> Result<(), Error>;

    /// Waits up to `wait_ms` for bitstreams on `paths`, copies every ready access unit out and releases it.
    fn videoenc_recv(&mut self, paths: &[PathId], wait_ms: u32) -> Result<Vec<EncFrame>, Error>;
    /// Monotonic milliseconds.
    fn now_ms(&mut self) -> u64;
    /// Path config, input and codec parameters of a JPEG encoder: one picture of `dim` per input frame at
    /// `quality` (1–100), each at most [`MAX_JPEG_BYTES`].
    fn videoenc_configure_jpeg(
        &mut self,
        path: PathId,
        dim: Dim,
        quality: u32,
    ) -> Result<(), Error>;
}
