//! Studio-clean 48 kHz 16-bit PCM WASAPI voice engine.
//!
//! Eliminates crackle/static ("cızırtı") via:
//! 1. Uncompressed 16-bit 48 kHz PCM (no 8-bit u-law quantization hiss).
//! 2. Support for all cpal SampleFormats (F32, I16, U16).
//! 3. 85 Hz high-pass rumble/DC filter + soft limiter on microphone input.
//! 4. 40 ms jitter pre-buffer + smooth underrun envelope decay (no zero-drop clicks).
//! 5. True linear fractional interpolation on playback sample-rate conversion.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, Stream};
use rc_proto::{
    decode_voice_header, decode_voice_samples_f32, encode_voice_packet_pcm16, soft_clip,
    VOICE_FRAME_SAMPLES, VOICE_SAMPLE_RATE,
};
use std::collections::{HashMap, VecDeque};
use std::net::UdpSocket;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// 40 ms pre-buffer at 48 kHz = 1920 samples before starting playout
const PREBUFFER_SAMPLES: usize = VOICE_FRAME_SAMPLES * 4;
/// 220 ms max buffer cap to bound latency
const MAX_JITTER_SAMPLES: usize = VOICE_FRAME_SAMPLES * 22;

pub fn list_input_devices() -> Vec<String> {
    let host = cpal::default_host();
    let Ok(devs) = host.input_devices() else {
        return Vec::new();
    };
    let mut names: Vec<String> = devs.filter_map(|d| d.name().ok()).collect();
    names.sort();
    names.dedup();
    names
}

pub fn list_output_devices() -> Vec<String> {
    let host = cpal::default_host();
    let Ok(devs) = host.output_devices() else {
        return Vec::new();
    };
    let mut names: Vec<String> = devs.filter_map(|d| d.name().ok()).collect();
    names.sort();
    names.dedup();
    names
}

fn find_input_device(preferred: Option<&str>) -> Option<cpal::Device> {
    let host = cpal::default_host();
    if let Some(target) = preferred {
        if let Ok(devs) = host.input_devices() {
            for d in devs {
                if d.name().ok().as_deref() == Some(target) {
                    return Some(d);
                }
            }
        }
    }
    host.default_input_device()
}

fn find_output_device(preferred: Option<&str>) -> Option<cpal::Device> {
    let host = cpal::default_host();
    if let Some(target) = preferred {
        if let Ok(devs) = host.output_devices() {
            for d in devs {
                if d.name().ok().as_deref() == Some(target) {
                    return Some(d);
                }
            }
        }
    }
    host.default_output_device()
}

pub struct PeerJitterBuffer {
    queue: VecDeque<f32>,
    primed: bool,
    last_sample: f32,
}

impl Default for PeerJitterBuffer {
    fn default() -> Self {
        Self {
            queue: VecDeque::with_capacity(PREBUFFER_SAMPLES * 3),
            primed: false,
            last_sample: 0.0,
        }
    }
}

impl PeerJitterBuffer {
    fn push_slice(&mut self, samples: &[f32]) {
        for &s in samples {
            if self.queue.len() >= MAX_JITTER_SAMPLES {
                self.queue.pop_front();
            }
            self.queue.push_back(s);
        }
        if !self.primed && self.queue.len() >= PREBUFFER_SAMPLES {
            self.primed = true;
        }
    }

    #[inline]
    fn pop_next(&mut self) -> f32 {
        if !self.primed {
            self.last_sample *= 0.92;
            return self.last_sample;
        }
        match self.queue.pop_front() {
            Some(s) => {
                self.last_sample = s;
                s
            }
            None => {
                // Underrun: re-arm prebuffer & smoothly decay last sample to avoid audible click!
                self.primed = false;
                self.last_sample *= 0.94;
                self.last_sample
            }
        }
    }
}

