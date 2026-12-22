//! Lightweight TCP chat + UDP SFU voice server for Rust Communication.

use chrono::Local;
use rc_proto::{
    decode_voice_header, ChannelInfo, ChannelKind, ChatMessage, ClientPacket, ServerPacket,
    UserInfo,
};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::{mpsc, RwLock};

const MAX_HISTORY: usize = 200;
const MAX_AVATAR_B64_LEN: usize = 400_000; // ~300 KB avatar/GIF cap

struct ClientHandle {
    info: UserInfo,
    tx: mpsc::UnboundedSender<String>,
    udp_addr: Option<SocketAddr>,
}

struct ServerState {
    server_name: String,
    server_description: String,
    udp_port: u16,
    channels: Vec<ChannelInfo>,
    clients: HashMap<u32, ClientHandle>,
    history: Vec<ChatMessage>,
    next_user_id: AtomicU32,
    next_channel_id: AtomicU32,
    next_msg_id: AtomicU64,
}

impl ServerState {
    fn new(server_name: String, udp_port: u16) -> Self {
        let channels = vec![
            ChannelInfo {
                id: 1,
                name: "genel".to_string(),
                kind: ChannelKind::Text,
            },
            ChannelInfo {
                id: 2,
                name: "oyun".to_string(),
                kind: ChannelKind::Text,
            },
            ChannelInfo {
                id: 3,
                name: "medya".to_string(),
                kind: ChannelKind::Text,
            },
            ChannelInfo {
                id: 10,
                name: "Sohbet 1".to_string(),
                kind: ChannelKind::Voice,
            },
            ChannelInfo {
                id: 11,
                name: "Oyun Odası".to_string(),
                kind: ChannelKind::Voice,
            },
            ChannelInfo {
                id: 12,
                name: "Müzik & AFK".to_string(),
                kind: ChannelKind::Voice,
            },
        ];
        Self {
            server_name,
            server_description: "Düşük gecikmeli Rust ses ve sohbet sunucusu".to_string(),
            udp_port,
            channels,
            clients: HashMap::new(),
            history: vec![ChatMessage {
                id: 1,
                channel_id: 1,
                author_id: 0,
                author_name: "Sistem".to_string(),
                author_color: [88, 101, 242],
                text: "Rust Communication v0.2 sunucusu hazır. Ses cihazını Ayarlar'dan seçip sohbete katılabilirsin!"
                    .to_string(),
                timestamp: Local::now().format("%H:%M").to_string(),
            }],
            next_user_id: AtomicU32::new(1),
            next_channel_id: AtomicU32::new(20),
            next_msg_id: AtomicU64::new(2),
        }
    }

    fn users_snapshot(&self) -> Vec<UserInfo> {
        let mut list: Vec<UserInfo> = self.clients.values().map(|c| c.info.clone()).collect();
        list.sort_by_key(|u| u.id);
        list
    }

    fn broadcast_packet(&self, pkt: &ServerPacket) {
        if let Ok(mut line) = serde_json::to_string(pkt) {
            line.push('\n');
            for c in self.clients.values() {
                let _ = c.tx.send(line.clone());
            }
        }
    }

    fn broadcast_state(&self) {
        let pkt = ServerPacket::StateSync {
            server_name: self.server_name.clone(),
            server_description: self.server_description.clone(),
            channels: self.channels.clone(),
            users: self.users_snapshot(),
        };
        self.broadcast_packet(&pkt);
    }
}

fn sanitize_avatar(av: Option<String>) -> Option<String> {
    av.filter(|s| !s.is_empty() && s.len() <= MAX_AVATAR_B64_LEN)
}

