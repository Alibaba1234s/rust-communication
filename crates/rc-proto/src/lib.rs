//! Shared control, chat, rich user profile, detailed server settings,
//! and studio-grade 48 kHz 16-bit PCM low-latency UDP voice protocol.

use serde::{Deserialize, Serialize};

pub const DEFAULT_TCP_PORT: u16 = 7890;
pub const DEFAULT_UDP_PORT: u16 = 7891;
pub const VOICE_MAGIC: [u8; 4] = *b"RCV2";
pub const VOICE_HEADER_LEN: usize = 16;
pub const VOICE_SAMPLE_RATE: u32 = 48_000;
/// 10 ms frame at 48 kHz = 480 samples (960 bytes in 16-bit PCM, fits comfortably inside single UDP MTU!)
pub const VOICE_FRAME_SAMPLES: usize = 480;

pub const CODEC_PCM16_48K: u8 = 2;
pub const CODEC_ULAW_24K_LEGACY: u8 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelKind {
    Text,
    Voice,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PresenceStatus {
    #[default]
    Online,
    Idle,
    Dnd,
    Invisible,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChannelInfo {
    pub id: u32,
    pub name: String,
    pub kind: ChannelKind,
    #[serde(default)]
    pub topic: String,
    #[serde(default)]
    pub user_limit: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerConfig {
    pub name: String,
    pub description: String,
    pub icon_color: [u8; 3],
    pub welcome_messages: bool,
    pub afk_channel_id: Option<u32>,
    pub afk_timeout_mins: u32,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            name: "Rust Communication".to_string(),
            description: "48 kHz düşük gecikmeli Rust ses ve sohbet sunucusu".to_string(),
            icon_color: [88, 101, 242],
            welcome_messages: true,
            afk_channel_id: Some(12),
            afk_timeout_mins: 15,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserInfo {
    pub id: u32,
    /// Stable client tag / handle so returning users keep their join date & offline entry
    #[serde(default)]
    pub handle: String,
    pub username: String,
    pub color: [u8; 3],
    #[serde(default = "default_banner_color")]
    pub banner_color: [u8; 3],
    #[serde(default)]
    pub bio: String,
    #[serde(default)]
    pub custom_status: String,
    #[serde(default)]
    pub status: PresenceStatus,
    #[serde(default = "default_online_true")]
    pub online: bool,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub account_created_at: String,
    #[serde(default)]
    pub server_joined_at: String,
    #[serde(default)]
    pub avatar_b64: Option<String>,
    pub voice_channel_id: Option<u32>,
    pub muted: bool,
    pub deafened: bool,
    pub speaking: bool,
}

fn default_banner_color() -> [u8; 3] {
    [49, 51, 140]
}

fn default_online_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub id: u64,
    pub channel_id: u32,
    pub author_id: u32,
    pub author_name: String,
    pub author_color: [u8; 3],
    pub text: String,
    pub timestamp: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientPacket {
    Hello {
        #[serde(default)]
        handle: String,
        username: String,
        color: [u8; 3],
        #[serde(default = "default_banner_color")]
        banner_color: [u8; 3],
        #[serde(default)]
        bio: String,
        #[serde(default)]
        custom_status: String,
        #[serde(default)]
        status: PresenceStatus,
        #[serde(default)]
        account_created_at: String,
        #[serde(default)]
        avatar_b64: Option<String>,
    },
    UpdateProfile {
        username: String,
        color: [u8; 3],
        #[serde(default = "default_banner_color")]
        banner_color: [u8; 3],
        bio: String,
        #[serde(default)]
        custom_status: String,
        status: PresenceStatus,
        avatar_b64: Option<String>,
    },
    UpdateServerConfig {
        config: ServerConfig,
    },
    SendChat {
        channel_id: u32,
        text: String,
    },
    CreateChannel {
        name: String,
        kind: ChannelKind,
        #[serde(default)]
        topic: String,
        #[serde(default)]
        user_limit: u32,
    },
    UpdateChannel {
        channel_id: u32,
        name: String,
        topic: String,
        user_limit: u32,
    },
    MoveChannel {
        channel_id: u32,
        delta: i32,
    },
    DeleteChannel {
        channel_id: u32,
    },
    JoinVoice {
        channel_id: u32,
    },
    LeaveVoice,
    UpdateVoiceState {
        muted: bool,
        deafened: bool,
        speaking: bool,
    },
    Ping {
        nonce: u64,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerPacket {
    Welcome {
        user_id: u32,
        server_config: ServerConfig,
        udp_port: u16,
        channels: Vec<ChannelInfo>,
        users: Vec<UserInfo>,
        history: Vec<ChatMessage>,
    },
    StateSync {
        server_config: ServerConfig,
        channels: Vec<ChannelInfo>,
        users: Vec<UserInfo>,
    },
    ChatBroadcast {
        message: ChatMessage,
    },
    Pong {
        nonce: u64,
    },
    Error {
        message: String,
    },
}

/// Soft limiter to eliminate harsh digital clipping crackle on loud mic peaks.
#[inline]
pub fn soft_clip(x: f32) -> f32 {
    if x.abs() <= 0.85 {
        x
    } else {
        x.signum() * (0.85 + 0.15 * ((x.abs() - 0.85) * 4.0).tanh())
    }
}

/// Encodes 48 kHz mono f32 samples into uncompressed studio-clean 16-bit PCM UDP packet.
pub fn encode_voice_packet_pcm16(
    user_id: u32,
    channel_id: u32,
    seq: u16,
    samples_f32: &[f32],
    out: &mut Vec<u8>,
) {
    out.clear();
    out.reserve(VOICE_HEADER_LEN + samples_f32.len() * 2);
    out.extend_from_slice(&VOICE_MAGIC);
    out.extend_from_slice(&user_id.to_le_bytes());
    out.extend_from_slice(&channel_id.to_le_bytes());
    out.extend_from_slice(&seq.to_le_bytes());
    out.push(CODEC_PCM16_48K);
    out.push(0);
    for &s in samples_f32 {
        let clean = soft_clip(s).clamp(-1.0, 1.0);
        let pcm = (clean * 32767.0).round() as i16;
        out.extend_from_slice(&pcm.to_le_bytes());
    }
}

pub struct VoicePacketHeader {
    pub user_id: u32,
    pub channel_id: u32,
    pub seq: u16,
    pub codec: u8,
}

pub fn decode_voice_header(buf: &[u8]) -> Option<(VoicePacketHeader, &[u8])> {
    if buf.len() < VOICE_HEADER_LEN {
        return None;
    }
    if buf[0..4] != VOICE_MAGIC && &buf[0..4] != b"RCV1" {
        return None;
    }
    let user_id = u32::from_le_bytes(buf[4..8].try_into().ok()?);
    let channel_id = u32::from_le_bytes(buf[8..12].try_into().ok()?);
    let seq = u16::from_le_bytes(buf[12..14].try_into().ok()?);
    let codec = buf[14];
    Some((
        VoicePacketHeader {
            user_id,
            channel_id,
            seq,
            codec,
        },
        &buf[VOICE_HEADER_LEN..],
    ))
}

pub fn decode_voice_samples_f32(codec: u8, payload: &[u8], out: &mut Vec<f32>) {
    out.clear();
    if codec == CODEC_PCM16_48K {
        out.reserve(payload.len() / 2);
        for chunk in payload.chunks_exact(2) {
            let s = i16::from_le_bytes([chunk[0], chunk[1]]);
            out.push(s as f32 / 32768.0);
        }
    } else {
        // Legacy u-law fallback (upsampled 2x from 24k -> 48k)
        out.reserve(payload.len() * 2);
        let mut prev = 0.0f32;
        for &b in payload {
            let cur = ulaw_to_pcm16(b) as f32 / 32768.0;
            out.push((prev + cur) * 0.5);
            out.push(cur);
            prev = cur;
        }
    }
}

#[inline]
pub fn ulaw_to_pcm16(byte: u8) -> i16 {
    let b = !byte;
    let sign = b & 0x80;
    let exponent = (b >> 4) & 0x07;
    let mantissa = (b & 0x0F) as i32;
    let mut t = ((mantissa << 3) + 0x84) << exponent;
    t -= 0x84;
    if sign != 0 {
        -(t as i16)
    } else {
        t as i16
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pcm16_48k_packet_roundtrips_with_studio_precision() {
        let input = vec![0.0f32, 0.25, -0.5, 0.8];
        let mut buf = Vec::new();
        encode_voice_packet_pcm16(9, 10, 55, &input, &mut buf);
        let (hdr, payload) = decode_voice_header(&buf).expect("valid header");
        assert_eq!(hdr.user_id, 9);
        assert_eq!(hdr.channel_id, 10);
        assert_eq!(hdr.seq, 55);
        assert_eq!(hdr.codec, CODEC_PCM16_48K);
        let mut dec = Vec::new();
        decode_voice_samples_f32(hdr.codec, payload, &mut dec);
        assert_eq!(dec.len(), input.len());
        for (a, b) in input.iter().zip(dec.iter()) {
            assert!((a - b).abs() < 0.0002, "expected {a}, got {b}");
        }
    }
}