pub struct VoiceShared {
    pub running: AtomicBool,
    pub muted: AtomicBool,
    pub deafened: AtomicBool,
    pub loopback: AtomicBool,
    pub noise_filter: AtomicBool,
    pub speaking: AtomicBool,
    pub mic_level_bits: AtomicU32,
    pub vad_threshold_bits: AtomicU32,
    pub input_gain_bits: AtomicU32,
    pub output_gain_bits: AtomicU32,
    pub user_gains: Mutex<HashMap<u32, f32>>,
    pub peer_buffers: Mutex<HashMap<u32, PeerJitterBuffer>>,
    pub status_msg: Mutex<String>,
    pub active_input_name: Mutex<String>,
    pub active_output_name: Mutex<String>,
}

impl VoiceShared {
    pub fn new() -> Self {
        Self {
            running: AtomicBool::new(false),
            muted: AtomicBool::new(false),
            deafened: AtomicBool::new(false),
            loopback: AtomicBool::new(false),
            noise_filter: AtomicBool::new(true),
            speaking: AtomicBool::new(false),
            mic_level_bits: AtomicU32::new(0.0f32.to_bits()),
            vad_threshold_bits: AtomicU32::new(0.015f32.to_bits()),
            input_gain_bits: AtomicU32::new(1.0f32.to_bits()),
            output_gain_bits: AtomicU32::new(1.0f32.to_bits()),
            user_gains: Mutex::new(HashMap::new()),
            peer_buffers: Mutex::new(HashMap::new()),
            status_msg: Mutex::new("Hazır".to_string()),
            active_input_name: Mutex::new(String::new()),
            active_output_name: Mutex::new(String::new()),
        }
    }

    pub fn mic_level(&self) -> f32 {
        f32::from_bits(self.mic_level_bits.load(Ordering::Relaxed))
    }

    pub fn vad_threshold(&self) -> f32 {
        f32::from_bits(self.vad_threshold_bits.load(Ordering::Relaxed))
    }

    pub fn set_vad_threshold(&self, v: f32) {
        self.vad_threshold_bits
            .store(v.clamp(0.002, 0.25).to_bits(), Ordering::Relaxed);
    }

    pub fn input_gain(&self) -> f32 {
        f32::from_bits(self.input_gain_bits.load(Ordering::Relaxed))
    }

    pub fn set_input_gain(&self, v: f32) {
        self.input_gain_bits
            .store(v.clamp(0.0, 2.5).to_bits(), Ordering::Relaxed);
    }

    pub fn output_gain(&self) -> f32 {
        f32::from_bits(self.output_gain_bits.load(Ordering::Relaxed))
    }

    pub fn set_output_gain(&self, v: f32) {
        self.output_gain_bits
            .store(v.clamp(0.0, 2.0).to_bits(), Ordering::Relaxed);
    }

    pub fn get_user_gain(&self, uid: u32) -> f32 {
        self.user_gains
            .lock()
            .ok()
            .and_then(|m| m.get(&uid).copied())
            .unwrap_or(1.0)
    }

    pub fn set_user_gain(&self, uid: u32, gain: f32) {
        if let Ok(mut m) = self.user_gains.lock() {
            m.insert(uid, gain.clamp(0.0, 2.0));
        }
    }
}

#[derive(Clone)]
struct VoiceSessionConfig {
    server_udp: Option<String>,
    user_id: u32,
    channel_id: u32,
    input_device: Option<String>,
    output_device: Option<String>,
}

pub struct VoiceEngine {
    pub shared: Arc<VoiceShared>,
    stop_flag: Arc<AtomicBool>,
    last_session: Option<VoiceSessionConfig>,
}

impl VoiceEngine {
    pub fn new() -> Self {
        Self {
            shared: Arc::new(VoiceShared::new()),
            stop_flag: Arc::new(AtomicBool::new(true)),
            last_session: None,
        }
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        self.shared.running.store(false, Ordering::SeqCst);
        self.shared.speaking.store(false, Ordering::SeqCst);
        self.shared
            .mic_level_bits
            .store(0.0f32.to_bits(), Ordering::Relaxed);
        self.last_session = None;
        if let Ok(mut pb) = self.shared.peer_buffers.lock() {
            pb.clear();
        }
    }

    pub fn start(
        &mut self,
        server_udp: String,
        user_id: u32,
        channel_id: u32,
        input_device: Option<String>,
        output_device: Option<String>,
    ) {
        self.launch(VoiceSessionConfig {
            server_udp: Some(server_udp),
            user_id,
            channel_id,
            input_device,
            output_device,
        });
    }

