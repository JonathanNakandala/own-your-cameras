# Runtime settings

Every setting is a Home Assistant entity of the `cam_<id>` device (`entity_category: config`,
[home-assistant.md](home-assistant.md)), command
`camera/<id>/<key>/set` (non-retained), retained state `camera/<id>/<key>/state` reporting the
**applied** value. Out-of-range or malformed payloads are rejected with a log line and change nothing.
The schema is one table, `cam::settings::specs()` (plus the picture items in `cam::isp_iq::ITEMS`); file
parsing, payload validation, HA discovery and the table below all derive from it (a host test keeps
this table identical to the code).

| Key | Name | Section | HA type | Range | First-run default | Applies |
|---|---|---|---|---|---|---|
| `mic_volume` | Mic volume | Audio | number | 0…100 % | 100 | live, media thread |
| `speaker_volume` | Speaker volume | Audio | number | 0…100 % | 100 | live, media thread |
| `aec` | Echo cancellation | Audio | switch | ON/OFF | OFF | live, media thread |
| `aec_noise_level` | AEC noise level | Audio | number | -60…-3 dB | -60 | live, media thread |
| `aec_echo_level` | AEC echo level | Audio | number | -60…-30 dB | -60 | live, media thread |
| `aec_notch_radius` | AEC notch radius | Audio | number | 0…1000 | 992 | live, media thread |
| `aec_leak_estimate` | AEC leak estimate | Audio | switch | ON/OFF | OFF | live, media thread |
| `aec_leak_value` | AEC leak value | Audio | number | 25…99 | 99 | live, media thread |
| `anr` | Noise reduction | Audio | switch | ON/OFF | OFF | live, media thread |
| `anr_suppress_level` | ANR suppress level | Audio | number | 3…35 | 30 | live, media thread |
| `anr_hpf_cutoff` | ANR high-pass cutoff | Audio | number | 0…1000 Hz | 160 | live, media thread |
| `anr_bias_sensitive` | ANR bias sensitivity | Audio | number | 1…9 | 9 | live, media thread |
| `mirror` | Mirror | Picture | switch | ON/OFF | stock `0_isp.cfg` `mirror` (else OFF) | live, ISP item 44 with readback |
| `flip` | Flip | Picture | switch | ON/OFF | stock `0_isp.cfg` `flip` (else OFF) | live, ISP item 44 with readback |
| `ir_to_night` | IR to-night threshold | Night vision | number | 0…4095 | 2300 | next auto tick / live |
| `ir_to_day` | IR to-day threshold | Night vision | number | 0…4095 | 1900 | next auto tick / live |
| `ir_hold` | IR switch hold | Night vision | number | 1…60 s | 4 | next auto tick / live |
| `ir_leds_at_night` | IR LEDs at night | Night vision | switch | ON/OFF | ON | next auto tick / live |
| `ir` | IR mode | Night vision | select | auto, day, night | auto | next auto tick / live |
| `led` | Status LED | camera | switch | ON/OFF | ON | live |
| `ptz_speed` | Speed | Pan & tilt | number | 100…720 pps | 720 | next move |
| `ptz_start_speed` | Start speed | Pan & tilt | number | 100…720 pps | 300 | next move |
| `ptz_ramp` | Ramp | Pan & tilt | number | 0…3000 ms | 1500 | next move |
| `ptz_hold_timeout` | Hold timeout | Pan & tilt | number | 1…60 s | 20 | next move |
| `tap_delay` | Tap delay | Pan & tilt | number | 0…3000 ms | 500 | next move |
| `zoom_speed` | Zoom speed | Lens | select | 20, 40, 60, 80, 100 | 80 | next zoom move |
| `autofocus` | Autofocus | Lens | switch | ON/OFF | ON | live |
| `af_watch_hold` | Autofocus watchdog hold | Lens | number | 10…300 s | 30 | live |
| `af_watch_drop` | Autofocus watchdog drop | Lens | number | 20…90 % | 60 | live |
| `af_move_drop` | Autofocus move drop | Lens | number | 50…99 % | 80 | live |
| `af_climb_drop` | Autofocus climb drop | Lens | number | 1…20 % | 2 | live |
| `main_profile` | Main profile | Main stream | select | Custom, 30 fps VBR, Detail 15 fps CBR, Low bandwidth, HDR 15 fps, HDR low noise 10 fps | Custom | main path restart (≤ 2 s) |
| `main_bitrate` | Main bitrate | Main stream | number | 256…8192 kbps | 6144 | main path restart (≤ 2 s) |
| `main_resolution` | Main resolution | Main stream | select | 2592x1944, 1920x1440, 1280x960 | 2592x1944 | main path restart (≤ 2 s) |
| `main_fps` | Main frame rate | Main stream | number | 5…30 fps | 30 | main path restart (≤ 2 s) |
| `main_codec` | Main codec | Main stream | select | H.264, H.265 | H.265 | main path restart (≤ 2 s) |
| `main_gdr` | Main gradual refresh | Main stream | switch | ON/OFF | OFF | main path restart (≤ 2 s) |
| `main_slice_split` | Main slice split | Main stream | switch | ON/OFF | ON | main path restart (≤ 2 s) |
| `main_rate_mode` | Main rate control | Main stream | select | CBR, VBR, EVBR | CBR | main path restart (≤ 2 s) |
| `main_qp_min` | Main quantiser minimum | Main stream | number | 0…51 | 10 | main path restart (≤ 2 s) |
| `main_qp_max` | Main quantiser maximum | Main stream | number | 0…51 | 45 | main path restart (≤ 2 s) |
| `main_static_time` | Main still-picture hold | Main stream | number | 0…20 s | 4 | main path restart (≤ 2 s) |
| `main_ip_weight` | Main key frame weight | Main stream | number | -100…100 % | 0 | main path restart (≤ 2 s) |
| `main_motion_aq` | Main motion quantiser shift | Main stream | number | -15…15 | 0 | main path restart (≤ 2 s) |
| `main_vbr_change` | Main VBR follow speed | Main stream | number | 0…100 | 50 | main path restart (≤ 2 s) |
| `main_still_frames` | Main EVBR still frames | Main stream | number | 1…4096 | 30 | main path restart (≤ 2 s) |
| `main_motion_ratio` | Main EVBR motion threshold | Main stream | number | 1…100 % | 50 | main path restart (≤ 2 s) |
| `main_still_qp` | Main EVBR still quantiser | Main stream | number | 0…51 | 30 | main path restart (≤ 2 s) |
| `main_aq` | Main adaptive quantisation | Main stream | switch | ON/OFF | ON | main path restart (≤ 2 s) |
| `main_aq_strength` | Main adaptive quantisation strength | Main stream | number | 1…8 | 3 | main path restart (≤ 2 s) |
| `main_aq_range` | Main adaptive quantisation range | Main stream | number | 0…8 | 8 | main path restart (≤ 2 s) |
| `main_row_rc` | Main row rate control | Main stream | switch | ON/OFF | ON | main path restart (≤ 2 s) |
| `main_deblock_idc` | Main deblocking filter | Main stream | number | 0…6 | 0 | main path restart (≤ 2 s) |
| `main_deblock_alpha` | Main deblocking alpha | Main stream | number | -12…12 | 0 | main path restart (≤ 2 s) |
| `main_deblock_beta` | Main deblocking beta | Main stream | number | -12…12 | 0 | main path restart (≤ 2 s) |
| `isp_3dnr` | 3D noise reduction | Picture | switch | ON/OFF | ON | video restarts (about 1 s) |
| `main_hdr` | HDR | Picture | switch | ON/OFF | OFF | video restarts (about 1 s) |
| `main_direct` | Direct capture | Picture | switch | ON/OFF | ON | video restarts (about 1 s) |
| `sub_codec` | Sub codec | Picture | select | H.264, H.265 | H.264 | after reboot |
| `sub_rate_mode` | Sub rate control | Picture | select | CBR, VBR | CBR | after reboot |
| `isp_brightness` | Brightness | Picture | number | 0…200 | stock `0_isp.cfg` `brightness` (else 100) | live, with readback |
| `isp_contrast` | Contrast | Picture | number | 0…200 | stock `0_isp.cfg` `contrast` (else 100) | live, with readback |
| `isp_saturation` | Saturation | Picture | number | 0…200 | stock `0_isp.cfg` `saturation` (else 100) | live, with readback |
| `isp_sharpness` | Sharpness | Picture | number | 0…200 | stock `0_isp.cfg` `sharpen` (else 100) | live, with readback |
| `isp_hue` | Hue | Picture | number | 0…360 | stock `0_isp.cfg` `hue` (else 0) | live, with readback |
| `isp_noise_reduction` | Noise reduction (2D) | Picture | number | 0…200 | 100 | live, with readback |
| `isp_exposure` | Exposure compensation | Picture | number | 0…32 | 16 | live, with readback |
| `isp_anti_flicker` | Anti-flicker | Picture | select | 50 Hz, 60 Hz | stock `0_isp.cfg` `antiflick` (else 50 Hz) | live, with readback |

