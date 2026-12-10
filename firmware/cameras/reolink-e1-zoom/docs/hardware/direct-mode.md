# Direct mode: the capture feeds the video processor without raw frames in memory

Normally the capture engine writes each raw frame to memory and the video processor reads it back. In direct mode the
sensor's lines go straight into the processor. Tried on the camera in December 2026 as an experiment:
`CAM_DIAG_DIRECT=1 cam serve --diagnostic ...`. Production does not use it.

## What it takes

- Capture output function `DIRECT` (`HD_VIDEOCAP_PARAM_FUNC_CONFIG`, id 5, `out_func = 1`).
- Processor input function `DIRECT` (`HD_VIDEOPROC_PARAM_FUNC_CONFIG`, `in_func = 1`) **on the control path**, right after
  the device config. Set only on an output path it is silently too late, and the bind fails with
  `[direct] vcap cannot bind before vprc open!`.
- At teardown the processor stops before the capture (normally it is the other way round).

## Measured

| Run | Result |
| --- | --- |
| 2592x1944, 15 fps, no 3D noise reduction | 15 fps, picture good, clean exit |
| 2592x1944, 30 fps, 3D noise reduction | 30 fps, picture good, no failed buffers, clean exit |

Each run was about a minute. The capture's status counts frames processed and none pushed to memory.

**Memory.** With 3D noise reduction the pool of two raw frames (2 × 6.4 MB) was never touched, and only one of the two
reference buffers (5.8 MB each) was taken. The pools are still sized for the normal graph, so nothing is freed yet. The
capture still takes two small blocks (14 kB asked each) from whichever pool fits first: without 3D noise reduction, with
its single pool of large blocks, that cost the processor 46 failed buffer requests, so the pools need a small entry for
them.

## Not tested

Resized pools; a long run; HDR (the driver has a direct path for two-frame capture); a live graph rebuild; lens
correction (the driver refuses digital image stabilisation in direct mode); 30 fps without 3D noise reduction; picture
quality side by side; autofocus; CPU or temperature differences beyond noise (busy time was about the same).