    pub fn start_local_test(
        &mut self,
        input_device: Option<String>,
        output_device: Option<String>,
    ) {
        self.launch(VoiceSessionConfig {
            server_udp: None,
            user_id: 0,
            channel_id: 0,
            input_device,
            output_device,
        });
    }

    pub fn restart_with_devices(
        &mut self,
        input_device: Option<String>,
        output_device: Option<String>,
    ) {
        if let Some(mut cfg) = self.last_session.clone() {
            cfg.input_device = input_device;
            cfg.output_device = output_device;
            self.launch(cfg);
        }
    }

    pub fn is_local_test_only(&self) -> bool {
        self.last_session
            .as_ref()
            .map(|c| c.server_udp.is_none())
            .unwrap_or(false)
    }

    fn launch(&mut self, cfg: VoiceSessionConfig) {
        self.stop();
        self.last_session = Some(cfg.clone());
        let stop = Arc::new(AtomicBool::new(false));
        self.stop_flag = stop.clone();
        self.shared.running.store(true, Ordering::SeqCst);

        let shared = self.shared.clone();
        thread::Builder::new()
            .name("rc-voice-engine".to_string())
            .spawn(move || {
                voice_thread_main(shared, stop, cfg);
            })
            .ok();
    }
}

/// Anti-aliased resampler to 48 kHz mono.
fn resample_smooth(input: &[f32], src_rate: u32, dst_rate: u32, out: &mut Vec<f32>) {
    out.clear();
    if input.is_empty() || src_rate == 0 || dst_rate == 0 {
        return;
    }
    if src_rate == dst_rate {
        out.extend_from_slice(input);
        return;
    }
    let ratio = src_rate as f64 / dst_rate as f64;
    let out_len = ((input.len() as f64) / ratio).round().max(1.0) as usize;
    out.reserve(out_len);

    // Light 3-tap lowpass when downsampling (e.g. 96kHz -> 48kHz) to eliminate aliasing hiss
    let downsampling = src_rate > dst_rate;
    for i in 0..out_len {
        let src_pos = (i as f64) * ratio;
        let idx = src_pos as usize;
        let frac = (src_pos - idx as f64) as f32;
        let s0 = input.get(idx).copied().unwrap_or(0.0);
        let s1 = input.get(idx + 1).copied().unwrap_or(s0);
        let interp = s0 + (s1 - s0) * frac;
        if downsampling && idx > 0 {
            let sm1 = input[idx - 1];
            out.push(0.25 * sm1 + 0.5 * interp + 0.25 * s1);
        } else {
            out.push(interp);
        }
    }
}

/// First-order 85 Hz high-pass filter + 12 kHz gentle low-pass hiss tamer at 48 kHz.
struct MicCleanFilter {
    hp_prev_in: f32,
    hp_prev_out: f32,
    lp_prev: f32,
}

impl Default for MicCleanFilter {
    fn default() -> Self {
        Self {
            hp_prev_in: 0.0,
            hp_prev_out: 0.0,
            lp_prev: 0.0,
        }
    }
}

impl MicCleanFilter {
    #[inline]
    fn process(&mut self, x: f32) -> f32 {
        // 85 Hz high-pass @ 48 kHz (alpha ~= 0.989) removes DC offset & desk/fan rumble
        let hp = 0.989 * (self.hp_prev_out + x - self.hp_prev_in);
        self.hp_prev_in = x;
        self.hp_prev_out = hp;
        // Gentle 14 kHz single-pole low-pass tames harsh high-frequency mic static/sibilance
        let lp = self.lp_prev + 0.65 * (hp - self.lp_prev);
        self.lp_prev = lp;
        lp
    }
}