Cross-field rules: `ir_to_night` > `ir_to_day`; `ptz_start_speed` ≤ `ptz_speed`. A change that breaks
them is rejected; a file that breaks them loads both fields' defaults.

## Main profiles (`main_profile`)

A profile is a named bundle of main stream settings chosen as one, for switching between ways of running the camera
without setting five things by hand. Choosing one puts all its settings in force together (or none, if they break a
rule between fields) and restarts the video once. Only the bundle's own settings count: the rest stay as
they are, so changing, say, the adaptive quantisation strength leaves the profile alone, while changing the bitrate
makes the select read **Custom**. The select is never stored independently of the settings: it is worked out from them
at every load and change, and choosing **Custom** itself changes nothing.

| Profile | Size | Frame rate | Codec | Rate control | Bitrate | HDR | 3D noise reduction |
|---|---|---|---|---|---|---|---|
| 30 fps VBR | 2592x1944 | 30 | H.265 | VBR | 1500 kbps | off | on |
| Detail 15 fps CBR | 2592x1944 | 15 | H.265 | CBR | 4500 kbps | off | on |
| Low bandwidth | 1280x960 | 15 | H.265 | VBR | 800 kbps | off | on |
| HDR 15 fps | 2592x1944 | 15 | H.265 | CBR | 6000 kbps | on | off |
| HDR low noise 10 fps | 2592x1944 | 10 | H.265 | CBR | 6000 kbps | on | on |

