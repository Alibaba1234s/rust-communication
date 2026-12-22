//! Lightweight TCP chat + UDP SFU voice server with persistent member directory,
//! server join dates, online/offline roster, and detailed channel management.

use chrono::Local;
use rc_proto::{
    decode_voice_header, ChannelInfo, ChannelKind, ChatMessage, ClientPacket, PresenceStatus,
    ServerConfig, ServerPacket, UserInfo,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::{mpsc, RwLock};

const MAX_HISTORY: usize = 250;
const MAX_AVATAR_B64_LEN: usize = 400_000;

fn turkish_date_now(with_time: bool) -> String {
    let now = Local::now();
    let month = match now.format("%m").to_string().as_str() {
        "01" => "Oca",
        "02" => "Şub",
        "03" => "Mar",
        "04" => "Nis",
        "05" => "May",
        "06" => "Haz",
        "07" => "Tem",
        "08" => "Ağu",
        "09" => "Eyl",
        "10" => "Eki",
        "11" => "Kas",
        _ => "Ara",
    };
    if with_time {
        format!("{} {} {} · {}", now.format("%d"), month, now.format("%Y"), now.format("%H:%M"))
    } else {
        format!("{} {} {}", now.format("%d"), month, now.format("%Y"))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedServerData {
    config: ServerConfig,
    channels: Vec<ChannelInfo>,
    known_members: HashMap<String, UserInfo>,
    history: Vec<ChatMessage>,
    next_user_id: u32,
    next_channel_id: u32,
    next_msg_id: u64,
}

fn server_data_path() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("RustCommunication").join("server_data.json")
}

struct ActiveSession {
    user_id: u32,
    handle: String,
    tx: mpsc::UnboundedSender<String>,
    udp_addr: Option<SocketAddr>,
}

struct ServerState {
    config: ServerConfig,
    udp_port: u16,
    channels: Vec<ChannelInfo>,
    /// Keyed by stable handle; stores every member who ever joined this server
    known_members: HashMap<String, UserInfo>,
    /// Keyed by active connection session_id
    sessions: HashMap<u32, ActiveSession>,
    history: Vec<ChatMessage>,
    next_user_id: AtomicU32,
    next_session_id: AtomicU32,
    next_channel_id: AtomicU32,
    next_msg_id: AtomicU64,
}

impl ServerState {
    fn load_or_new(default_name: String, udp_port: u16) -> Self {
        let path = server_data_path();
        if let Ok(raw) = std::fs::read_to_string(&path) {
            if let Ok(mut saved) = serde_json::from_str::<PersistedServerData>(&raw) {
                for m in saved.known_members.values_mut() {
                    m.online = false;
                    m.voice_channel_id = None;
                    m.speaking = false;
                }
                return Self {
                    config: saved.config,
                    udp_port,
                    channels: saved.channels,
                    known_members: saved.known_members,
                    sessions: HashMap::new(),
                    history: saved.history,
                    next_user_id: AtomicU32::new(saved.next_user_id.max(2)),
                    next_session_id: AtomicU32::new(1),
                    next_channel_id: AtomicU32::new(saved.next_channel_id.max(20)),
                    next_msg_id: AtomicU64::new(saved.next_msg_id.max(2)),
                };
            }
        }

        let mut cfg = ServerConfig::default();
        if !default_name.trim().is_empty() {
            cfg.name = default_name;
        }
        let channels = vec![
            ChannelInfo {
                id: 1,
                name: "genel".to_string(),
                kind: ChannelKind::Text,
                topic: "Genel sohbet ve duyurular".to_string(),
                user_limit: 0,
            },
            ChannelInfo {
                id: 2,
                name: "oyun".to_string(),
                kind: ChannelKind::Text,
                topic: "Oyun ekibi ve eşleşme sohbeti".to_string(),
                user_limit: 0,
            },
            ChannelInfo {
                id: 3,
                name: "medya".to_string(),
                kind: ChannelKind::Text,
                topic: "Link, klip ve ekran görüntüleri".to_string(),
                user_limit: 0,
            },
            ChannelInfo {
                id: 10,
                name: "Sohbet 1".to_string(),
                kind: ChannelKind::Voice,
                topic: "48 kHz Stüdyo Ses".to_string(),
                user_limit: 0,
            },
            ChannelInfo {
                id: 11,
                name: "Oyun Odası".to_string(),
                kind: ChannelKind::Voice,
                topic: "Düşük gecikmeli oyun kanalı".to_string(),
                user_limit: 5,
            },
            ChannelInfo {
                id: 12,
                name: "Müzik & AFK".to_string(),
                kind: ChannelKind::Voice,
                topic: "Dinlenme ve AFK kanalı".to_string(),
                user_limit: 0,
            },
        ];

        Self {
            config: cfg,
            udp_port,
            channels,
            known_members: HashMap::new(),
            sessions: HashMap::new(),
            history: vec![ChatMessage {
                id: 1,
                channel_id: 1,
                author_id: 0,
                author_name: "Sistem".to_string(),
                author_color: [88, 101, 242],
                text: "Rust Communication v0.3 (48 kHz Stüdyo Ses) hazır!".to_string(),
                timestamp: Local::now().format("%H:%M").to_string(),
            }],
            next_user_id: AtomicU32::new(1),
            next_session_id: AtomicU32::new(1),
            next_channel_id: AtomicU32::new(20),
            next_msg_id: AtomicU64::new(2),
        }
    }

    fn persist(&self) {
        let data = PersistedServerData {
            config: self.config.clone(),
            channels: self.channels.clone(),
            known_members: self.known_members.clone(),
            history: self.history.clone(),
            next_user_id: self.next_user_id.load(Ordering::Relaxed),
            next_channel_id: self.next_channel_id.load(Ordering::Relaxed),
            next_msg_id: self.next_msg_id.load(Ordering::Relaxed),
        };
        let path = server_data_path();
        if let Some(p) = path.parent() {
            let _ = std::fs::create_dir_all(p);
        }
        if let Ok(json) = serde_json::to_string_pretty(&data) {
            let _ = std::fs::write(path, json);
        }
    }

    fn recompute_online_flags(&mut self) {
        let active_handles: Vec<String> =
            self.sessions.values().map(|s| s.handle.clone()).collect();
        for (h, member) in self.known_members.iter_mut() {
            let has_conn = active_handles.iter().any(|ah| ah == h);
            member.online = has_conn && member.status != PresenceStatus::Invisible;
            if !has_conn {
                member.voice_channel_id = None;
                member.speaking = false;
            }
        }
    }

    fn users_snapshot(&self) -> Vec<UserInfo> {
        let mut list: Vec<UserInfo> = self.known_members.values().cloned().collect();
        list.sort_by(|a, b| {
            b.online
                .cmp(&a.online)
                .then_with(|| a.id.cmp(&b.id))
        });
        list
    }

    fn broadcast_packet(&self, pkt: &ServerPacket) {
        if let Ok(mut line) = serde_json::to_string(pkt) {
            line.push('\n');
            for s in self.sessions.values() {
                let _ = s.tx.send(line.clone());
            }
        }
    }

    fn broadcast_state(&self) {
        let pkt = ServerPacket::StateSync {
            server_config: self.config.clone(),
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

    let state = Arc::new(RwLock::new(ServerState::load_or_new(server_name, udp_port)));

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
                let mut sender_handle: Option<String> = None;
                for sess in st.sessions.values_mut() {
                    if sess.user_id == hdr.user_id {
                        sess.udp_addr = Some(src_addr);
                        sender_handle = Some(sess.handle.clone());
                    }
                }
                let Some(sh) = sender_handle else {
                    continue;
                };
                let sender_ch = st
                    .known_members
                    .get(&sh)
                    .and_then(|u| u.voice_channel_id);
                let Some(ch_id) = sender_ch else {
                    continue;
                };
                if ch_id != hdr.channel_id {
                    continue;
                }

                let mut addrs = Vec::new();
                for sess in st.sessions.values() {
                    if sess.user_id == hdr.user_id {
                        continue;
                    }
                    if let Some(u) = st.known_members.get(&sess.handle) {
                        if !u.deafened && u.voice_channel_id == Some(ch_id) {
                            if let Some(a) = sess.udp_addr {
                                addrs.push(a);
                            }
                        }
                    }
                }
                addrs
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
    let mut session_id: Option<u32> = None;
    let mut my_handle: Option<String> = None;

    while let Ok(Some(line)) = lines.next_line().await {
        let Ok(pkt) = serde_json::from_str::<ClientPacket>(&line) else {
            continue;
        };
        match pkt {
            ClientPacket::Hello {
                handle,
                username,
                color,
                banner_color,
                bio,
                custom_status,
                status,
                account_created_at,
                avatar_b64,
            } => {
                let clean_name = username.trim();
                let name: String = if clean_name.is_empty() {
                    "Kullanıcı".to_string()
                } else {
                    clean_name.chars().take(28).collect()
                };
                let stable_handle = if handle.trim().is_empty() {
                    name.to_lowercase()
                } else {
                    handle.trim().chars().take(48).collect()
                };

                let mut st = state.write().await;
                let is_first_member = st.known_members.is_empty();
                let mut is_brand_new = false;
                let uid = if let Some(existing) = st.known_members.get_mut(&stable_handle) {
                    existing.username = name.clone();
                    existing.color = color;
                    existing.banner_color = banner_color;
                    existing.bio = bio.trim().chars().take(180).collect();
                    existing.custom_status = custom_status.trim().chars().take(64).collect();
                    existing.status = status;
                    if !account_created_at.trim().is_empty() && existing.account_created_at.is_empty()
                    {
                        existing.account_created_at = account_created_at;
                    }
                    if let Some(av) = sanitize_avatar(avatar_b64) {
                        existing.avatar_b64 = Some(av);
                    }
                    existing.id
                } else {
                    is_brand_new = true;
                    let id = st.next_user_id.fetch_add(1, Ordering::Relaxed);
                    let created = if account_created_at.trim().is_empty() {
                        turkish_date_now(false)
                    } else {
                        account_created_at
                    };
                    let info = UserInfo {
                        id,
                        handle: stable_handle.clone(),
                        username: name.clone(),
                        color,
                        banner_color,
                        bio: bio.trim().chars().take(180).collect(),
                        custom_status: custom_status.trim().chars().take(64).collect(),
                        status,
                        online: status != PresenceStatus::Invisible,
                        role: if is_first_member {
                            "Kurucu".to_string()
                        } else {
                            "Üye".to_string()
                        },
                        account_created_at: created,
                        server_joined_at: turkish_date_now(true),
                        avatar_b64: sanitize_avatar(avatar_b64),
                        voice_channel_id: None,
                        muted: false,
                        deafened: false,
                        speaking: false,
                    };
                    st.known_members.insert(stable_handle.clone(), info);
                    id
                };

                let sid = st.next_session_id.fetch_add(1, Ordering::Relaxed);
                session_id = Some(sid);
                my_handle = Some(stable_handle.clone());
                st.sessions.insert(
                    sid,
                    ActiveSession {
                        user_id: uid,
                        handle: stable_handle,
                        tx: tx.clone(),
                        udp_addr: None,
                    },
                );
                st.recompute_online_flags();

                if is_brand_new && st.config.welcome_messages {
                    let welcome_chat = ChatMessage {
                        id: st.next_msg_id.fetch_add(1, Ordering::Relaxed),
                        channel_id: 1,
                        author_id: 0,
                        author_name: "Sistem".to_string(),
                        author_color: [35, 165, 90],
                        text: format!("👋 {name} sunucuya katıldı!"),
                        timestamp: Local::now().format("%H:%M").to_string(),
                    };
                    st.history.push(welcome_chat.clone());
                    st.broadcast_packet(&ServerPacket::ChatBroadcast {
                        message: welcome_chat,
                    });
                }

                st.persist();

                let welcome = ServerPacket::Welcome {
                    user_id: uid,
                    server_config: st.config.clone(),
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
                banner_color,
                bio,
                custom_status,
                status,
                avatar_b64,
            } => {
                let Some(ref h) = my_handle else { continue };
                let clean_name = username.trim();
                let mut st = state.write().await;
                if let Some(u) = st.known_members.get_mut(h) {
                    if !clean_name.is_empty() {
                        u.username = clean_name.chars().take(28).collect();
                    }
                    u.color = color;
                    u.banner_color = banner_color;
                    u.bio = bio.trim().chars().take(180).collect();
                    u.custom_status = custom_status.trim().chars().take(64).collect();
                    u.status = status;
                    u.avatar_b64 = sanitize_avatar(avatar_b64);
                }
                st.recompute_online_flags();
                st.persist();
                st.broadcast_state();
            }
            ClientPacket::UpdateServerConfig { mut config } => {
                let mut st = state.write().await;
                let clean = config.name.trim();
                if !clean.is_empty() {
                    config.name = clean.chars().take(40).collect();
                } else {
                    config.name = st.config.name.clone();
                }
                config.description = config.description.trim().chars().take(180).collect();
                config.afk_timeout_mins = config.afk_timeout_mins.clamp(1, 120);
                st.config = config;
                st.persist();
                st.broadcast_state();
            }
            ClientPacket::SendChat { channel_id, text } => {
                let Some(ref h) = my_handle else { continue };
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let mut st = state.write().await;
                let Some((uid, author_name, author_color)) = st
                    .known_members
                    .get(h)
                    .map(|u| (u.id, u.username.clone(), u.color))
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
                st.persist();
                st.broadcast_packet(&ServerPacket::ChatBroadcast { message: msg });
            }
            ClientPacket::CreateChannel {
                name,
                kind,
                topic,
                user_limit,
            } => {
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
                    topic: topic.trim().chars().take(120).collect(),
                    user_limit: user_limit.min(99),
                });
                st.persist();
                st.broadcast_state();
            }
            ClientPacket::UpdateChannel {
                channel_id,
                name,
                topic,
                user_limit,
            } => {
                let mut st = state.write().await;
                if let Some(ch) = st.channels.iter_mut().find(|c| c.id == channel_id) {
                    let clean = name.trim();
                    if !clean.is_empty() {
                        ch.name = clean.chars().take(28).collect();
                    }
                    ch.topic = topic.trim().chars().take(120).collect();
                    ch.user_limit = user_limit.min(99);
                }
                st.persist();
                st.broadcast_state();
            }
            ClientPacket::MoveChannel { channel_id, delta } => {
                let mut st = state.write().await;
                if let Some(pos) = st.channels.iter().position(|c| c.id == channel_id) {
                    let kind = st.channels[pos].kind;
                    let target = if delta < 0 {
                        st.channels[..pos].iter().rposition(|c| c.kind == kind)
                    } else {
                        st.channels[pos + 1..]
                            .iter()
                            .position(|c| c.kind == kind)
                            .map(|p| pos + 1 + p)
                    };
                    if let Some(tpos) = target {
                        st.channels.swap(pos, tpos);
                        st.persist();
                        st.broadcast_state();
                    }
                }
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
                if same_kind_count > 1 {
                    st.channels.retain(|c| c.id != channel_id);
                    for u in st.known_members.values_mut() {
                        if u.voice_channel_id == Some(channel_id) {
                            u.voice_channel_id = None;
                            u.speaking = false;
                        }
                    }
                    st.persist();
                    st.broadcast_state();
                }
            }
            ClientPacket::JoinVoice { channel_id } => {
                let Some(ref h) = my_handle else { continue };
                let mut st = state.write().await;
                let ch_opt = st
                    .channels
                    .iter()
                    .find(|c| c.id == channel_id && c.kind == ChannelKind::Voice)
                    .cloned();
                if let Some(ch) = ch_opt {
                    let cur_in_room = st
                        .known_members
                        .values()
                        .filter(|u| u.voice_channel_id == Some(channel_id))
                        .count() as u32;
                    if ch.user_limit == 0 || cur_in_room < ch.user_limit {
                        if let Some(u) = st.known_members.get_mut(h) {
                            u.voice_channel_id = Some(channel_id);
                        }
                        st.broadcast_state();
                    }
                }
            }
            ClientPacket::LeaveVoice => {
                let Some(ref h) = my_handle else { continue };
                let mut st = state.write().await;
                if let Some(u) = st.known_members.get_mut(h) {
                    u.voice_channel_id = None;
                    u.speaking = false;
                }
                st.broadcast_state();
            }
            ClientPacket::UpdateVoiceState {
                muted,
                deafened,
                speaking,
            } => {
                let Some(ref h) = my_handle else { continue };
                let mut st = state.write().await;
                let mut changed = false;
                if let Some(u) = st.known_members.get_mut(h) {
                    let spk = speaking && !muted;
                    if u.muted != muted || u.deafened != deafened || u.speaking != spk {
                        u.muted = muted;
                        u.deafened = deafened;
                        u.speaking = spk;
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

    if let Some(sid) = session_id {
        let mut st = state.write().await;
        st.sessions.remove(&sid);
        st.recompute_online_flags();
        st.persist();
        st.broadcast_state();
    }
    writer.abort();
}