fn build_output_stream_any_format(
    dev: &cpal::Device,
    shared: Arc<VoiceShared>,
) -> Option<Stream> {
    let sup = dev.default_output_config().ok()?;
    let format = sup.sample_format();
    let cfg: cpal::StreamConfig = sup.into();
    let out_rate = cfg.sample_rate.0.max(1);
    let out_ch = cfg.channels.max(1) as usize;
    let step = VOICE_SAMPLE_RATE as f64 / out_rate as f64;

    let mut phase = 0.0f64;
    let mut prev_mix = 0.0f32;
    let mut curr_mix = 0.0f32;

    let mut render_into_f32 = move |out_frames: usize, emit: &mut dyn FnMut(usize, f32)| {
        let deaf = shared.deafened.load(Ordering::Relaxed);
        let master = shared.output_gain();
        if deaf {
            for idx in 0..out_frames {
                emit(idx, 0.0);
            }
            return;
        }
        let gains: HashMap<u32, f32> = shared
            .user_gains
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();
        let Ok(mut peers) = shared.peer_buffers.lock() else {
            for idx in 0..out_frames {
                emit(idx, 0.0);
            }
            return;
        };

        for idx in 0..out_frames {
            phase += step;
            while phase >= 1.0 {
                phase -= 1.0;
                prev_mix = curr_mix;
                let mut mix = 0.0f32;
                for (&uid, jb) in peers.iter_mut() {
                    let ug = gains.get(&uid).copied().unwrap_or(1.0);
                    mix += jb.pop_next() * ug;
                }
                curr_mix = soft_clip(mix * master);
            }
            let frac = phase as f32;
            // True linear interpolation eliminates stair-step crackle on 44.1 kHz headsets!
            let val = (prev_mix + (curr_mix - prev_mix) * frac).clamp(-1.0, 1.0);
            emit(idx, val);
        }
    };

    let stream = match format {
        SampleFormat::F32 => dev
            .build_output_stream(
                &cfg,
                move |data: &mut [f32], _| {
                    let frames = data.len() / out_ch;
                    render_into_f32(frames, &mut |fi, val| {
                        let base = fi * out_ch;
                        for c in 0..out_ch {
                            data[base + c] = val;
                        }
                    });
                },
                |_| {},
                None,
            )
            .ok()?,
        SampleFormat::I16 => dev
            .build_output_stream(
                &cfg,
                move |data: &mut [i16], _| {
                    let frames = data.len() / out_ch;
                    render_into_f32(frames, &mut |fi, val| {
                        let s = (val * 32767.0) as i16;
                        let base = fi * out_ch;
                        for c in 0..out_ch {
                            data[base + c] = s;
                        }
                    });
                },
                |_| {},
                None,
            )
            .ok()?,
        SampleFormat::U16 => dev
            .build_output_stream(
                &cfg,
                move |data: &mut [u16], _| {
                    let frames = data.len() / out_ch;
                    render_into_f32(frames, &mut |fi, val| {
                        let s = ((val * 0.5 + 0.5) * 65535.0) as u16;
                        let base = fi * out_ch;
                        for c in 0..out_ch {
                            data[base + c] = s;
                        }
                    });
                },
                |_| {},
                None,
            )
            .ok()?,
        _ => return None,
    };
    let _ = stream.play();
    Some(stream)
}