These are starting points: the first is the setting in use on the test camera, the second is the detail knee measured
below, the third has not been measured, the last two are the HDR graphs as measured (below). **HDR low noise has no
snapshots** while it runs; choosing another profile brings them back. Everything in a profile applies at once.

## Changes that rebuild the video graph

HDR, 3D noise reduction, direct capture and, with noise reduction on, a change between the full-size main stream and a
smaller one decide how the video graph is built. Such a change takes the graph down and builds it again inside the
running daemon: about a second without video or audio, viewers stay connected, and MQTT, pan/tilt and zoom are not
touched. The picture settings and orientation are applied to the new graph and autofocus runs once. Bitrate, frame
rate, codec and rate control restart only the main encoder, as before.

## Direct capture (`main_direct`)

The sensor's lines go straight into the video processor instead of through two raw frames in memory
(`docs/hardware/direct-mode.md`): the same picture, with about 13 MB of video memory free. On by default. Like HDR and
3D noise reduction it has a trial: a start that uses it is counted in `/mnt/para/cam-direct.trial` until both streams
have delivered for three minutes, and after two starts that never got there the next one runs without it.

## HDR (`main_hdr`)

Two exposures of the sensor fused into one picture (`docs/hardware/wdr-and-lens-correction.md`, "Two-frame HDR
experiment"): more shadow and window detail in a night scene, no crushed blacks. The graph differs from the plain one:

| | plain graph | HDR graph |
|---|---|---|
| sensor | one frame, 30 fps | two frames (stagger mode), one picture from each pair, 15 pictures/s |
| raw format | 10-bit | 12-bit compressed (NRX), a third less memory |
| memory | one pool of 4 sensor-size blocks | raw 2 x 8.6 MB, main output 3 x 4.2 MB, sub and snapshots 2 x 1.9 MB |
| main stream | up to 2592x1944 | up to 2592x1944 at 15 fps with direct capture; without it at most 1920x1440, and a larger request runs 1920x1440 |
| 3D noise reduction | with the full-size main stream | optional, see below |

It applies at once, on a trial of its own as 3D noise reduction has one (`/mnt/para/cam-hdr.trial`, [`crate::denoise`]):
a start that uses it counts as unproven until both streams have delivered for three minutes, and after two unproven
starts the next runs without HDR and, once healthy, the one after tries again.

**With 3D noise reduction as well** (`isp_3dnr` on too) the video processor cannot keep up with the sensor in direct
capture, so the graph buffers the raw frames in memory, which leaves almost none: while both are on

- direct capture is off (the `main_direct` setting itself is not changed);
- there are **no snapshots**: a snapshot request is answered with an error;
- the main stream is the full 2592x1944, at most 10 fps and 6144 kbit/s;
- the sensor runs at 20 fps instead of 30;
- the main encoder's output ring holds 1.6 s instead of 3.

Turning either one off restores snapshots and direct capture.

## Main codec and first-run size (`main_codec`)

`main_codec` is `H.265` by default and live (the main encoder restarts, a few milliseconds); `H.264` is the other
choice. The first-run main stream is the full sensor frame, 2592x1944 at 30 fps and 6144 kbit/s, which is also what
lets 3D noise reduction run. Only the main stream has the choice: the sub stream stays H.264.

- **H.265** is the same picture at about half the bitrate: on frames from this camera it scored at 0.5 Mbit/s what
  H.264 scored at 1 Mbit/s, and at 1 Mbit/s nearly what H.264 scored at 2 [V]. It runs with 3D noise reduction,
  gradual refresh and slice split at 15 and 30 fps, and the CPU load is the same [V]. The encoder takes Main
  profile at level 5.1 and writes the same full-range colour flags as H.264.
- **The defaults go together:** at 30 fps each frame gets half the bits it gets at 15, which is why the first-run
  bitrate is the 6144 kbit/s it is. 30 fps at full size works with 3D noise reduction on, the default. Without
  it (the setting off, or held back after failed starts) the plain graph gives all outputs one pool of four
  sensor-size buffers, and above 15 fps a wide main stream starves the sub stream (1 frame in 10 s at 30 fps [V]).
  The daemon therefore runs a main stream wider than 1280 at 15 fps at most there. `main_fps` keeps the value you
  set, its state shows what runs, and the log says why.
- **Settings saved by an older firmware keep their values.** A camera whose file already says `main_fps = 15` or
  `main_bitrate = 4096` keeps them; only `main_codec`, which was not in the file, takes the new default. Change those
  two over MQTT (or delete the lines) to move to the new first-run values.
- **Slice and refresh rows:** H.265 counts rows in coding tree units of 64 lines against H.264's 16-line macroblock
  rows. The daemon converts, so slices are the same height either way (8 H.264 rows are 2 H.265 rows) and gradual
  refresh covers the picture in the same time. Both units are measured on the camera [V].
- **Changing the codec disconnects the main stream's viewers.** Their session description (the codec and its
  parameter sets) no longer fits, so the RTSP server ends their video and they reconnect to get the new one [V].
  The sub stream, audio and the other paths are not touched.

