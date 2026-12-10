# Direct mode: the capture feeds the video processor without raw frames in memory

Normally the capture engine writes each raw frame to memory and the video processor reads it back. In direct mode the
sensor's lines go straight into the processor. It is the default (`main_direct`, [settings.md](../settings.md)), after
the measurements below on the camera in December 2026.

## What it takes

- Capture output function `DIRECT` (`HD_VIDEOCAP_PARAM_FUNC_CONFIG`, id 5, `out_func = 1`).
- Processor input function `DIRECT` (`HD_VIDEOPROC_PARAM_FUNC_CONFIG`, `in_func = 1`) **on the control path**, right after
  the device config. Set only on an output path it is silently too late, and the bind fails with
  `[direct] vcap cannot bind before vprc open!`.
- At teardown the processor stops before the capture (normally it is the other way round).

## Measured

| Run | Result |
| --- | --- |
| 2592x1944, 15 fps, no 3D noise reduction | 15 fps, picture good, clean exit, no failed buffers |
| 2592x1944, 30 fps, 3D noise reduction | 30 fps, picture good, no failed buffers, clean exit |
| HDR, 1920x1440, 15 fps | 15 fps, two-frame HDR active (`SHDR 1`, flow `dir_raw`), snapshots work, clean exit |

The capture's status counts frames processed and none pushed to memory.

## Memory

The pools are resized for direct mode (`direct_pools` in `cam/src/pipeline.rs`): the raw-frame pool goes, and the
capture's few 14 kB blocks get a pool of their own. Without that pool each of them occupies a block meant for a
picture, which cost the processor 46 failed buffer requests in a minute in the graph without 3D noise reduction.

Free in the graphics memory area, from `/proc/hdal/comm/info`:

| Graph | Normal | Direct, resized pools |
| --- | --- | --- |
| 3D noise reduction | 1.5 MB | 14.9 MB |
| HDR | 0.3 MB | 14.8 MB |
| neither | not read | 5.6 MB |

HDR in direct mode also takes a 1.9 MB ring buffer (`vdocap0.ctrl.ring_buf`) outside the common pools, for the second
exposure. With the normal pools left in place there was no room for it and the snapshot encoder failed to start.

## Picture quality

One process flipping between the two every 70 s (`CAM_DIAG_DIRECT_FLIP=70`, a live graph rebuild each time), so the
camera never moves: 3D noise reduction, 2592x1944 at 30 fps, CBR 4500 kbit/s, autofocus off, three segments of each.

| | Normal | Direct |
| --- | --- | --- |
| Temporal noise (median over 16x16 blocks) | 0.784 - 0.798 | 0.777 - 0.796 |
| Fine detail (mean absolute Laplacian) | 3.94 - 4.11 | 3.92 - 4.11 |
| Bitrate, kbit/s | 4489 - 4620 | 4589 - 4618 |

No difference beyond what two segments of the same mode show (daylight was changing). Scores:
`captures/quality/scripts/direct_score.py`. With autofocus on, one segment of six came out sharper than the other five;
with it off none did, so that was where the search landed after a rebuild.

Not compared: HDR direct against HDR normal, night/IR, moving subjects.

## Full-resolution HDR

With the raw frames gone there is room for a 2592x1944 main stream in HDR: 15 fps for the whole run, no failed
buffer request, 5.4 MB of graphics memory free, clean exit (a run of about a minute).

## HDR with 3D noise reduction

**Not possible in direct mode.** Both functions start and one frame comes out, then the processor overflows
(`IFE Buffer overflow`, `ime: direct mode frame error`): the HDR sensor mode delivers a line every 13.3 us and the
driver puts the front end's own limit at 12.9 us at this width, which leaves nothing for the reference traffic. The
same with every companion function of noise reduction (WDR and the rest) left off.

**Possible with direct capture off**, and built in: with `main_hdr` and `isp_3dnr` both on, the graph at start is, at
2592x1944:

- raw frames buffered in memory, with pools of 480 000 x 2, 3 850 000 x 2, 5 680 000 x 2 and 7 580 000 x 2 bytes;
- the sensor at 20 fps and the main stream at most 10. With the sensor left at 30, only about 20 frames a second got
  a raw buffer (only two fit) and the encoder's 10-in-30 came out as 6.7 fps;
- no snapshot stream, whose encoder and buffers had to go;
- a smaller main encoder ring (1.6 s at 6 Mbit/s instead of 3 s at 8.2; the driver wants at least 1.5 s);
- the SHDR function named again in the control write that enables noise reduction (`videoproc_enable_3dnr` replaces
  the functions, which would switch HDR off).

Measured over 15 s: 151 frames (10 fps) at 6.2 Mbit/s, no failed buffers, about 150 kB of graphics memory left,
picture sharp, no overflow, clean exit. The next starts with plain HDR (15 fps) and 30 fps came up with direct capture
and snapshots again. Not measured: whether the picture is less noisy than HDR alone, and anything longer than a
minute or two.

## One-hour run

3D noise reduction, 2592x1944 at 30 fps, autofocus on, a viewer on each stream, a pan/tilt move every ten minutes
(`captures/quality/scripts/direct_soak.sh`). Sampled every minute:

- main 30.0 fps and sub 10.0 fps in all 60 samples, no decode errors;
- no failed buffer request, free graphics memory the same in every sample (14.9 MB);
- the daemon's resident memory went from 5.0 to 5.4 MB, nearly all in the first half hour;
- five kernel error lines in the first minute, none in the other 59; clean exit.

## Not tested

Runs longer than an hour; night and IR; a live rebuild between HDR and direct; lens correction (the driver refuses digital image stabilisation in direct mode);
30 fps without 3D noise reduction; autofocus accuracy; CPU or temperature differences beyond noise (busy time was about
the same).
