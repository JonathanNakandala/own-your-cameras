# Wide dynamic range and lens correction

What the stock firmware (4417) does about brightness range and lens distortion on this camera, from its files and from
`/proc` on a camera running the vendor stack. Tags as in [README.md](README.md#evidence-tags); **[F]** here means read
from a file in the stock image (strings, the ISP tuning files, the kernel modules' tables), **[V]** read from a running
camera. Nothing on this page has been written to a camera yet.

## Wide dynamic range

Two different things carry the name.

- **WDR, single exposure (on in stock) [V].** The ISP maps the 12-bit linear picture to 8 bits with a local tone curve
  that lifts shadows and holds highlights. `/proc/hdal/vendor/isp/info` on the stock stack: `PROC func.(h): C` (AF 0x4 and
  WDR 0x8), `WDR valid: 1`; `/proc/hdal/vendor/iq/info`: `WDR 1`, `DRlevel 76` (the scene's measured range, 0 in a
  bright scene), sensor type `LINEAR`. The curve is the `[WDR]` block of the tuning file the stock picks for this lens,
  `/usr/os05a10_yt3005_day.cfg` (and `_night`, `_night1`, `_led_day`) [F]: `enable=1`, a 32-point `lut`, `contrast`,
  gain limits 3 to 5, and 16 per-brightness `[WDR_n]` blocks (`level`, `strength_min`, `strength_max`) under a global
  `[WDR_M] strength=128`. The 128 matches `DRCTargetCur` in `0_isp.cfg`, the stock "DRC" control [I]; the daemon already
  gets the same function mask as stock (`vprc` func `03830000`).
- **SHDR, two exposures merged (off) [V].** `SHDR valid: 0`, videocap `SHDR 0`. The `[SHDR]` block exists in the tuning
  files (`fusion_ev_ratio`, knees and ranges, `nrs_*` noise handling), and the stock `device` has the code for it: it
  toggles `HD_VIDEOCAP_FUNC_SHDR`, sets `VENDOR_VIDEOCAP_PARAM_BUILTIN_HDR`, loads an `_hdr` tuning file, and switches
  with the flag files `/mnt/tmp/enable_hdr`, `disable_hdr` and `builtin_hdr` [F]. But this model's `dvr.xml` says
  `support_isp_hdr="0"` and `support_hdr_auto_mode="0"`, and the list of per-sensor `_hdr` files in `device` has none for
  the OS05A10. A tuning file `isp_os05a10_0_hdr.cfg` does ship in `/mnt/src/isp` (stronger 2D filter floor, a darker AE
  curve node, 3DNR/NR tweaks), unused by the stock UI.

The sensor driver has eleven modes. The source of Novatek's SDK driver is in the `opennovatek` repository
(`libraries/sensor/na51089/omnivision_os05a10/sen_os05a10.c`); the stock module's mode table (read from `.data`) matches
it entry for entry where checked [F, I]:

| Mode | Sensor frame | Output | fps | Sensor bits | Type | Frames |
|---|---|---|---|---|---|---|
| 1 | 2592×1946 | 2592×1944 | 60 | 10 | linear | 1 |
| 2 | 2688×1946 | 2592×1944, twice | 30 | 10 | **stagger HDR** | 2 |
| 3 | 1924×1084 | 1920×1080 | 120 | 10 | linear | 1 |
| 4 | 2592×1946 | 2560×1920 (stock's) | 30 | 12 | linear | 1 |
| 5 | 2592×1946 | 2592×1456 | 60 | 10 | linear | 1 |
| 6 | 2688×1946 | 2592×1456, twice | 30 | 10 | stagger HDR | 2 |
| 7 | 2692×1948 | 2688×1944 | 30 | 10 | linear | 1 |
| 8 | 2592×1946 | 2592×1944 | 15 | 12 | linear | 1 |
| 9 | 2592×1946 | 2592×1944 (**the daemon's**) | 30 | 12 | linear | 1 |
| 10 | 2564×1444 | 2560×1440, twice | 30 | 10 | stagger HDR | 2 |
| 11 | 2564×1444 | 2560×1440 | 30 | 10 | linear | 1 |

The driver's mode selection (`sen_get_modesel_os05a10`) picks by the requested frame number, size and rate. A request for
one frame at 2592×1944 and 30 fps gets mode 9; 2560×1920 gets mode 4; **two frames at up to 2592×1944 and 30 fps gets
mode 2, the stagger HDR mode**. There is no built-in-HDR mode for this sensor (that type exists in the SDK for other
sensors, such as the OS12D40). So the daemon and the stock both read the sensor out at 12 bits; `RAW10` and `RAW12` in
HDAL are only the format the capture block hands on, which is why the two compared identically in the runs below.

The way to HDR is therefore two-frame capture [I, from the HDAL headers in `opennovatek`]: `out_frame_num` 2 in
`HD_VIDEOCAP_IN`, an output depth that is a multiple of 2, the SHDR control function, and in the driver configuration
`shdr_map = HD_VIDEOCAP_SHDR_MAP(HD_VIDEOCAP_HDR_SENSOR1, HD_VIDEOCAP_0 | HD_VIDEOCAP_1)`: the long and short exposures go
to two capture instances, which then have to be opened and bound. The daemon opens one, with one frame and `shdr_map` 0,
which is what the ISP complained about. Memory is the open question: two full-size raw frames per picture alongside the
3D noise reduction graph.

The capture block's own rule (`libhdal.so`, `hd_videocap_set`, `HD_VIDEOCAP_PARAM_CTRL` case at 0x1bc3c [D]): if
SHDR (0x1000) or WDR (0x800) is set and AF (0x400) and ETH (0x2000) are both set, the call fails with "Only two of SHDR
(or WDR), AF and ETH could be enabled at the same time". So WDR or SHDR together with AF is allowed; it is the third one,
ETH (an edge-statistics block the daemon does not use), that is refused. Autofocus does not block HDR.

What the autofocus reads, and what ETH is [F, module strings]: the autofocus (kernel `nvt_af`, and the daemon's own search)
reads the **VA** statistics, not ETH. `nvt_af` has `af_va_get_result`, `AFT_ITEM_VA_OPT`, `VA_STA` and a `win_weight` per
window; the ISP module returns `ISPT_ITEM_VA_DATA` (the 256 cells in [zoom-focus.md](zoom-focus.md)); the tuning files
carry a `[VA]` block (two filter groups `g1` and `g2` with thresholds `g1_th`, `g2_th` per brightness level, and five
independent windows, all `0,0,100,100`, the whole frame). The VA is computed in the image engine (`ipe_eng_*va*`) from
edge-filtered pixels. **ETH is a separate output of the same engine** (`ipe_eng_set_eth_param`, `ipe_eng_set_eth_size`,
`eth_fmt`, `eth_sel`): a per-pixel edge-threshold map written to memory, and `kdrv_videoprocess` warns "dram cannot
output img & eth same time", so it competes with the picture for the engine's memory output. What consumes the map is not
named in the firmware strings. That the capture block refuses SHDR/WDR with AF and ETH all on is then a limit on the engine's
statistics and outputs, not on the autofocus as a process.

How the stock switches HDR (`device` 0x94084 and neighbours [D]):

- A gate reads the model flag behind `support_isp_hdr` (`dvr.xml`); with it 0 the switch returns at once, printing
  "not support hdr..." when debug output is on.
- With it 1, a change of the HDR mode stores the new mode in the media context, requests a frame drop, waits for the
  encoder threads to stop, and rebuilds the graph: it is a restart of the whole media path, not a live toggle.
- Two flag files in `/mnt/tmp` choose a raw pixel-format word on the way [D]: `builtin_hdr` present gives `0xf10c0000`,
  absent gives `0xf20c0000`. These are **compressed-raw formats, not frame counts** [V]: asked for on the capture path
  they fail at `hd_videocap_start` (`HD_RESULT -35`) with the kernel message "SIE1 NOT support RAW compression", so the
  sensor path the daemon uses cannot take them. `switch_hdr_not_reset` skips part of the reset. `enable_hdr` and
  `disable_hdr` are debug triggers.
- The capture then gets `HD_VIDEOCAP_FUNC_SHDR` and `VENDOR_VIDEOCAP_PARAM_BUILTIN_HDR`, the AE target (`AET_ITEM_SHDR`,
  with its own target-luma table for HDR) and the ISP loads the `_hdr` tuning file.

What can be set: `IQT_ITEM_WDR_PARAM` is IQ item 45 (744 bytes, the layout of the `[WDR]` block; the daemon's allowlist
does not carry it yet), `IQT_ITEM_SHDR_PARAM` and `SHDR_MODE`, `SHDR_TONE_LV` (21), and `IQT_ITEM_DR_LEVEL`. The sizes come
from the table at `nvt_iq.ko .data + 0x5a24`, names from `nvt_isp.ko`.

### Two-frame HDR experiment

`cam serve --diagnostic --sensor MODE,FORMAT,CAPFUNC[,WxH]` can ask for the staggered two-frame mode: a capture function with
SHDR (`1000`) also sets `out_frame_num` 2, `shdr_map` 3 (`HD_VIDEOCAP_SHDR_MAP(HD_VIDEOCAP_HDR_SENSOR1, HD_VIDEOCAP_0 |
HD_VIDEOCAP_1)`) and the processor's `HD_VIDEOPROC_FUNC_SHDR` (0x40000); `CAM_DIAG_POOL=BYTES,COUNT` resizes the
capture pool. What each attempt showed [V], in order:

- Sensor mode numbers given to `--sensor` are the driver's **0-based** `CTL_SEN_MODE_n` values (`MODE_2` is `1`); `2` is
  `MODE_3`, a one-frame mode, and the capture driver refused it with "output_dest 0x3 not match sensor mode frame num 1".
  With `auto` and two frames, 2592x1944 at 30 fps or less the driver's own selection picks `MODE_2`
  (`sen_get_modesel_os05a10`, opennovatek).
- Opening the second capture device's control and I/O paths ourselves fails (`HD_RESULT -25`, "vdocap1.out[0] cannot open!
  already open"): `shdr_map` makes the driver open it. One path is enough.
- With `auto`, `RAW10_SHDR2` (`0x420a0000`), capture function `1000`: the capture runs in SHDR (`vcap/info`: `SHDR 1`,
  `RAW10s2`, 2 frames; `iq/info`: both SIEs `SHDR`; `isp/info`: `SHDR valid 1`), the processor's two-plane SHDR input is chosen
  ("in[0].max_fmt=420a0000 select 2-plane-SHDR") and it takes the frames (`PROC` equals `PUSH` on its input).
- Each two-plane input frame is about two raw frames, so the daemon's 4 x 7.2 MiB pool is too small. With 3 x 13 MB the
  encoder cannot allocate (`nvtmpp_heap_malloc` wanted 12.1 MB, 10.4 MB free): the 47.5 MiB area does not hold the HDR
  input, the processor's three outputs and a 1920x1440 encoder together.
- With 2 x 13 MB, and with the 2592x1456 mode (3 x 9.5 MB), everything starts but the processor's outputs never run: each
  output gets a buffer request and `hd_videoenc_recv` times out (`-110`). The kernel's own counters say why
  (`/proc/kflow_ctl_ipp/info`, below): the IPP engine runs every frame pair (26 ms a job), but `new_failed` counts every
  output path's buffer request, and the out-buffer callback log shows `buf_addr 0x00000000`. The processor takes its
  output buffers from the same pool as the capture's raw frames; two blocks held by the two-plane input leave nothing.
- **With separate pools it works.** `CAM_DIAG_POOL=13000000,2:1900000,4` (raw blocks, then output blocks) and a 1280x960
  main stream: the HDR picture comes out (H.265, a real fused frame; 7.5 fps there, the four small output blocks being
  shared by three outputs and the encoder).
- **Compressed raw (NRX) works with it.** `0xf20c0000` (`NRX12_SHDR2`) with capture function `1000`: the capture accepts it
  (`HD_RESULT -35` was only the old single-exposure setup) and the processor takes it (`in_fmt 0xf20c0101`; the module's
  string "SHDR not support NRX format for input0" is another case). The decoder reads 50 % (`Decode Rate 50`): the planes
  are 4.2 MB apart, against 6.7 MB for plain `RAW10_SHDR2`, so a two-frame input is about 8.4 MB, not 13.3 MB (37 % less).
- **The real configuration runs:** `--sensor auto,0xf20c0000,1000` with `CAM_DIAG_POOL=8600000,2:4200000,3:1900000,2` and
  the daemon's 1920x1440 H.265 main at 15 fps: 15.02 fps for 25 s, longest gap 67 ms, 6.0 Mbit/s at CBR 6000, the sub stream
  and JPEG path running. 33.6 MB of pools.
- **What the picture shows** (the same night scene, linear single exposure against fused HDR): the fused frame shows more
  through the window glass (railings, structures behind it) and lifts shadows (pixels at or below 8: 2.9 % against 3.7 %); its
  95th percentile is lower (156 against 196), so the bright end is compressed harder. Nothing clips in either, so the
  highlight gain is untested: a scene with a bare lamp in view is needed (the lamp recording of `sensor_dbg4` was a
  different framing, so it is not a comparison).

Kernel debug interfaces that made the diagnosis possible [V]: `/proc/kflow_ctl_ipp/info` (per handle: `ctl_snd`/`ctl_end`
jobs, `new`/`push`/`new_failed` per output path, the engine stages with their input formats, `func_en` with `SHDR 1`),
`echo r dump_t > /proc/kflow_ctl_ipp/cmd` (a per-job timestamp table), `dump_hdl_all`, `dump_jobcfg`, and `echo r dump >
/proc/kdrv_{ife,ipe,dce,ime}/cmd` for each engine's configuration. The harness' `sensor_run.sh` collects them into `ipp.txt`.

Still to do for production use: a daemon graph with the separate pools and the HDR capture; the `[SHDR]` fusion tuning
(`IQT_ITEM_SHDR_PARAM`); the frame-rate cost (the sensor delivers two exposures per picture, so the picture rate is half the
sensor's: 15 pictures a second at the 30 fps mode); and the interplay with autofocus (all three of SHDR, AF and ETH are
refused; SHDR with AF worked here).

#### Switching the graph live (no restart)

The media thread tears the running graph down and builds it again with or without HDR, in the same process, with the
services (RTSP, MQTT, hardware thread, autofocus) left running. This is how the settings now apply
(`cam serve --diagnostic --set SECONDS:main_hdr=ON` drives it). As first measured, four switches in a row, plain to HDR
and back twice:

| | |
|---|---|
| teardown (stop, unbind, close, uninit of every module) | 140-180 ms |
| request to the first frame of the new graph | 0.86-0.93 s |
| gap in the recorded main stream | 0.5-0.7 s |
| main frame rate in every 20 s window | 14.6-15.1 fps, the same before and after |
| picture | luma range 49..153 on the plain graph, 30..180 with HDR, at each switch, as expected |
| kernel log | no `new_failed`, no failed buffers; `2-plane-SHDR` selected on each HDR build; the AI net's private buffers are reported "not all freed" at each uninit but reuse the same addresses, so nothing accumulates over four switches |
| exit | clean (`exit=0`), no crash, no watchdog |

What it took: nothing in the driver. The one obstacle was our own HDAL wrapper (`hdal/src/sys/mod.rs`), which latched
"one HDAL session per process" and refused a second `hd_common_init` with `HD_ERR_INIT` after the clean uninit
(`hdr_live1`). The vendor library accepts a second init (it logs `hd_common_init: already init?` and goes on), so the
latch is now released after a clean uninit, and never after a failed one.

**Soak, 200 switches, one every 8 s, with a viewer on each stream:** all 200 rebuilt, 850-1030 ms each (median 910),
clean exit, no kernel fault or failed buffer (two harmless `src obj is NULL` audio lines per build), file descriptors and
threads flat. The daemon's resident memory grew
about 5 kB per switch (see below). For most of the run main delivered about 6 fps on both graphs (sub 4),
and 15 fps for five minutes in the middle; a later run in better light held 15 fps across two switches, so the likely
cause is auto exposure slowing the sensor in the dim early morning, which was not proven.

**The leak was in `libhdal` [D, V].** `hd_logger_init_p` attaches 24 bytes of shared memory (`shmget` key
`0x474f4c48`, a process-shared mutex) with `shmat` at every init; `hd_logger_uninit_p` only calls `gmlib_proc_close` and
never `shmdt`. Each rebuild left one mapping and its page (5 attachments after 4 switches, 15 after 14; the heap did not
grow). The daemon now detaches the older ones after each init (`hdal/src/sys/logger_leak.rs`).

**A rebuild resets the ISP, so the picture settings are applied again.** Without that the sensor's direction reads
mirrored before a switch and flipped after it (`Sensor dir` `M:1/F:0` to `M:0/F:1` in `/proc/hdal/vendor/isp/info`),
and the picture is upside down. The graph now tells its tuner when a rebuild streams again, and the hardware thread
re-applies orientation, the IR mode and picture controls, and asks for an autofocus. Verified on the camera across two
switches: `M:1/F:0` before and after, picture upright.

Not tested: a switch during an autofocus search, each picture control (brightness, sharpness...) after a rebuild, and the
daemon's own workers across a rebuild in production (the diagnostic's hardware thread and autofocus kept running and logged normal moves, but production's
`on_ready`/`on_stopping` contract assumes one graph per process).

## Lens distortion

The optical barrel distortion at wide is real ([position3d.md](position3d.md)). The stock firmware does not correct it
in this camera:

- The tuning file carries a hardware geometry block, `[LDC]`: `geo_enable=1`, `geo_center_x/y=500` (of 1000), `geo_fov_gain
  =1024` (1.0), a 65-point radial gain LUT `geo_lut_g`, `geo_r_lut_gain`/`geo_b_lut_gain=4096` (colour fringing gains) and
  an optional 2D table. **All 65 LUT entries are 65535 (unity) [F]**, identical in the four day and night files, and the
  2D table is off (`lut_2d_enable=0`). Enabled but identity: nothing is bent.
- The generic `/mnt/src/isp/isp_os05a10_0.cfg` has `geo_enable=0`, and the ISP's separate geometric-correction function
  bit (`GDC`, 0x200) is not in the stock stack's `PROC func.(h)` (C) [V].
- The only distortion model in the firmware is `distortionk1`, `distortionk2` and `focal-length` in `device`, used for
  the 3D tracking and the 3D position box ([position3d.md](position3d.md)): it moves the *drawn box*, not the picture.
- The stock processes 2560×1920 (a 16-pixel crop each side of the sensor frame, the 12-bit 30 fps mode), the daemon
  2592×1944.

So correcting the picture would be new: `IQT_ITEM_LDC_PARAM` is item 43, 17192 bytes (the `[LDC]` fields, about 290 bytes,
then the 65×65 2D table, 16900 bytes; larger than the 4 KiB buffer the daemon's ISP calls use, so it needs its own safe
entry point). The 65-point radial LUT is a gain per radius from the centre, which suits a barrel correction (the fit in
`fit_lens.py` already gives a radial profile). The correction itself costs no CPU, but it crops or stretches the field of
view to hide the edge, and whether it works with 3D noise reduction and the 3-block memory budget has not been tried.

### What the hardware can do (opennovatek headers, `kdrv_dce.h`, and `kflow_videoprocess.ko` strings)

The geometric correction is the DCE (distortion correction engine) in the processor's pipeline, between the raw input and the
colour pipeline; the ISP drives it from the IQ item `LDC_PARAM` (43) [D]. It offers three things:

- **1D radial lens correction (`KDRV_DCE_DC`)**: `geo_lut_g[65]` (a 65-point gain table along the radius), `geo_dist_x` and
  `geo_dist_y` (the input distance factors), and a centre point (`KDRV_DCE_GDC_CENTER_INFO`, in pixels). It is what a
  barrel/fisheye lens needs, and 65 numbers are enough to describe a radial polynomial.
- **Chromatic aberration correction (`KDRV_DCE_CAC`)**: red and blue 65-point tables of signed offsets, with a gain each.
- **2D LUT warp (`KDRV_DCE_2DLUT_PARAM`)**: any warp as a grid of target coordinates, 65x65, 33x33, 17x17 or 9x9 (4225 words
  at most) with `lut_2d_y_dist_off`; this is the table the stock IQ file carries and that the stock identity table fills.
- **`KDRV_DCE_FOV_PARAM`**: `fov_gain` (1024 is 1x) scales the corrected picture down to keep the content that straightening
  would push out of frame, and `fov_bnd_sel` chooses how pixels from outside the sensor are filled (the edge pixel, or a fixed colour).

Which of them runs depends on the **stripe level** the processor starts with, printed in the kernel log at `hd_videoproc_init`:

| Level | Cut width | GDC (1D) | 2D LUT | Low delay | Seen |
|---|---|---|---|---|---|
| LV1 | 1280 | on | off after the cut | slow | the daemon's graph (log: `stripe LV1 = cut w>1280, GDC = on`) |
| LV2 | 2048 | off | off after the cut | fast | the vendor stack (a CNN graph forces LV2: `CNN on => stripe LV1, force to LV2!`) |
| LV3 | 2688 | off | works at 2592 wide (no cut) | middle | not seen |
| LV4 | 720 | on | off after the cut | not allowed | not seen |

The module's own rule: "CTL_IPP_FUNC_GDC must enable with cnn sram enable". So in the daemon's graph the **1D radial correction
and CAC are available now** (the width is cut, but GDC stays on) and the 2D LUT is not; the stock firmware runs at LV2 where
neither works at 2592, which is consistent with its identity table. How the level is selected is not in any header, parameter
or module option (`/sys/module/kflow_videoprocess/parameters` has only debug levels): it is a choice in `hd_videoproc_init`'s
path. A radial correction therefore needs no new graph: it is the IQ `LDC_PARAM` item with a `geo_lut_g` table and
the centre, plus `fov_gain` to keep the frame; the cost is a smaller field of view and the DCE's bandwidth.
Not tested: writing a non-identity `LDC_PARAM` to see the picture change.
