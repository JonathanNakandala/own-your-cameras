//! `cam serve`: the production runtime (`--attempt TOKEN`, from the launcher) and the diagnostic pipeline.

use std::process::ExitCode;
use std::sync::atomic::AtomicBool;

use super::{CliError, OnHdal, Ownership, on_hdal};
use crate::ownership::Resource;
use crate::runtime::valid_attempt;

pub const USAGE: &str = "usage: cam serve --attempt TOKEN | cam serve --diagnostic [--port N] [--auth FILE | --no-auth] [--seconds N] [--config FILE] [--retune SECONDS:WxH@FPS@KBPS[@gdr][@slices][@h265]]... [--set SECONDS:KEY=VALUE[,KEY=VALUE]...]... [--goto SECONDS:PRESET]... [--sensor MODE,RAWBITS,CAPFUNC[,WxH]] [--hdr SECONDS:on|off]...";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub port: u16,
    pub auth: Option<String>,
    pub seconds: u64,
    pub config_path: String,
    pub config_required: bool,
    /// Main-stream changes the run asks for itself, at these seconds after it starts (a RAM-only way to try live
    /// changes on a camera without a broker): `--retune 60:2592x1944@10@4096`.
    pub retunes: Vec<(u64, crate::pipeline::MainStream)>,
    /// The same with the settings' own keys: `--set 60:main_rate_mode=VBR,main_bitrate=2000` applies them to the
    /// settings the run started with, so every main-stream setting can be tried without a broker.
    pub sets: Vec<(u64, Vec<(String, String)>)>,
    /// `--goto 20:Default`: go to the saved preset (the view the camera really watches) that many seconds after the
    /// run starts, once the motion owner is up. Repeat it for a path (each move is asked at its own time).
    pub goto: Vec<(u64, String)>,
    /// `--sensor MODE,RAWBITS,CAPFUNC[,WxH]`: another sensor mode, raw format, capture functions and capture size than
    /// the daemon's own (`auto,10,0` is the daemon's), to compare what the sensor delivers.
    pub sensor: Option<(hdal::SensorOverride, Option<hdal::Dim>)>,
    /// `--hdr 60:on`: switch the running graph to HDR (or off, `60:off`) that many seconds after the run starts, by
    /// tearing it down and building it again in the same process (an experiment: does the driver take it?).
    pub hdr: Vec<(u64, bool)>,
}

/// `MODE,RAWBITS,CAPFUNC[,WxH]`: MODE `auto` or a number, RAWBITS 10 or 12 (or a pixel format word in hex, `0x...`),
/// CAPFUNC the extra capture functions in hex.
pub fn parse_sensor(text: &str) -> Option<(hdal::SensorOverride, Option<hdal::Dim>)> {
    let mut it = text.split(',');
    let mode = match it.next()? {
        "auto" => None,
        n => Some(n.parse().ok()?),
    };
    let pxlfmt = match it.next()? {
        "10" => 0x410a_0000,
        "12" => 0x410c_0000,
        h => u32::from_str_radix(h.strip_prefix("0x")?, 16).ok()?,
    };
    let cap_func = u32::from_str_radix(it.next()?.trim_start_matches("0x"), 16).ok()?;
    let dim = match it.next() {
        None => None,
        Some(wh) => {
            let (w, h) = wh.split_once('x')?;
            Some(hdal::Dim {
                w: w.parse().ok()?,
                h: h.parse().ok()?,
            })
        }
    };
    Some((
        hdal::SensorOverride {
            mode,
            pxlfmt,
            cap_func,
        },
        dim,
    ))
}

/// `SECONDS:key=value[,key=value...]`.
pub fn parse_set(text: &str) -> Option<(u64, Vec<(String, String)>)> {
    let (at, rest) = text.split_once(':')?;
    let pairs = rest
        .split(',')
        .map(|p| {
            let (k, v) = p.split_once('=')?;
            (!k.is_empty()).then(|| (k.to_string(), v.to_string()))
        })
        .collect::<Option<Vec<_>>>()?;
    Some((at.parse().ok()?, pairs))
}