What a client sees: RTSP carries H.265 as RFC 7798 with the parameter sets in the session description. Media2 reports
the encoder as `H265` for Profile T clients. Media1 has no H.265 in its schema; cameras that stream it still put the
value `H265` there, and so does this one, so a Media1 client that only accepts `H264` (Home Assistant's ONVIF
integration filters on exactly that) does not list the main profile: use H.264 for the main stream there. See
[shared/onvif.md](../../../../docs/shared/onvif.md#video-codec).

## 3D noise reduction (`isp_3dnr`)

On by default; a change rebuilds the video graph (above). It needs the **2592x1944** main stream: the video processor's temporal noise reduction
compares each frame with the previous one at the processor's input size, and the main encoder reads that frame
directly. With another main size, including the 1920x1440 first-run default, the setting is stored and the daemon runs
the plain graph (and says so in its log): the setting only has an effect once the main stream is 2592x1944.
A change of `main_resolution` away from 2592x1944 rebuilds the graph without it, and back with it; `main_fps` and
`main_bitrate` change live as usual. Night frames carry about 65 % less noise
at the same bitrate ([hardware/isp-iq.md](hardware/isp-iq.md#3d-noise-reduction-in-the-video-processor-isp_3dnr)).

Safety: before the daemon first builds a graph with it, it writes the marker `/mnt/para/cam-3dnr.trial`, and deletes
it once both streams delivered for 180 s. The marker counts the starts that never got that far. One is
tolerated (a reboot or power cut inside the trial must not turn the feature off); after two the next start runs the
plain graph and logs why. When that plain start has run healthy for 180 s it lowers the count, so the start after it
tries once more: a graph that really does not work costs one reset per reboot, never the three counted starts.
Turning `isp_3dnr` off removes the marker. A marker that cannot be written means no 3D noise
reduction.

## Rate control and encoder quality (`main_rate_mode` and the settings around it)

Everything here applies to the main stream, restarts the main encoder like the other main-stream settings, and defaults
to what always ran: constant bitrate, quantiser 10 to 45, and the driver's own adaptive quantisation, row-level rate
control and deblocking (the last three are written only when a setting differs from the driver's start; a retune
writes them back).

| Setting | What it is |
|---|---|
| `main_rate_mode` | `CBR`, `VBR` or `EVBR`. Fixed quantiser is left out: with H.265 it dereferences a null pointer in the kernel driver and the encoder is gone until a reboot [V]. |
| `main_qp_min`, `main_qp_max` | The quantiser (0 to 51, higher is coarser) the rate control keeps to. |
| `main_static_time`, `main_ip_weight`, `main_motion_aq` | Seconds a still picture is held, key frame against other frame bits (-100 to 100 %), quantiser shift by motion (-15 to 15). |
| `main_vbr_change` | VBR: how soon after a change the rate control follows (0 to 100). |
| `main_still_frames`, `main_motion_ratio`, `main_still_qp` | EVBR: frames before a picture counts as still, how much of a frame may move, the still quantiser. |
| `main_aq`, `main_aq_strength`, `main_aq_range` | Adaptive quantisation: on, strength (1 to 8), how far the quantiser moves per block (0 to 8). |
| `main_row_rc` | Row-level rate control, on in the driver. |
| `main_deblock_idc`, `main_deblock_alpha`, `main_deblock_beta` | The in-loop deblocking filter: 0 filters everywhere, 1 not at all, alpha and beta -12 to 12. |

### What each one buys [V]

Measured on one camera, in its own saved view, 2592x1944 at 30 fps, H.265, 3D noise reduction, slices, key frame every
second. Method and scripts: a RAM-only `cam serve --diagnostic` steps through the variants live (`--set`), going first to
the saved Default preset (`--goto`); each 36 s slot is scored against the temporal mean of the best-quality (8 Mbit/s)
slots on both sides of it, so the slow change of the light cancels. A single frame cannot be compared with a clean
source (there is none, and a blurrier stream sits closer to a noise-free mean), so the score is the **fine detail the
recording keeps**: its mean picture's luma against a lightly blurred copy, as a percentage of the reference's.

**Bitrate (constant bitrate).** Detail kept, the same in daylight and with the IR light:

| kbit/s | 1000 | 1500 | 2000 | 3000 | 4500 | 6144 |
|---|---|---|---|---|---|---|
| detail kept, day | 82 % | 89 % | 92 % | 95 % | 98 % | 99 % |
| detail kept, night | 81 % | 87 % | 90 % | 96 % | 97 % | 99 % |
| key frame size | 105 KB | 159 KB | 210 KB | 271 KB | 332 KB | 373 KB |

Each doubling of the bitrate below 3 Mbit/s buys 6 to 7 points; above it the curve flattens. The knee is 2 to 3 Mbit/s
for a 5 megapixel picture; 3 Mbit/s keeps about 95 % of the detail an 8 Mbit/s stream does, and the 1987 kbit/s that
Home Assistant sets keeps about 90 %. H.265 is what makes these figures usable; the same bitrates would be far lower
quality in H.264.

**Rate control mode.** At the same target, VBR and EVBR do not keep more detail per bit than constant bitrate. They
spend less when the picture is calm and then lose the difference:

| target kbit/s | mode | spent kbit/s | detail kept, day | detail kept, night |
|---|---|---|---|---|
| 1500 | CBR | 1548 | 89 % | 87 % |
| 1500 | VBR | 1548 | 89 % | 88 % |
| 1500 | EVBR | 1550 / 1242 | 89 % | 84 % |
| 3000 | CBR | 3073 | 95 % | 96 % |
| 3000 | VBR | 3084 / 2267 | 95 % | 91 % |
| 3000 | EVBR | 1469 / 1137 | 87 % | 84 % |

So a lower, steadier bill is not the same as the same picture for less: with EVBR the camera's recording or network bill
drops by half in a calm room and the picture drops with it. Use CBR for a fixed picture, EVBR only to save bits knowingly.

**Moving camera.** A second campaign panned the camera 2000 steps and back four times a minute (about 4 s per move) while
each setting ran for a minute [V]. Bitrate is the part that measured cleanly; the picture score did not (see below).

| Mode, target kbit/s | average | while moving | once still | busiest second |
|---|---|---|---|---|
| CBR 1500 | 1525 | 1487 | 1516 | 1961 |
| VBR 1500 | 1247 | 1397 | 1106 | 1848 |
| EVBR 1500 | 1208 | 1505 | 973 | 3885 |
| CBR 3000 | 2996 | 2951 | 2997 | 3855 |
| VBR 3000 | 2259 | 2721 | 1871 | 3963 |
| EVBR 3000 | 1633 | 2364 | 1083 | 3645 |

CBR holds its target. VBR averages 17 to 25 % under it, spending most while the camera moves. EVBR averages 20 to 45 %
under, drops to about a third of the target once the picture is still, and its busiest second reached 2.6 times a
1500 kbit/s target. For a mobile link that means a lower average but peaks above the target, so a link sized for the
target needs CBR. The holds at the two ends of the pan did not return to exactly the same view and focus (the reference
slots scored 80 to 150 % against each other), so how much detail each mode kept after a move was not measured.

**The other settings** change the detail kept by this much against the default at the same bitrate (two campaigns, at
1.5 and 3 Mbit/s; the measurement's own spread is about 3 points, so only a change in the same direction at both
bitrates, or one of 5 points or more, means something):

| Setting | change in detail kept | verdict |
|---|---|---|
| `main_aq_strength` 6 (default 3) | -8 and -10 | loses detail: strong adaptive quantisation smooths texture. Keep it at 3 or less. |
| `main_aq` off | +2 and +3 | at most a small gain; the effect is near the noise. |
| `main_deblock_idc` 1 (off) | -4 and -3 | does not help. |
| `main_deblock_alpha` and `beta` +6 | -4 and -6 | loses detail. |
| `main_deblock_alpha` and `beta` -6 | +2 and +1 | within the noise. |
| `main_ip_weight` -30 | -8 and -6 | smaller key frames cost the pictures after them; do not use. |
| `main_ip_weight` +30 | -9 and +4 | not consistent. |
| `main_qp_min` 22 | -2 and -17 | a floor this coarse leaves the budget unspent (1267 of 3000 kbit/s). Keep it low. |
| `main_qp_max` 38 or 51, `main_motion_aq` +-8, `main_static_time` 0 or 12, `main_row_rc` off | -3 to -1 | no effect beyond the noise. |

Nothing beat the defaults by more than the noise. The one setting worth moving is the bitrate. Limits: one scene, a still
room with cats at times (a moving scene was not measured, and motion is where VBR's saving and a larger frame budget
matter most), a single sample per setting and bitrate, and fidelity scores (VMAF, SSIM) too erratic to rank settings
in a room where the light and the cats change; they and the raw numbers are in the (git-ignored) harness under
`captures/quality/`.

## Sub stream codec and rate control (`sub_codec`, `sub_rate_mode`)

The sub stream is 640x480 at 10 fps with a 512 kbit/s target and a key frame every second; only its codec and rate
control can be changed (after a reboot, like `isp_3dnr`). Defaults stay H.264 and CBR, as before. H.265 with VBR was
run for 260 s with the main stream retuned twice and the camera panned four times [V]: sub delivered 2600 frames at
exactly 10.0 fps, longest gap 234 ms, no decode errors, no stall or revert, and averaged 166 kbit/s in a calm room
(30 times 4 kB key frames at about 16 kB each, P frames about 0.5 kB) against 512 kbit/s with CBR. Players that cannot
show H.265 live (some browsers and recorders) need H.264 here.

## Gradual refresh (`main_gdr`)

Off by default; live (the main encoder restarts, 4 to 15 ms). With it on, the main stream no longer sends a full key
frame every second. The encoder's gradual decoder refresh instead re-codes a band of rows of every frame without
reference to earlier frames, so the whole picture is refreshed once a second (9 rows a frame at 2592x1944 and 15 fps)
and a viewer that lost a packet is clean again within a second, as before. A full key frame still comes every
8 s (the encoder takes no interval of 0) and whenever a viewer joins: the encoder ignores its own "key frame now"
request, so the daemon briefly restarts it (the first frame after a start is a key frame), at most once a second.
The ONVIF relay output `gradual_refresh` switches the same setting.

Measured on a camera at 2592x1944, 15 fps, 4096 kbit/s with 3D noise reduction [V]:

- key frames: one per second off; one per 8 s plus one per joining viewer on;
- each remaining key frame is larger (about 340 KB against 205 KB: the constant bitrate controller spends what the
  missing ones saved), so the burst per key frame is not smaller, there are just 8 times fewer of them;
- viewers joining with a 2 s timeout got video at once; a viewer already watching lost at most one frame (0.13 s
  gap) to each join; no decoder errors over TCP or UDP, no lost UDP packets in 35 s either way.

**Why it is off by default.** The encoder's refresh itself works: starting a decoder in the middle of a capture,
every band of the picture was correct within 31 frames at 30 fps, H.265 and H.264, and never without it [V]. What
surrounds it costs more than it saves on a home network:

- every viewer that joins restarts the encoder for a key frame, and everyone already watching loses a frame
  (measured: one 80 ms hole per join);
- a viewer that falls behind resumes at a key frame. The RTSP hub asks for one (at most every 4 s), which is the
  same restart; before it did, such a viewer froze for up to 8 s;
- damage from a lost packet heals over a whole refresh cycle instead of at the next one-second key frame;
- recorders that cut files at key frames (Frigate segments, go2rtc HLS) get one every 8 s.

Worth turning on when a client shows a broken band at every key frame over a weak link. A camera whose settings
file already says `main_gdr = true` keeps it; switch it off over MQTT or the ONVIF relay.

## Slice split (`main_slice_split`)

On by default ([why](#what-a-phone-decodes)); live (the main encoder restarts, 6 to 13 ms). With it on, every main-stream frame is cut into slices of
8 macroblock rows (16 slices at 2592x1944, 12 at 1920x1440, 8 at 1280x960), each one an independently decodable piece
that travels in its own RTP packets. A lost packet then breaks only its slice; without it the decoder loses everything
from the hole to the bottom of the frame, until the next key frame (or the next gradual refresh cycle). The ONVIF relay
output `slice_split` switches the same setting; it combines with `main_gdr` and `isp_3dnr`.

Measured [V]: the camera's encoder reported the split and the stream carried exactly 16 slices a frame at 2592x1944
(1 with it off); ffmpeg over TCP and UDP decoded it without errors. The damage was measured offline on raw captures
from the camera, cut into RTP packets as this server does, with one packet lost and the receiver keeping what arrived
before the hole (as ffmpeg-based clients do), while the camera panned:

| One lost packet in | One slice a frame | 8-row slices |
|---|---|---|
| a key frame | 27 % of the picture wrong (up to 32 %), for a second | 2.9 % (up to 7.7 %) |
| a P frame | 12 % (up to 46 %), for about 7 frames | 1.6 % (up to 3.6 %) |

In a still scene both are small (about 2 % against nothing visible), because the decoder hides a lost band by copying
it from the previous frame. The cost is a little bitrate efficiency (prediction does not cross slice borders; not
measured here) and more, smaller packets: a P frame at 4096 kbit/s left as about 22 packets instead of 19.

## What a phone decodes

The main stream's defaults use only what Android's own decoders must handle, so a phone viewer such as tinyCam
decodes them in hardware:

- **Slice split:** several slices a frame, sent in order, are part of every H.264 profile. Android requires
  Baseline and Main profile decoders; only arbitrary slice order (ASO), flexible macroblock order (FMO) and redundant
  slices are optional, and the encoder uses none of them.
- **Gradual refresh** (off by default): the refresh bands are ordinary intra blocks inside P frames, and a joining
  viewer still starts at a real key frame, so no decoder support beyond plain P frames is needed.
- **Colour range:** the video processor writes luma over the whole 0 to 255 range, and both H.264 streams say
  so in their VUI (full range, BT.709 primaries and transfer, BT.601 matrix as in JPEG). Without the flag, which
  the vendor stack never sends, a player assumes 16 to 235 and clips what lies outside: 8 to 20 % of the picture
  in frames from this camera, mostly shadows [V]. Not a setting; a player that ignores the flag shows what it
  showed before.
- **H.265:** the S24 Ultra's decoder handles it in hardware, and Android lists H.265 Main among the supported
  decoders ([formats](https://developer.android.com/media/platform/supported-formats)). Other phones and players vary.
  `main_codec` goes back to H.264 for anything that cannot play it.
- **Profile and level stay at the vendor's High profile, level 5.1.** Android guarantees only Main profile at level
  3.1, but current phones decode High profile at 5.1 and above in hardware (a Galaxy S24 Ultra, for one), and High
  profile's CABAC and 8x8 transform give a better picture at the same bitrate. The level is kept at 5.1 even for
  smaller sizes, as the vendor stack does. (H.264 only: H.265 runs Main profile at 5.1.)

Sources: [Android supported media formats](https://developer.android.com/media/platform/supported-formats),
[Android 16 Compatibility Definition, 5.3.4 H.264](https://source.android.com/docs/compatibility/16/android-16-cdd).

## Persistence

`/mnt/para/cam-settings.toml` (a RAM path, `/mnt/tmp/cam-settings.toml`, for `cam serve --diagnostic`),
written only by the daemon, mode 0600: temp file, `fsync`, rename, directory `fsync`.

- **Save window:** a change is written within 10 s of the **first** unsaved change and is never
  postponed by later changes, so a slider burst costs one write per 10 s and a power cut loses at most
  the last 10 s.
- Flushed on orderly shutdown and before an MQTT reboot. A failed write stays pending, is retried one
  window later and shows in the `settings` sensor.
- Absent file: first-run defaults. Unreadable/invalid file or field: that field's default, one log line,
  the diagnostic `settings` sensor reads `invalid: <keys>`; never a startup failure (three failed starts
  would hand the camera back to the vendor stack). Unknown keys are ignored, so a downgrade keeps working.
- First-run defaults from the stock `/mnt/para/0_isp.cfg` (read, never written): `mirror`, `flip` and
  the picture levels (`v·200/255`, hue rotated so 128 = 0°, `antiflick` 1 = 60 Hz).
- `cam preflight` does not require the file.

## Not exposed, and why

- AEC `filter_length`, `frame_size`, `lb_channel`: they size AEC buffers inside the `aec_max` envelope
  and have no audible value without a loopback route ([hardware/audio.md](hardware/audio.md)).
- Watchdog and health budgets: a wrong value resets the camera or masks a hung boot.
- Sub-stream parameters: the sub stream feeds every HA tile and stays 640×480 full-frame.
- Any non-4:3 or cropped main size: the main stream is always the full sensor frame scaled.
- Presets (named in `cam.toml`; `preset_save/set` saves a position, [home-assistant.md](home-assistant.md)),
  MQTT/Wi-Fi/RTSP credentials (they stay in the hand-written private files).

## Main stream: measured envelope and the stall guard

Measured on the tested unit: every size is the full 4:3 sensor frame (no crop; main and sub show the same
field of view). Changes restart the main path alone; the main stream's longest gap was 0.2 s (limit 2 s), and a
go2rtc stream of the main path followed every change by itself, including 2592×1944. Ring: the main path config is sized for 2592×1944 at
8.192 Mbit/s at startup (12.1 MiB ring), so a raise never re-opens it.

| Main | Main delivered | Sub stream (10 fps) |
|---|---|---|
| 1280×960 at 10–30 fps | as set | 10 fps |
| 1920×1440 at 5–15 fps | as set | 10 fps |
| 1920×1440 at 20 / 25 / 30 fps | as set | **0 / 5 / 0 fps** |
| 2592×1944 at 5–15 fps | as set, up to 8.2 Mbit/s | 10 fps |
| 2592×1944 at 20 fps | 10 fps | 10 fps |
| 2592×1944 at 25–30 fps | as set | 0 fps (camera reset before the guard) |

A sub stream that stops delivering trips the watchdog's 5 s encoder budget and resets the camera, and a
persisted value would repeat that every boot. So a main-stream change, and a non-stock persisted main
stream at boot, are on probation for 10 s: if either stream is silent for 2 s the media thread restores
the previous (at boot: stock) main stream and the `settings` sensor reports the refusal. After a refused
live change the store saves what runs. What the camera fell back to at startup is only shown: your saved values
stay, and the next start tries them again. Resolution and fps stay independent settings; combinations the encoders
cannot
sustain are refused by measurement, not by a table. Highest sustained bitrate: 8.2 Mbit/s
(2592×1944 at 30 fps, before the sub stream's starvation was known).