fn build_input_stream_any_format(
    dev: &cpal::Device,
    shared: Arc<VoiceShared>,
    tx_sock: Option<UdpSocket>,
    local_only: bool,
    uid: u32,
    cid: u32,
) -> Option<Stream> {
    let sup = dev.default_input_config().ok()?;
    let format = sup.sample_format();
    let cfg: cpal::StreamConfig = sup.into();
    let in_rate = cfg.sample_rate.0.max(1);
    let in_ch = cfg.channels.max(1) as usize;

    let mut mono_buf = Vec::<f32>::with_capacity(2048);
    let mut resampled = Vec::<f32>::with_capacity(2048);
    let mut frame_acc = VecDeque::<f32>::with_capacity(VOICE_FRAME_SAMPLES * 6);
    let mut pkt_buf = Vec::<u8>::with_capacity(VOICE_FRAME_SAMPLES * 2 + 32);
    let mut frame_slice = vec![0.0f32; VOICE_FRAME_SAMPLES];
    let mut filter = MicCleanFilter::default();
    let mut seq = 1u16;
    let mut last_voice_at = Instant::now() - Duration::from_secs(5);
    let mut last_keepalive = Instant::now();
    let mut gate_env = 0.0f32;
    let gain_shared = shared.clone();

    let mut process_mono = move |mono: &[f32]| {
        let muted = shared.muted.load(Ordering::Relaxed);
        let use_filter = shared.noise_filter.load(Ordering::Relaxed);
        resample_smooth(mono, in_rate, VOICE_SAMPLE_RATE, &mut resampled);

        if use_filter {
            for s in resampled.iter_mut() {
                *s = filter.process(*s);
            }
        }

        let rms = if resampled.is_empty() {
            0.0
        } else {
            let sq: f32 = resampled.iter().map(|s| s * s).sum();
            (sq / resampled.len() as f32).sqrt()
        };
        let display_lvl = if muted {
            0.0
        } else {
            (rms * 4.5).clamp(0.0, 1.0)
        };
        shared
            .mic_level_bits
            .store(display_lvl.to_bits(), Ordering::Relaxed);

        let thresh = shared.vad_threshold();
        if !muted && rms >= thresh {
            last_voice_at = Instant::now();
        }
        let active = !muted && last_voice_at.elapsed() < Duration::from_millis(280);
        shared.speaking.store(active, Ordering::Relaxed);

        // Smooth noise-gate envelope prevents abrupt gate-open/close crackle
        for s in resampled.iter_mut() {
            let target_env = if active { 1.0 } else { 0.0 };
            let rate = if target_env > gate_env { 0.08 } else { 0.008 };
            gate_env += (target_env - gate_env) * rate;
            *s = soft_clip(*s * gate_env);
        }

        if !active && gate_env < 0.002 {
            frame_acc.clear();
            if let Some(ref s) = tx_sock {
                if last_keepalive.elapsed() >= Duration::from_secs(3) {
                    last_keepalive = Instant::now();
                    encode_voice_packet_pcm16(uid, cid, seq, &[0.0f32; 4], &mut pkt_buf);
                    seq = seq.wrapping_add(1);
                    let _ = s.send(&pkt_buf);
                }
            }
            return;
        }

        frame_acc.extend(resampled.iter().copied());
        while frame_acc.len() >= VOICE_FRAME_SAMPLES {
            for slot in frame_slice.iter_mut() {
                *slot = frame_acc.pop_front().unwrap_or(0.0);
            }
            if let Some(ref s) = tx_sock {
                encode_voice_packet_pcm16(uid, cid, seq, &frame_slice, &mut pkt_buf);
                seq = seq.wrapping_add(1);
                let _ = s.send(&pkt_buf);
            }
            if (local_only || shared.loopback.load(Ordering::Relaxed))
                && !shared.deafened.load(Ordering::Relaxed)
            {
                if let Ok(mut map) = shared.peer_buffers.lock() {
                    map.entry(0).or_default().push_slice(&frame_slice);
                }
            }
        }
    };

    let stream = match format {
        SampleFormat::F32 => dev
            .build_input_stream(
                &cfg,
                move |data: &[f32], _| {
                    let g = gain_shared.input_gain();
                    mono_buf.clear();
                    for chunk in data.chunks(in_ch) {
                        let sum: f32 = chunk.iter().copied().sum();
                        mono_buf.push((sum / chunk.len() as f32) * g);
                    }
                    process_mono(&mono_buf);
                },
                |_| {},
                None,
            )
            .ok()?,
        SampleFormat::I16 => dev
            .build_input_stream(
                &cfg,
                move |data: &[i16], _| {
                    let g = gain_shared.input_gain();
                    mono_buf.clear();
                    for chunk in data.chunks(in_ch) {
                        let sum: f32 = chunk.iter().map(|&v| v as f32 / 32768.0).sum();
                        mono_buf.push((sum / chunk.len() as f32) * g);
                    }
                    process_mono(&mono_buf);
                },
                |_| {},
                None,
            )
            .ok()?,
        SampleFormat::U16 => dev
            .build_input_stream(
                &cfg,
                move |data: &[u16], _| {
                    let g = gain_shared.input_gain();
                    mono_buf.clear();
                    for chunk in data.chunks(in_ch) {
                        let sum: f32 = chunk
                            .iter()
                            .map(|&v| (v as f32 / 65535.0) * 2.0 - 1.0)
                            .sum();
                        mono_buf.push((sum / chunk.len() as f32) * g);
                    }
                    process_mono(&mono_buf);
                },
                |_| {},
                None,
            )
            .ok()?,
        _ => return None,
    };
    let _ = stream.play();
    Some(stream)
}