/// `SECONDS:WxH@FPS@KBPS`.
pub fn parse_retune(text: &str) -> Option<(u64, crate::pipeline::MainStream)> {
    let (at, rest) = text.split_once(':')?;
    let mut it = rest.split('@');
    let (dim, fps, kbps) = (it.next()?, it.next()?, it.next()?);
    let (w, h) = dim.split_once('x')?;
    let (mut gdr, mut slices, mut h265) = (false, false, false);
    for flag in it {
        match flag {
            "gdr" if !gdr => gdr = true,
            "slices" if !slices => slices = true,
            "h265" if !h265 => h265 = true,
            _ => return None,
        }
    }
    Some((
        at.parse().ok()?,
        crate::pipeline::MainStream {
            codec: if h265 {
                hdal::enc::Codec::H265
            } else {
                hdal::enc::Codec::H264
            },
            dim: hdal::Dim {
                w: w.parse().ok()?,
                h: h.parse().ok()?,
            },
            fps: fps.parse().ok()?,
            bitrate_bps: kbps.parse::<u32>().ok()?.checked_mul(1000)?,
            gdr,
            slices,
            tuning: hdal::enc::Tuning::default(),
        },
    ))
}

#[cfg(test)]
mod retune_tests {
    use super::*;

    #[test]
    fn a_set_is_seconds_and_key_value_pairs() {
        assert_eq!(
            parse_set("60:main_rate_mode=VBR,main_bitrate=2000"),
            Some((
                60,
                vec![
                    ("main_rate_mode".into(), "VBR".into()),
                    ("main_bitrate".into(), "2000".into())
                ]
            ))
        );
        for bad in ["", "60", "60:", "60:a", "x:a=1", "60:=1", "60:a=1,b"] {
            assert_eq!(parse_set(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_retune_is_seconds_size_rate_and_bitrate() {
        let (_, m) = parse_retune("60:2592x1944@10@4096@gdr@slices").unwrap();
        assert!(m.gdr && m.slices);
        let (_, m) = parse_retune("60:2592x1944@10@4096@slices").unwrap();
        assert!(!m.gdr && m.slices);
        for bad in [
            "60:2592x1944@10@4096@slices@slices",
            "60:2592x1944@10@4096@gdr@x",
        ] {
            assert_eq!(parse_retune(bad), None, "{bad}");
        }
        let (at, m) = parse_retune("60:2592x1944@10@4096").unwrap();
        assert_eq!(
            (at, m.dim.w, m.dim.h, m.fps, m.bitrate_bps),
            (60, 2592, 1944, 10, 4_096_000)
        );
        for bad in [
            "",
            "60",
            "60:2592x1944@10",
            "60:2592x1944@10@4096@1",
            "x:2592x1944@10@4096",
            "60:2592@10@4096",
            "60:2592x1944@x@4096",
        ] {
            assert_eq!(parse_retune(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_diagnostic_parser_collects_retunes_in_order() {
        let args: Vec<String> = [
            "--diagnostic",
            "--retune",
            "30:1920x1440@15@2048",
            "--retune",
            "60:2592x1944@15@4096",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let Ok(Serve::Diagnostic(d)) = parse(&args) else {
            panic!("parse")
        };
        assert_eq!(
            d.retunes.iter().map(|(at, _)| *at).collect::<Vec<_>>(),
            [30, 60]
        );
        assert!(
            parse(&[
                "--diagnostic".to_string(),
                "--retune".to_string(),
                "nope".to_string()
            ])
            .is_err()
        );
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Serve {
    /// Cutover runtime: lock, S00 handoff, watchdog, network and real progress.
    Production { attempt: String },
    /// RAM-only run next to a separately owned `cam wdt`: no handoff, network or health file.
    Diagnostic(Diagnostic),
}

pub fn parse(args: &[String]) -> Result<Serve, CliError> {
    let usage = || CliError::Usage;
    let mut it = args.iter();
    match it.next().map(String::as_str) {
        Some("--attempt") => {
            let token = it.next().ok_or_else(usage)?;
            if !valid_attempt(token) || it.next().is_some() {
                return Err(usage());
            }
            Ok(Serve::Production {
                attempt: token.clone(),
            })
        }
        Some("--diagnostic") => {
            let mut d = Diagnostic {
                port: 554,
                auth: Some("/mnt/para/cam-rtsp.auth".into()),
                seconds: 0,
                config_path: "/mnt/para/cam.toml".into(),
                config_required: false,
                retunes: Vec::new(),
                sets: Vec::new(),
                goto: Vec::new(),
                sensor: None,
                hdr: Vec::new(),
            };
            while let Some(a) = it.next() {
                if a == "--no-auth" {
                    d.auth = None;
                    continue;
                }
                let v = it.next().ok_or_else(usage)?;
                match a.as_str() {
                    "--port" => d.port = v.parse().map_err(|_| usage())?,
                    "--seconds" => d.seconds = v.parse().map_err(|_| usage())?,
                    "--auth" => d.auth = Some(v.clone()),
                    "--config" => {
                        d.config_path = v.clone();
                        d.config_required = true;
                    }
                    "--retune" => d.retunes.push(parse_retune(v).ok_or_else(usage)?),
                    "--set" => d.sets.push(parse_set(v).ok_or_else(usage)?),
                    "--hdr" => {
                        let (at, on) = v.split_once(':').ok_or_else(usage)?;
                        let on = match on {
                            "on" => true,
                            "off" => false,
                            _ => return Err(usage()),
                        };
                        d.hdr.push((at.parse().map_err(|_| usage())?, on));
                    }
                    "--sensor" => d.sensor = Some(parse_sensor(v).ok_or_else(usage)?),
                    "--goto" => {
                        let (at, name) = v.split_once(':').ok_or_else(usage)?;
                        d.goto
                            .push((at.parse().map_err(|_| usage())?, name.to_string()));
                    }
                    _ => return Err(usage()),
                }
            }
            Ok(Serve::Diagnostic(d))
        }
        _ => Err(usage()),
    }
}

pub fn owns(args: &[String]) -> Ownership {
    match parse(args) {
        Ok(Serve::Production { .. }) => Ownership::Production,
        Ok(Serve::Diagnostic(_)) => Ownership::Diagnostic(Some(Resource::Media)),
        Err(_) => Ownership::Nothing,
    }
}

pub fn run(args: &[String]) -> Result<ExitCode, CliError> {
    match parse(args)? {
        Serve::Production { attempt } => on_hdal(Production { attempt }),
        Serve::Diagnostic(d) => on_hdal(d),
    }
}

/// RAM-only, beside a separately owned `cam wdt` (two feeders must never run): no S00 handoff, network
/// supervisor or health file, and MQTT only if configured. Runs until SIGTERM or `--seconds`.
impl OnHdal for Diagnostic {
    fn run<B>(self, hdal: B) -> Result<ExitCode, CliError>
    where
        B: hdal::Backend + hdal::enc::EncBackend + hdal::AudioCap + hdal::AudioOut,
    {
        if let Err(error) = crate::signals::install() {
            eprintln!("signal setup failed: {error}");
            return Ok(ExitCode::FAILURE);
        }
        match diagnostic_with(
            &self,
            hdal,
            &crate::signals::STOP,
            crate::mqtt::device::opener(),
        ) {
            Ok(r) => {
                println!(
                    "audio: mic_frames={} mic_samples={} speaker_samples={} speaker_dropped_samples={}",
                    r.mic_frames, r.mic_samples, r.speaker_samples, r.speaker_dropped_samples
                );
                Ok(ExitCode::SUCCESS)
            }
            Err(error) => {
                eprintln!("serve: {error}");
                Ok(ExitCode::FAILURE)
            }
        }
    }
}

/// Settings, the learned focus map and the saved presets of a diagnostic run live in RAM.
pub const DIAGNOSTIC_SETTINGS: &str = "/mnt/tmp/cam-settings.toml";
pub const DIAGNOSTIC_FOCUS_MAP: &str = "/mnt/tmp/cam-focus-map.toml";
pub const DIAGNOSTIC_PRESETS: &str = "/mnt/tmp/cam-presets.toml";
/// The 3D noise reduction trial marker of a diagnostic run (RAM, so a reboot always starts clean).
pub const DIAGNOSTIC_TRIAL: &str = "/mnt/tmp/cam-3dnr.trial";
/// The same for the HDR graph's trial.
pub const DIAGNOSTIC_HDR_TRIAL: &str = "/mnt/tmp/cam-hdr.trial";
/// And for direct capture's.
pub const DIAGNOSTIC_DIRECT_TRIAL: &str = "/mnt/tmp/cam-direct.trial";

/// Actual diagnostic orchestration, injected only at the camera hardware boundary.
/// Caller retains diagnostic ownership until this returns; all workers join before HDAL teardown.
pub fn diagnostic_with<
    B: hdal::Backend + hdal::enc::EncBackend + hdal::AudioCap + hdal::AudioOut,
>(
    d: &Diagnostic,
    mut backend: B,
    stop: &'static AtomicBool,
    open_hardware: crate::runtime::production::HardwareOpener,
) -> std::io::Result<crate::pipeline::AudioReport> {
    use std::sync::atomic::Ordering;
    use std::time::Instant;

    use crate::pipeline::{self, PipelineConfig};
    use crate::rtsp::audio::AudioHub;
    use crate::rtsp::hub::VideoHubs;
    use crate::rtsp::proto::Credentials;
    use crate::rtsp::server::{self, Config};
    use std::sync::Arc;

    let (port, auth, seconds) = (d.port, d.auth.clone(), d.seconds);
    let (config_path, config_required) = (d.config_path.clone(), d.config_required);
    let mut mqtt_config = match crate::mqtt::Config::read(std::path::Path::new(&config_path)) {
        Ok(cfg) => Some(cfg),
        Err(e) if !config_required && e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
            return Err(std::io::Error::other(format!("{config_path}: {e}")));
        }
    }
    .filter(|cfg| cfg.mqtt.is_some());
    let workers = std::cell::RefCell::new(crate::runtime::workers::Workers::new(stop));
    let service_errors = std::cell::RefCell::new(Vec::new());
    let fail = |error: std::io::Error| {
        stop.store(true, Ordering::Relaxed);
        service_errors.borrow_mut().push(error.to_string());
    };
    let health = Arc::new(crate::mqtt::PipelineHealth::default());
    let creds = match &auth {
        None => None,
        Some(path) => match crate::files::read_private(std::path::Path::new(path), 16 * 1024)
            .ok()
            .and_then(|t| Credentials::parse(&t))
        {
            Some(c) => Some(c),
            None => {
                return Err(std::io::Error::other(format!(
                    "no usable private user:password file at {path} (use --no-auth to serve open)"
                )));
            }
        },
    };
    let listener = server::bind(port)?;
    let hubs = VideoHubs::new();
    let audio = AudioHub::new();
    let pcmu = AudioHub::with_format(camera_transport::microphone::Format::Pcmu8k);
    let talk = crate::rtsp::opus::talkback(hdal::audio::RATE);
    let mut microphone = crate::rtsp::opus::fanout(Arc::clone(&audio), Arc::clone(&pcmu))?;
    let onvif_creds = creds.clone();
    let cfg = Arc::new(Config {
        streams: hubs.paths(Some(audio), Some(pcmu)),
        creds,
        talk: Some(Arc::clone(&talk)),
    });
    let mut server_args = Some((listener, cfg));

    let mut cpu =
        camera_transport::telemetry::Sampler::new(camera_transport::telemetry::Proc::default());
    cpu.sample();
    let start = Instant::now();
    let mut open_hardware = Some(open_hardware);
    // RAM-only settings: a diagnostic run never writes /mnt/para.
    let stock_isp = crate::files::read_device_or_file(
        std::path::Path::new(crate::runtime::production::STOCK_ISP),
        16 * 1024,
    )
    .ok()
    .and_then(|b| String::from_utf8(b).ok())
    .unwrap_or_default();
    let mut owner = Some(crate::settings::Owner::load(
        Box::new(crate::settings::FileDisk::new(DIAGNOSTIC_SETTINGS)),
        &stock_isp,
        Box::new(crate::settings::FileDisk::new(DIAGNOSTIC_FOCUS_MAP)),
        mqtt_config
            .as_ref()
            .map(|c| c.presets.clone())
            .unwrap_or_default(),
        Box::new(crate::settings::FileDisk::new(DIAGNOSTIC_PRESETS)),
    ));
    if let Some(o) = &owner {
        // As production: `main_hdr` in the run's settings (`/mnt/tmp/cam-settings.toml`) builds the HDR graph.
        o.arm_hdr(crate::denoise::Trial::hdr(DIAGNOSTIC_HDR_TRIAL));
        o.arm_denoise(crate::denoise::Trial::new(DIAGNOSTIC_TRIAL));
        o.arm_direct(crate::denoise::Trial::direct(DIAGNOSTIC_DIRECT_TRIAL));
    }
    let media_tuning = owner
        .as_ref()
        .map(|o| std::sync::Arc::clone(&o.media))
        .unwrap_or_default();
    // The sub stream's codec and rate control are read at start, as in production.
    let media_config = owner
        .as_ref()
        .map(|o| o.store.settings().sub_stream())
        .map_or_else(PipelineConfig::e1_zoom, |(codec, mode)| {
            PipelineConfig::e1_zoom().with_sub(codec, mode)
        });
    let mut media_config = media_config;
    // Experiment: `CAM_DIAG_DIRECT_FLIP=SECONDS` turns direct mode on and off at that interval, rebuilding the graph
    // each time (needs `CAM_HDAL_REINIT`), to compare the two on one view.
    if let Some(every) = std::env::var("CAM_DIAG_DIRECT_FLIP")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|s| *s > 0)
    {
        let media = Arc::clone(&media_tuning);
        let mut on = hdal::direct();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(std::time::Duration::from_secs(every));
                on = !on;
                eprintln!("diagnostic: direct mode {}", if on { "on" } else { "off" });
                media.request_direct(on);
            }
        });
    }
    if let Some((over, dim)) = d.sensor {
        hdal::set_sensor_override(Some(over));
        if let Some(dim) = dim {
            media_config.cap.dim = dim;
        }
        // Experiment: `CAM_DIAG_POOL=BYTES,COUNT[:BYTES,COUNT...]` sets the pools of the plain graph (two-frame HDR frames
        // are larger than the processor's outputs, so they want their own pool).
        let pools: Vec<hdal::MemPool> = std::env::var("CAM_DIAG_POOL")
            .unwrap_or_default()
            .split(':')
            .filter_map(|p| {
                let (a, b) = p.split_once(',')?;
                Some(hdal::MemPool {
                    blk_size: a.parse().ok()?,
                    blk_cnt: b.parse().ok()?,
                })
            })
            .collect();
        media_config.plain_pools = pools;
    }
    let mut plan = d.retunes.clone();
    for (at, pairs) in &d.sets {
        let base = owner.as_ref().map(|o| o.store.settings().clone());
        match base.map(|b| b.main_stream_with(pairs)) {
            Some(Ok(main)) => plan.push((*at, main)),
            Some(Err(e)) => eprintln!("diagnostic: --set {at}: {e}; skipped"),
            None => {}
        }
    }
    plan.sort_by_key(|(at, _)| *at);
    if !plan.is_empty() {
        let media = Arc::clone(&media_tuning);
        let started = Instant::now();
        std::thread::spawn(move || {
            for (at, main) in plan {
                while started.elapsed() < std::time::Duration::from_secs(at) {
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                eprintln!("diagnostic: asking for main stream {main:?}");
                media.request_main(main);
            }
        });
    }
    hubs.main.on_subscribe_wants_key(media_tuning.key_request());
    // The same time keeping, motion queue and ONVIF as production (ONVIF needs credentials and a config).
    let motion = Arc::new(crate::mqtt::Motion::default());
    let _onvif = match (&mqtt_config, &onvif_creds) {
        (Some(c), Some(creds)) => {
            crate::runtime::production::start_time(c);
            crate::runtime::production::start_onvif(
                c,
                creds,
                &media_tuning,
                &motion,
                port,
                &media_config,
            )
        }
        _ => None,
    };
    for (at, name) in d.goto.clone() {
        let motion = Arc::clone(&motion);
        let started = Instant::now();
        std::thread::spawn(move || {
            while started.elapsed() < std::time::Duration::from_secs(at) {
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
            // The motion owner starts with the hardware thread: ask until it answers.
            for _ in 0..120 {
                match motion.submit(crate::mqtt::Command::Preset(name.clone())) {
                    Ok(()) => {
                        eprintln!("diagnostic: going to preset {name}");
                        return;
                    }
                    Err(e) => {
                        if started.elapsed() > std::time::Duration::from_secs(at + 60) {
                            eprintln!("diagnostic: preset {name}: {e}");
                            return;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(500));
                    }
                }
            }
        });
    }
    if !d.hdr.is_empty() {
        let media = Arc::clone(&media_tuning);
        let started = Instant::now();
        let mut plan = d.hdr.clone();
        plan.sort_by_key(|(at, _)| *at);
        std::thread::spawn(move || {
            for (at, on) in plan {
                while started.elapsed() < std::time::Duration::from_secs(at) {
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                eprintln!(
                    "diagnostic: asking for HDR {}",
                    if on { "on" } else { "off" }
                );
                media.request_hdr(on);
            }
        });
    }
    let mut mqtt_motion = Some(Arc::clone(&motion));
    let counters = std::sync::Arc::new(crate::telemetry::StreamCounters::default());
    let mut telemetry = Some(crate::runtime::production::telemetry_task(
        std::sync::Arc::clone(&counters),
        std::sync::Arc::clone(&media_tuning),
    ));
    let res = pipeline::stream_with_audio(
        &mut backend,
        &media_config,
        &mut || {
            if let Some((listener, cfg)) = server_args.take() {
                if let (Some(cfg), Some(open), Some(owner), Some(telemetry), Some(motion)) = (
                    mqtt_config.take(),
                    open_hardware.take(),
                    owner.take(),
                    telemetry.take(),
                    mqtt_motion.take(),
                ) {
                    let health = Arc::clone(&health);
                    if let Err(error) = workers.borrow_mut().spawn("mqtt", move || {
                        if stop.load(Ordering::Acquire) {
                            return Ok(());
                        }
                        let hw = open(owner).map_err(std::io::Error::other)?;
                        if stop.load(Ordering::Acquire) {
                            return Ok(());
                        }
                        crate::mqtt::run_full(
                            cfg,
                            hw,
                            health,
                            stop,
                            None,
                            Some(telemetry),
                            Some(motion),
                        )
                    }) {
                        fail(error);
                        return;
                    }
                }
                println!("serve: rtsp on :{port}, audio=Opus");
                if let Err(error) = workers
                    .borrow_mut()
                    .spawn("rtsp", move || server::serve(&listener, cfg, stop))
                {
                    fail(error);
                }
            }
        },
        &mut || {
            if let Err(error) = workers.borrow_mut().shutdown() {
                fail(error);
            }
        },
        &mut || {
            if let Err(error) = workers.borrow_mut().check() {
                fail(error);
            }
            !stop.load(Ordering::Relaxed) && (seconds == 0 || start.elapsed().as_secs() < seconds)
        },
        &mut |f| {
            health.frame(f.stream);
            counters.frame(f.stream, f.data.len());
            hubs.publish_as(
                f.stream,
                crate::annexb::transport_codec(f.codec),
                f.key,
                f.pts_us,
                f.data,
            );
        },
        &mut |f| {
            microphone.push(f.pts_us, &f.samples);
        },
        &mut || talk.next_pcm(Instant::now()),
        &mut &*media_tuning,
    );
    if let Some(busy) = cpu.sample().cpu_busy {
        println!("cpu_busy_percent={busy:.1}");
    }
    let mut errors = service_errors.into_inner();
    match res {
        Ok(report) if errors.is_empty() => Ok(report),
        result => {
            if let Err(error) = result {
                errors.push(format!("media: {error}"));
            }
            Err(std::io::Error::other(errors.join("; ")))
        }
    }
}

struct Production {
    attempt: String,
}

/// Preflight, runtime lock, process exclusion and the RTSP bind happen before the watchdog handoff
/// (`production::start`); then one lifecycle owner runs the feeder, network, media, RTSP and MQTT. It never
/// disarms: every exit leaves the armed watchdog to reset the boot, with the network children still running.
impl OnHdal for Production {
    fn run<B>(self, hdal: B) -> Result<ExitCode, CliError>
    where
        B: hdal::Backend + hdal::enc::EncBackend + hdal::AudioCap + hdal::AudioOut,
    {
        use crate::runtime::production::{self, Paths};
        use crate::signals;

        let attempt = &self.attempt;
        let clock = crate::runtime::Monotonic::default();
        if let Err(error) = signals::install() {
            eprintln!("signal setup failed: {error}");
            return Ok(ExitCode::FAILURE);
        }
        let started = match production::start(
            &Paths::system(),
            attempt,
            &signals::STOP,
            hdal,
            clock,
            crate::mqtt::device::opener(),
        ) {
            Ok(started) => started,
            Err(e) => {
                eprintln!("serve: {e}");
                return Ok(ExitCode::FAILURE);
            }
        };
        // Bounded logs before any service; failing to bound them refuses the start.
        if let Err(e) = crate::logcap::redirect(
            std::path::Path::new(crate::logcap::LOG_FILE),
            crate::logcap::CAP_BYTES,
            &[1, 2],
        ) {
            eprintln!("serve: cannot open {}: {e}", crate::logcap::LOG_FILE);
            return Ok(ExitCode::FAILURE);
        }
        println!("serve: production attempt {attempt} starting");
        let network = started.network;
        // ONVIF serves while production runs and stops (sending Bye) when it returns.
        let _onvif = started.onvif;
        let outcome = production::run(started.wiring);
        let code = match &outcome.result {
            Ok(report) => {
                println!(
                    "serve: stopped; mic_frames={} speaker_samples={}",
                    report.mic_frames, report.speaker_samples
                );
                0
            }
            Err(e) => {
                eprintln!("serve: failed: {e}");
                1
            }
        };
        // The runtime lock (in `outcome`) and the network children stay to the end of the process; with the
        // feeder gone, the armed watchdog resets the boot.
        let host = network.lock().ok().and_then(|mut slot| slot.take());
        match host {
            Some(host) => host.exit_preserving_network(code),
            None => std::process::exit(code),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn production_takes_only_a_valid_attempt_token() {
        assert_eq!(
            parse(&args(&["--attempt", "boot-1_a2"])),
            Ok(Serve::Production {
                attempt: "boot-1_a2".into()
            })
        );
        for bad in [
            args(&[]),
            args(&["--attempt"]),
            args(&["--attempt", ""]),
            args(&["--attempt", "../x"]),
            args(&["--attempt", &"a".repeat(65)]),
            args(&["--attempt", "ok", "--no-auth"]),
            args(&["--attempt", "ok", "--seconds", "5"]),
            args(&["--port", "554"]),
            args(&["--auth", "/mnt/tmp/x"]),
            args(&["--seconds", "120"]),
        ] {
            assert!(parse(&bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn diagnostic_keeps_the_old_flags() {
        let Ok(Serve::Diagnostic(d)) = parse(&args(&[
            "--diagnostic",
            "--auth",
            "/mnt/tmp/cam-rtsp.auth",
            "--seconds",
            "300",
            "--port",
            "8554",
            "--config",
            "/mnt/tmp/c.toml",
        ])) else {
            panic!("diagnostic must parse");
        };
        assert_eq!(d.auth.as_deref(), Some("/mnt/tmp/cam-rtsp.auth"));
        assert_eq!((d.seconds, d.port), (300, 8554));
        assert!(d.config_required);
        let Ok(Serve::Diagnostic(open)) = parse(&args(&["--diagnostic", "--no-auth"])) else {
            panic!();
        };
        assert_eq!(open.auth, None);
        assert!(!open.config_required);
    }

    #[test]
    fn diagnostic_rejects_bad_values_and_the_production_token() {
        for bad in [
            args(&["--diagnostic", "--port", "99999"]),
            args(&["--diagnostic", "--seconds", "x"]),
            args(&["--diagnostic", "--bogus"]),
            args(&["--diagnostic", "--auth"]),
            args(&["--diagnostic", "--attempt", "t"]),
        ] {
            assert!(parse(&bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn bare_old_style_serve_is_refused() {
        assert!(
            parse(&args(&[
                "--auth",
                "/mnt/tmp/cam-rtsp.auth",
                "--seconds",
                "120"
            ]))
            .is_err()
        );
    }
}