pub async fn run_server(tcp_bind: &str, udp_bind: &str, server_name: String) -> Result<(), String> {
    let tcp_listener = TcpListener::bind(tcp_bind)
        .await
        .map_err(|e| format!("TCP bind hatası ({tcp_bind}): {e}"))?;
    let udp_socket = Arc::new(
        UdpSocket::bind(udp_bind)
            .await
            .map_err(|e| format!("UDP bind hatası ({udp_bind}): {e}"))?,
    );
    let udp_port = udp_socket
        .local_addr()
        .map(|a| a.port())
        .unwrap_or(rc_proto::DEFAULT_UDP_PORT);

    let state = Arc::new(RwLock::new(ServerState::new(server_name, udp_port)));

    let udp_state = state.clone();
    let udp_sock = udp_socket.clone();
    tokio::spawn(async move {
        let mut buf = vec![0u8; 4096];
        loop {
            let Ok((len, src_addr)) = udp_sock.recv_from(&mut buf).await else {
                continue;
            };
            let pkt = &buf[..len];
            let Some((hdr, _)) = decode_voice_header(pkt) else {
                continue;
            };

            let targets: Vec<SocketAddr> = {
                let mut st = udp_state.write().await;
                if let Some(sender) = st.clients.get_mut(&hdr.user_id) {
                    sender.udp_addr = Some(src_addr);
                } else {
                    continue;
                }
                let sender_ch = st
                    .clients
                    .get(&hdr.user_id)
                    .and_then(|c| c.info.voice_channel_id);
                let Some(ch_id) = sender_ch else {
                    continue;
                };
                if ch_id != hdr.channel_id {
                    continue;
                }
                st.clients
                    .values()
                    .filter(|c| {
                        c.info.id != hdr.user_id
                            && !c.info.deafened
                            && c.info.voice_channel_id == Some(ch_id)
                    })
                    .filter_map(|c| c.udp_addr)
                    .collect()
            };

            for dst in targets {
                let _ = udp_sock.send_to(pkt, dst).await;
            }
        }
    });

    loop {
        let Ok((stream, _peer)) = tcp_listener.accept().await else {
            continue;
        };
        let st = state.clone();
        tokio::spawn(async move {
            handle_client(stream, st).await;
        });
    }
}

