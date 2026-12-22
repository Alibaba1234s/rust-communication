//! Shared control, chat, profile, server settings, and low-latency UDP voice protocol.

use serde::{Deserialize, Serialize};

pub const DEFAULT_TCP_PORT: u16 = 7890;
pub const DEFAULT_UDP_PORT: u16 = 7891;
pub const VOICE_MAGIC: [u8; 4] = *b"RCV1";
pub const VOICE_HEADER_LEN: usize = 16;
pub const VOICE_SAMPLE_RATE: u32 = 24_000;
pub const VOICE_FRAME_SAMPLES: usize = 480; // 20 ms at 24 kHz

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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserInfo {
    pub id: u32,
    pub username: String,
    pub color: [u8; 3],
    #[serde(default)]
    pub bio: String,
    #[serde(default)]
    pub status: PresenceStatus,
    /// Optional base64-encoded PNG/JPG/GIF avatar (capped for fast sync)
    #[serde(default)]
    pub avatar_b64: Option<String>,
    pub voice_channel_id: Option<u32>,
    pub muted: bool,
    pub deafened: bool,
    pub speaking: bool,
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
        username: String,
        color: [u8; 3],
        #[serde(default)]
        bio: String,
        #[serde(default)]
        status: PresenceStatus,
        #[serde(default)]
        avatar_b64: Option<String>,
    },
    UpdateProfile {
        username: String,
        color: [u8; 3],
        bio: String,
        status: PresenceStatus,
        avatar_b64: Option<String>,
    },
    UpdateServerSettings {
        server_name: String,
        description: String,
    },
    SendChat {
        channel_id: u32,
        text: String,
    },
    CreateChannel {
        name: String,
        kind: ChannelKind,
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
        server_name: String,
        #[serde(default)]
        server_description: String,
        udp_port: u16,
        channels: Vec<ChannelInfo>,
        users: Vec<UserInfo>,
        history: Vec<ChatMessage>,
    },
    StateSync {
        server_name: String,
        #[serde(default)]
        server_description: String,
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

#[inline]
pub fn pcm16_to_ulaw(sample: i16) -> u8 {
    const BIAS: i32 = 0x84;
    const CLIP: i32 = 32635;
    let mut s = sample as i32;
    let sign = if s < 0 {
        s = -s;
        0x80u8
    } else {
        0u8
    };
    if s > CLIP {
        s = CLIP;
    }
    s += BIAS;
    let mut exponent = 7u8;
    let mut mask = 0x4000;
    while exponent > 0 && (s & mask) == 0 {
        exponent -= 1;
        mask >>= 1;
    }
    let mantissa = ((s >> (exponent + 3)) & 0x0F) as u8;
    !(sign | (exponent << 4) | mantissa)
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

pub fn encode_voice_packet(
    user_id: u32,
    channel_id: u32,
    seq: u16,
    samples_f32: &[f32],
    out: &mut Vec<u8>,
) {
    out.clear();
    out.reserve(VOICE_HEADER_LEN + samples_f32.len());
    out.extend_from_slice(&VOICE_MAGIC);
    out.extend_from_slice(&user_id.to_le_bytes());
    out.extend_from_slice(&channel_id.to_le_bytes());
    out.extend_from_slice(&seq.to_le_bytes());
    out.push(1);
    out.push(0);
    for &s in samples_f32 {
        let clamped = (s.clamp(-1.0, 1.0) * 32767.0) as i16;
        out.push(pcm16_to_ulaw(clamped));
    }
}

pub struct VoicePacketHeader {
    pub user_id: u32,
    pub channel_id: u32,
    pub seq: u16,
    pub codec: u8,
}

pub fn decode_voice_header(buf: &[u8]) -> Option<(VoicePacketHeader, &[u8])> {
    if buf.len() < VOICE_HEADER_LEN || buf[0..4] != VOICE_MAGIC {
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

pub fn decode_voice_ulaw_f32(payload: &[u8], out: &mut Vec<f32>) {
    out.clear();
    out.reserve(payload.len());
    for &b in payload {
        out.push(ulaw_to_pcm16(b) as f32 / 32768.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ulaw_roundtrip_preserves_signal_polarity_and_range() {
        for &val in &[0i16, 1000, -1000, 16000, -16000, 30000, -30000] {
            let enc = pcm16_to_ulaw(val);
            let dec = ulaw_to_pcm16(enc);
            let diff = (val as i32 - dec as i32).abs();
            assert!(diff < 1200, "val={val} dec={dec} diff={diff}");
        }
    }

    #[test]
    fn voice_packet_roundtrips_header_and_samples() {
        let input = vec![0.0f32, 0.25, -0.5, 0.75];
        let mut buf = Vec::new();
        encode_voice_packet(42, 7, 123, &input, &mut buf);
        let (hdr, payload) = decode_voice_header(&buf).expect("valid header");
        assert_eq!(hdr.user_id, 42);
        assert_eq!(hdr.channel_id, 7);
        assert_eq!(hdr.seq, 123);
        let mut decoded = Vec::new();
        decode_voice_ulaw_f32(payload, &mut decoded);
        assert_eq!(decoded.len(), input.len());
        assert!((decoded[2] - (-0.5)).abs() < 0.05);
    }
}