fn voice_thread_main(shared: Arc<VoiceShared>, stop: Arc<AtomicBool>, cfg: VoiceSessionConfig) {
    let set_status = |msg: &str| {
        if let Ok(mut s) = shared.status_msg.lock() {
            *s = msg.to_string();
        }
    };

    let udp_sock: Option<UdpSocket> = if let Some(ref target) = cfg.server_udp {
        let Ok(sock) = UdpSocket::bind("0.0.0.0:0") else {
            set_status("UDP soketi açılamadı");
            return;
        };
        if sock.connect(target).is_err() {
            set_status("Ses sunucusuna bağlanılamadı");
            return;
        }
        let _ = sock.set_read_timeout(Some(Duration::from_millis(25)));
        let mut init_pkt = Vec::new();
        encode_voice_packet_pcm16(cfg.user_id, cfg.channel_id, 0, &[0.0f32; 8], &mut init_pkt);
        let _ = sock.send(&init_pkt);

        if let Ok(rx_sock) = sock.try_clone() {
            let rx_shared = shared.clone();
            let rx_stop = stop.clone();
            let ch_id = cfg.channel_id;
            let my_uid = cfg.user_id;
            thread::Builder::new()
                .name("rc-voice-rx".to_string())
                .spawn(move || {
                    let mut buf = vec![0u8; 4096];
                    let mut decoded = Vec::with_capacity(VOICE_FRAME_SAMPLES * 2);
                    while !rx_stop.load(Ordering::Relaxed) {
                        let Ok(len) = rx_sock.recv(&mut buf) else {
                            continue;
                        };
                        if rx_shared.deafened.load(Ordering::Relaxed) {
                            continue;
                        }
                        let Some((hdr, payload)) = decode_voice_header(&buf[..len]) else {
                            continue;
                        };
                        if hdr.channel_id != ch_id || hdr.user_id == my_uid {
                            continue;
                        }
                        decode_voice_samples_f32(hdr.codec, payload, &mut decoded);
                        if let Ok(mut map) = rx_shared.peer_buffers.lock() {
                            map.entry(hdr.user_id).or_default().push_slice(&decoded);
                        }
                    }
                })
                .ok();
        }
        Some(sock)
    } else {
        None
    };

    let out_dev = find_output_device(cfg.output_device.as_deref());
    if let Some(ref d) = out_dev {
        if let Ok(mut nm) = shared.active_output_name.lock() {
            *nm = d.name().unwrap_or_default();
        }
    }
    let out_stream = out_dev.and_then(|dev| build_output_stream_any_format(&dev, shared.clone()));

    let in_dev = find_input_device(cfg.input_device.as_deref());
    if let Some(ref d) = in_dev {
        if let Ok(mut nm) = shared.active_input_name.lock() {
            *nm = d.name().unwrap_or_default();
        }
    }
    let tx_sock = udp_sock.as_ref().and_then(|s| s.try_clone().ok());
    let local_only = cfg.server_udp.is_none();
    let in_stream = in_dev.and_then(|dev| {
        build_input_stream_any_format(
            &dev,
            shared.clone(),
            tx_sock,
            local_only,
            cfg.user_id,
            cfg.channel_id,
        )
    });

    if local_only {
        set_status("Mikrofon testi aktif (48 kHz PCM16)");
    } else {
        match (in_stream.is_some(), out_stream.is_some()) {
            (true, true) => set_status("Ses bağlı · 48 kHz Stüdyo PCM16"),
            (false, true) => set_status("Mikrofon bulunamadı · Yalnızca dinleme"),
            (true, false) => set_status("Çıkış cihazı bulunamadı"),
            (false, false) => set_status("Ses cihazı bulunamadı"),
        }
    }

    while !stop.load(Ordering::Relaxed) {
        thread::sleep(Duration::from_millis(40));
    }

    drop(in_stream);
    drop(out_stream);
    set_status("Hazır");
}