async fn handle_client(stream: TcpStream, state: Arc<RwLock<ServerState>>) {
    let _ = stream.set_nodelay(true);
    let (read_half, mut write_half) = stream.into_split();
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();

    let writer = tokio::spawn(async move {
        while let Some(line) = rx.recv().await {
            if write_half.write_all(line.as_bytes()).await.is_err() {
                break;
            }
        }
    });

    let mut lines = BufReader::new(read_half).lines();
    let mut user_id: Option<u32> = None;

    while let Ok(Some(line)) = lines.next_line().await {
        let Ok(pkt) = serde_json::from_str::<ClientPacket>(&line) else {
            continue;
        };
        match pkt {
            ClientPacket::Hello {
                username,
                color,
                bio,
                status,
                avatar_b64,
            } => {
                let clean_name = username.trim();
                let name = if clean_name.is_empty() {
                    "Kullanıcı".to_string()
                } else {
                    clean_name.chars().take(28).collect()
                };
                let mut st = state.write().await;
                let id = st.next_user_id.fetch_add(1, Ordering::Relaxed);
                user_id = Some(id);
                let info = UserInfo {
                    id,
                    username: name,
                    color,
                    bio: bio.trim().chars().take(120).collect(),
                    status,
                    avatar_b64: sanitize_avatar(avatar_b64),
                    voice_channel_id: None,
                    muted: false,
                    deafened: false,
                    speaking: false,
                };
                st.clients.insert(
                    id,
                    ClientHandle {
                        info,
                        tx: tx.clone(),
                        udp_addr: None,
                    },
                );
                let welcome = ServerPacket::Welcome {
                    user_id: id,
                    server_name: st.server_name.clone(),
                    server_description: st.server_description.clone(),
                    udp_port: st.udp_port,
                    channels: st.channels.clone(),
                    users: st.users_snapshot(),
                    history: st.history.clone(),
                };
                if let Ok(mut wline) = serde_json::to_string(&welcome) {
                    wline.push('\n');
                    let _ = tx.send(wline);
                }
                st.broadcast_state();
            }
            ClientPacket::UpdateProfile {
                username,
                color,
                bio,
                status,
                avatar_b64,
            } => {
                let Some(uid) = user_id else { continue };
                let clean_name = username.trim();
                let mut st = state.write().await;
                if let Some(c) = st.clients.get_mut(&uid) {
                    if !clean_name.is_empty() {
                        c.info.username = clean_name.chars().take(28).collect();
                    }
                    c.info.color = color;
                    c.info.bio = bio.trim().chars().take(120).collect();
                    c.info.status = status;
                    c.info.avatar_b64 = sanitize_avatar(avatar_b64);
                }
                st.broadcast_state();
            }
            ClientPacket::UpdateServerSettings {
                server_name,
                description,
            } => {
                let mut st = state.write().await;
                let clean = server_name.trim();
                if !clean.is_empty() {
                    st.server_name = clean.chars().take(36).collect();
                }
                st.server_description = description.trim().chars().take(160).collect();
                st.broadcast_state();
            }
            ClientPacket::SendChat { channel_id, text } => {
                let Some(uid) = user_id else { continue };
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let mut st = state.write().await;
                let Some((author_name, author_color)) = st
                    .clients
                    .get(&uid)
                    .map(|c| (c.info.username.clone(), c.info.color))
                else {
                    continue;
                };
                let msg = ChatMessage {
                    id: st.next_msg_id.fetch_add(1, Ordering::Relaxed),
                    channel_id,
                    author_id: uid,
                    author_name,
                    author_color,
                    text: trimmed.chars().take(1500).collect(),
                    timestamp: Local::now().format("%H:%M").to_string(),
                };
                st.history.push(msg.clone());
                if st.history.len() > MAX_HISTORY {
                    let excess = st.history.len() - MAX_HISTORY;
                    st.history.drain(0..excess);
                }
                st.broadcast_packet(&ServerPacket::ChatBroadcast { message: msg });
            }
            ClientPacket::CreateChannel { name, kind } => {
                let clean = name.trim();
                if clean.is_empty() {
                    continue;
                }
                let mut st = state.write().await;
                let cid = st.next_channel_id.fetch_add(1, Ordering::Relaxed);
                st.channels.push(ChannelInfo {
                    id: cid,
                    name: clean.chars().take(28).collect(),
                    kind,
                });
                st.broadcast_state();
            }
            ClientPacket::DeleteChannel { channel_id } => {
                let mut st = state.write().await;
                let same_kind_count = st
                    .channels
                    .iter()
                    .find(|c| c.id == channel_id)
                    .map(|target| {
                        st.channels
                            .iter()
                            .filter(|c| c.kind == target.kind)
                            .count()
                    })
                    .unwrap_or(0);
                // Keep at least 1 text and 1 voice channel
                if same_kind_count > 1 {
                    st.channels.retain(|c| c.id != channel_id);
                    for c in st.clients.values_mut() {
                        if c.info.voice_channel_id == Some(channel_id) {
                            c.info.voice_channel_id = None;
                            c.info.speaking = false;
                        }
                    }
                    st.broadcast_state();
                }
            }
            ClientPacket::JoinVoice { channel_id } => {
                let Some(uid) = user_id else { continue };
                let mut st = state.write().await;
                let valid = st
                    .channels
                    .iter()
                    .any(|c| c.id == channel_id && c.kind == ChannelKind::Voice);
                if valid {
                    if let Some(c) = st.clients.get_mut(&uid) {
                        c.info.voice_channel_id = Some(channel_id);
                    }
                    st.broadcast_state();
                }
            }
            ClientPacket::LeaveVoice => {
                let Some(uid) = user_id else { continue };
                let mut st = state.write().await;
                if let Some(c) = st.clients.get_mut(&uid) {
                    c.info.voice_channel_id = None;
                    c.info.speaking = false;
                }
                st.broadcast_state();
            }
            ClientPacket::UpdateVoiceState {
                muted,
                deafened,
                speaking,
            } => {
                let Some(uid) = user_id else { continue };
                let mut st = state.write().await;
                let mut changed = false;
                if let Some(c) = st.clients.get_mut(&uid) {
                    if c.info.muted != muted
                        || c.info.deafened != deafened
                        || c.info.speaking != speaking
                    {
                        c.info.muted = muted;
                        c.info.deafened = deafened;
                        c.info.speaking = speaking && !muted;
                        changed = true;
                    }
                }
                if changed {
                    st.broadcast_state();
                }
            }
            ClientPacket::Ping { nonce } => {
                if let Ok(mut pline) = serde_json::to_string(&ServerPacket::Pong { nonce }) {
                    pline.push('\n');
                    let _ = tx.send(pline);
                }
            }
        }
    }

    if let Some(uid) = user_id {
        let mut st = state.write().await;
        st.clients.remove(&uid);
        st.broadcast_state();
    }
    writer.abort();
}
