//! Low-latency WASAPI voice capture, UDP transport, VAD, and multi-user mixer.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use rc_proto::{
    decode_voice_header, decode_voice_ulaw_f32, encode_voice_packet, VOICE_FRAME_SAMPLES,
    VOICE_SAMPLE_RATE,
};
use std::collections::{HashMap, VecDeque};
use std::net::UdpSocket;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const MAX_JITTER_SAMPLES: usize = VOICE_SAMPLE_RATE as usize / 4; // 250 ms max buffer per peer

pub struct VoiceShared {
    pub running: AtomicBool,
    pub muted: AtomicBool,
    pub deafened: AtomicBool,
    pub loopback: AtomicBool,
    pub speaking: AtomicBool,
    /// Stored as f32 bits (0.0..=1.0)
    pub mic_level_bits: AtomicU32,
    /// Stored as f32 bits (0.005..=0.20)
    pub vad_threshold_bits: AtomicU32,
    pub input_gain_bits: AtomicU32,
    pub output_gain_bits: AtomicU32,
    pub user_gains: Mutex<HashMap<u32, f32>>,
    pub peer_buffers: Mutex<HashMap<u32, VecDeque<f32>>>,
    pub status_msg: Mutex<String>,
}

impl VoiceShared {
    pub fn new() -> Self {
        Self {
            running: AtomicBool::new(false),
            muted: AtomicBool::new(false),
            deafened: AtomicBool::new(false),
            loopback: AtomicBool::new(false),
            speaking: AtomicBool::new(false),
            mic_level_bits: AtomicU32::new(0.0f32.to_bits()),
            vad_threshold_bits: AtomicU32::new(0.018f32.to_bits()),
            input_gain_bits: AtomicU32::new(1.0f32.to_bits()),
            output_gain_bits: AtomicU32::new(1.0f32.to_bits()),
            user_gains: Mutex::new(HashMap::new()),
            peer_buffers: Mutex::new(HashMap::new()),
            status_msg: Mutex::new("Hazır".to_string()),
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

pub struct VoiceEngine {
    pub shared: Arc<VoiceShared>,
    stop_flag: Arc<AtomicBool>,
}

impl VoiceEngine {
    pub fn new() -> Self {
        Self {
            shared: Arc::new(VoiceShared::new()),
            stop_flag: Arc::new(AtomicBool::new(true)),
        }
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        self.shared.running.store(false, Ordering::SeqCst);
        self.shared.speaking.store(false, Ordering::SeqCst);
        self.shared
            .mic_level_bits
            .store(0.0f32.to_bits(), Ordering::Relaxed);
        if let Ok(mut pb) = self.shared.peer_buffers.lock() {
            pb.clear();
        }
    }

    pub fn start(&mut self, server_udp: String, user_id: u32, channel_id: u32) {
        self.stop();
        let stop = Arc::new(AtomicBool::new(false));
        self.stop_flag = stop.clone();
        self.shared.running.store(true, Ordering::SeqCst);

        let shared = self.shared.clone();
        thread::Builder::new()
            .name("rc-voice-engine".to_string())
            .spawn(move || {
                voice_thread_main(shared, stop, server_udp, user_id, channel_id);
            })
            .ok();
    }
}

fn resample_linear(input: &[f32], src_rate: u32, dst_rate: u32, out: &mut Vec<f32>) {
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
    for i in 0..out_len {
        let src_pos = (i as f64) * ratio;
        let idx = src_pos as usize;
        let frac = (src_pos - idx as f64) as f32;
        let s0 = input.get(idx).copied().unwrap_or(0.0);
        let s1 = input.get(idx + 1).copied().unwrap_or(s0);
        out.push(s0 + (s1 - s0) * frac);
    }
}

fn voice_thread_main(
    shared: Arc<VoiceShared>,
    stop: Arc<AtomicBool>,
    server_udp: String,
    user_id: u32,
    channel_id: u32,
) {
    let set_status = |msg: &str| {
        if let Ok(mut s) = shared.status_msg.lock() {
            *s = msg.to_string();
        }
    };

    let Ok(sock) = UdpSocket::bind("0.0.0.0:0") else {
        set_status("UDP soketi açılamadı");
        return;
    };
    if sock.connect(&server_udp).is_err() {
        set_status("Ses sunucusuna bağlanılamadı");
        return;
    }
    let _ = sock.set_read_timeout(Some(Duration::from_millis(25)));

    // Send initial registration packet so server immediately knows our UDP endpoint.
    let mut init_pkt = Vec::new();
    encode_voice_packet(user_id, channel_id, 0, &[0.0f32; 8], &mut init_pkt);
    let _ = sock.send(&init_pkt);

    // Spawn UDP receiver thread
    let rx_sock = match sock.try_clone() {
        Ok(s) => s,
        Err(_) => {
            set_status("UDP dinleyici başlatılamadı");
            return;
        }
    };
    let rx_shared = shared.clone();
    let rx_stop = stop.clone();
    thread::Builder::new()
        .name("rc-voice-rx".to_string())
        .spawn(move || {
            let mut buf = vec![0u8; 4096];
            let mut decoded = Vec::with_capacity(VOICE_FRAME_SAMPLES);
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
                if hdr.channel_id != channel_id || hdr.user_id == user_id {
                    continue;
                }
                decode_voice_ulaw_f32(payload, &mut decoded);
                if let Ok(mut map) = rx_shared.peer_buffers.lock() {
                    let q = map.entry(hdr.user_id).or_default();
                    for &s in &decoded {
                        if q.len() >= MAX_JITTER_SAMPLES {
                            q.pop_front();
                        }
                        q.push_back(s);
                    }
                }
            }
        })
        .ok();

    let host = cpal::default_host();

    // Build output stream
    let out_stream = host.default_output_device().and_then(|dev| {
        let cfg = dev.default_output_config().ok()?;
        let out_rate = cfg.sample_rate().0;
        let out_ch = cfg.channels() as usize;
        let out_shared = shared.clone();
        let step = VOICE_SAMPLE_RATE as f64 / out_rate.max(1) as f64;
        let mut phase = 0.0f64;
        let mut cur_sample = 0.0f32;

        let stream = dev
            .build_output_stream(
                &cfg.into(),
                move |data: &mut [f32], _| {
                    let deaf = out_shared.deafened.load(Ordering::Relaxed);
                    let master = out_shared.output_gain();
                    if deaf {
                        data.fill(0.0);
                        return;
                    }
                    let gains: HashMap<u32, f32> = out_shared
                        .user_gains
                        .lock()
                        .map(|g| g.clone())
                        .unwrap_or_default();
                    let Ok(mut peers) = out_shared.peer_buffers.lock() else {
                        data.fill(0.0);
                        return;
                    };
                    for frame in data.chunks_mut(out_ch.max(1)) {
                        phase += step;
                        while phase >= 1.0 {
                            phase -= 1.0;
                            let mut mix = 0.0f32;
                            for (&uid, q) in peers.iter_mut() {
                                if let Some(s) = q.pop_front() {
                                    let ug = gains.get(&uid).copied().unwrap_or(1.0);
                                    mix += s * ug;
                                }
                            }
                            cur_sample = (mix * master).clamp(-1.0, 1.0);
                        }
                        for ch in frame.iter_mut() {
                            *ch = cur_sample;
                        }
                    }
                },
                |_| {},
                None,
            )
            .ok()?;
        let _ = stream.play();
        Some(stream)
    });

    // Build input (microphone) stream
    let in_stream = host.default_input_device().and_then(|dev| {
        let cfg = dev.default_input_config().ok()?;
        let in_rate = cfg.sample_rate().0;
        let in_ch = cfg.channels() as usize;
        let in_shared = shared.clone();
        let tx_sock = sock.try_clone().ok()?;
        let mut mono_buf = Vec::with_capacity(2048);
        let mut resampled = Vec::with_capacity(2048);
        let mut frame_acc = VecDeque::<f32>::with_capacity(VOICE_FRAME_SAMPLES * 4);
        let mut pkt_buf = Vec::with_capacity(VOICE_FRAME_SAMPLES + 32);
        let mut frame_slice = vec![0.0f32; VOICE_FRAME_SAMPLES];
        let mut seq = 1u16;
        let mut last_voice_at = Instant::now() - Duration::from_secs(5);
        let mut last_keepalive = Instant::now();

        let stream = dev
            .build_input_stream(
                &cfg.into(),
                move |data: &[f32], _| {
                    let muted = in_shared.muted.load(Ordering::Relaxed);
                    let gain = in_shared.input_gain();
                    mono_buf.clear();
                    for chunk in data.chunks(in_ch.max(1)) {
                        let sum: f32 = chunk.iter().copied().sum();
                        mono_buf.push((sum / chunk.len() as f32) * gain);
                    }
                    resample_linear(&mono_buf, in_rate, VOICE_SAMPLE_RATE, &mut resampled);

                    // Compute RMS energy for live VU meter & VAD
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
                    in_shared
                        .mic_level_bits
                        .store(display_lvl.to_bits(), Ordering::Relaxed);

                    let thresh = in_shared.vad_threshold();
                    if !muted && rms >= thresh {
                        last_voice_at = Instant::now();
                    }
                    let active = !muted && last_voice_at.elapsed() < Duration::from_millis(240);
                    in_shared.speaking.store(active, Ordering::Relaxed);

                    if !active {
                        frame_acc.clear();
                        if last_keepalive.elapsed() >= Duration::from_secs(3) {
                            last_keepalive = Instant::now();
                            encode_voice_packet(user_id, channel_id, seq, &[0.0f32; 4], &mut pkt_buf);
                            seq = seq.wrapping_add(1);
                            let _ = tx_sock.send(&pkt_buf);
                        }
                        return;
                    }

                    frame_acc.extend(resampled.iter().copied());
                    while frame_acc.len() >= VOICE_FRAME_SAMPLES {
                        for slot in frame_slice.iter_mut() {
                            *slot = frame_acc.pop_front().unwrap_or(0.0);
                        }
                        encode_voice_packet(user_id, channel_id, seq, &frame_slice, &mut pkt_buf);
                        seq = seq.wrapping_add(1);
                        let _ = tx_sock.send(&pkt_buf);

                        if in_shared.loopback.load(Ordering::Relaxed)
                            && !in_shared.deafened.load(Ordering::Relaxed)
                        {
                            if let Ok(mut map) = in_shared.peer_buffers.lock() {
                                let q = map.entry(0).or_default();
                                for &s in &frame_slice {
                                    if q.len() >= MAX_JITTER_SAMPLES {
                                        q.pop_front();
                                    }
                                    q.push_back(s);
                                }
                            }
                        }
                    }
                },
                |_| {},
                None,
            )
            .ok()?;
        let _ = stream.play();
        Some(stream)
    });

    match (in_stream.is_some(), out_stream.is_some()) {
        (true, true) => set_status("Ses bağlı (WASAPI 24kHz)"),
        (false, true) => set_status("Mikrofon bulunamadı · Yalnızca dinleme"),
        (true, false) => set_status("Hoparlör bulunamadı"),
        (false, false) => set_status("Ses cihazı bulunamadı"),
    }

    while !stop.load(Ordering::Relaxed) {
        thread::sleep(Duration::from_millis(40));
    }

    drop(in_stream);
    drop(out_stream);
    set_status("Ses bağlantısı kesildi");
}
