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

The sensor driver (`nvt_sen_os05a10.ko`) has seven modes [F, table read from `.data`]:

| Sensor frame | Output | fps | bits | Mode type |
|---|---|---|---|---|
| 2592×1946 | 2592×1944 | 60 | 10 | 1 |
| 2592×1946 | 2592×1456 (16:9) | 60 | 10 | 1 |
| 2592×1946 | 2560×1920 (what stock uses) | 30 | 12 | 1 |
| 2592×1946 | 2592×1944 | 15 | 12 | 1 |
| 2688×1946 | 2592×1944 | 30 | 10 | 2 |
| 2688×1946 | 2592×1456 | 30 | 10 | 2 |

The two wider 30 fps 10-bit modes (type 2) look like the sensor's built-in HDR, and match the stock's "builtin HDR"
code path [I]; the type values are not decoded against a header. Nothing here proves the sensor combines two exposures
in them, that the ISP then accepts the result, or that it fits the memory budget. The capture block's own rule (`libhdal.so`, `hd_videocap_set`, `HD_VIDEOCAP_PARAM_CTRL` case at 0x1bc3c [D]): if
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

**The daemon does not run the stock's sensor mode [V].** Stock captures `2560x1920 RAW12` (the 12-bit 30 fps linear
mode) and the ISP reports `PROC func.(h): C`. The daemon asks for `2592x1944` with `sen_mode` AUTO and gets `RAW10` (`vcap/info`
and `vprc/info`); the only 30 fps 10-bit modes in the table are the type 2 ones, so that is the mode it is in [I]. Its ISP
reports `PROC func.(h): 20C`, the same plus the geometric-correction bit (0x200), while the `vprc` function mask is the
same `03830000` as stock's. Why the bit is set, and whether the 10-bit mode is the sensor's built-in HDR or a plain
10-bit readout, is not known. It is the first thing to settle before touching HDR: 12-bit linear holds more shadow detail
than 10-bit before the tone curve, so the mode may matter more than any WDR setting.

### Sensor mode comparison on the camera [V]

`cam serve --diagnostic --sensor MODE,RAWBITS,CAPFUNC[,WxH]` (RAM-only) asks for another sensor mode, raw format, capture
function and capture size; the harness is `captures/quality/scripts/sensor_run.sh`. All runs: the plain graph (no 3D noise
reduction), 1920x1440 at 15 fps, CBR 6 Mbit/s, the saved Default view, night, 25 s of video.

| Request | Result |
|---|---|
| `auto,10,0` (the daemon's) | runs; `RAW10` 2592x1944 |
| `auto,12,0,2560x1920` (the stock's mode) | runs; `RAW12` 2560x1920; picture within the measurement noise of the 10-bit one (mean luma 91.1 against 91.7, p1/p50/p99 4/73/190 against 4/74/190, noise 5.1 dark and 4.9 mid-tone against 5.1 and 4.7) |
| `auto,0xf20c0000,1000,2560x1920`, `auto,0xf10c0000,1000,2560x1920` (compressed raw with the HDR function) | `hd_videocap_start` fails, -35 |
| `auto,12,1000,2560x1920` (HDR function on plain raw) | starts, the capture reports `SHDR 1`, but the ISP logs `SHDR frame number must > 1 (1)` and `Search SHDR SE_ID error`; the picture is black (mean 4) |

So 12-bit against 10-bit capture makes no difference that these measures can see in a dim scene with no highlights. HDR
is not a switch: the ISP wants two frames per exposure (frame number above 1, with the driver's `shdr_map` set up), which
the daemon's capture path (one output frame, `shdr_map` 0) does not provide. Whether the OS05A10's type 2 modes deliver
that is untested. The Default view contains no lamp (only street lights through the glass door; 99.9 % of pixels are
below 231), so highlight clipping was not exercised.

What can be set: `IQT_ITEM_WDR_PARAM` is IQ item 45 (744 bytes, the layout of the `[WDR]` block; the daemon's allowlist
does not carry it yet), `IQT_ITEM_SHDR_PARAM` and `SHDR_MODE`, `SHDR_TONE_LV` (21), and `IQT_ITEM_DR_LEVEL`. The sizes come
from the table at `nvt_iq.ko .data + 0x5a24`, names from `nvt_isp.ko`.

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
