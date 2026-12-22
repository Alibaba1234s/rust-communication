//! Async TCP client bridge and optional embedded local server launcher.

use rc_proto::{
    ChannelInfo, ChannelKind, ChatMessage, ClientPacket, PresenceStatus, ServerPacket, UserInfo,
    DEFAULT_TCP_PORT, DEFAULT_UDP_PORT,
};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::mpsc;

#[derive(Debug, Clone)]
pub struct SharedNetState {
    pub connected: bool,
    pub connecting: bool,
    pub status: String,
    pub server_name: String,
    pub server_description: String,
    pub my_user_id: u32,
    pub udp_port: u16,
    pub ping_ms: Option<u32>,
    pub channels: Vec<ChannelInfo>,
    pub users: Vec<UserInfo>,
    pub messages: Vec<ChatMessage>,
    pub local_server_running: bool,
}

impl Default for SharedNetState {
    fn default() -> Self {
        Self {
            connected: false,
            connecting: false,
            status: "Bağlı değil".to_string(),
            server_name: "Rust Communication".to_string(),
            server_description: String::new(),
            my_user_id: 0,
            udp_port: DEFAULT_UDP_PORT,
            ping_ms: None,
            channels: Vec::new(),
            users: Vec::new(),
            messages: Vec::new(),
            local_server_running: false,
        }
    }
}

pub struct NetClient {
    pub state: Arc<Mutex<SharedNetState>>,
    rt: tokio::runtime::Runtime,
    tx: Option<mpsc::UnboundedSender<ClientPacket>>,
    conn_task: Option<tokio::task::JoinHandle<()>>,
}

impl NetClient {
    pub fn new() -> Self {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("tokio runtime");
        Self {
            state: Arc::new(Mutex::new(SharedNetState::default())),
            rt,
            tx: None,
            conn_task: None,
        }
    }

    pub fn start_local_server(&self, server_name: String) {
        let st = self.state.clone();
        if let Ok(guard) = st.lock() {
            if guard.local_server_running {
                return;
            }
        }
        self.rt.spawn(async move {
            if let Ok(mut g) = st.lock() {
                g.local_server_running = true;
            }
            let tcp = format!("0.0.0.0:{DEFAULT_TCP_PORT}");
            let udp = format!("0.0.0.0:{DEFAULT_UDP_PORT}");
            let res = rc_server::run_server(&tcp, &udp, server_name).await;
            if let Ok(mut g) = st.lock() {
                g.local_server_running = false;
                if let Err(e) = res {
                    g.status = e;
                }
            }
        });
    }

    pub fn disconnect(&mut self) {
        if let Some(h) = self.conn_task.take() {
            h.abort();
        }
        self.tx = None;
        if let Ok(mut g) = self.state.lock() {
            g.connected = false;
            g.connecting = false;
            g.ping_ms = None;
            g.status = "Bağlantı kesildi".to_string();
        }
    }

    pub fn connect(
        &mut self,
        addr: String,
        username: String,
        color: [u8; 3],
        bio: String,
        status: PresenceStatus,
        avatar_b64: Option<String>,
    ) {
        self.disconnect();
        let (tx, mut rx) = mpsc::unbounded_channel::<ClientPacket>();
        self.tx = Some(tx.clone());
        let st = self.state.clone();
        if let Ok(mut g) = st.lock() {
            g.connecting = true;
            g.status = format!("Bağlanılıyor: {addr}...");
        }

        let handle = self.rt.spawn(async move {
            let stream =
                match tokio::time::timeout(Duration::from_secs(4), TcpStream::connect(&addr)).await
                {
                    Ok(Ok(s)) => s,
                    Ok(Err(e)) => {
                        if let Ok(mut g) = st.lock() {
                            g.connecting = false;
                            g.connected = false;
                            g.status = format!("Bağlanılamadı: {e}");
                        }
                        return;
                    }
                    Err(_) => {
                        if let Ok(mut g) = st.lock() {
                            g.connecting = false;
                            g.connected = false;
                            g.status = "Bağlantı zaman aşımı".to_string();
                        }
                        return;
                    }
                };
            let _ = stream.set_nodelay(true);
            let (read_half, mut write_half) = stream.into_split();

            let _ = tx.send(ClientPacket::Hello {
                username,
                color,
                bio,
                status,
                avatar_b64,
            });

            let ping_tx = tx.clone();
            let last_ping_sent = Arc::new(Mutex::new((0u64, Instant::now())));
            let ping_tracker = last_ping_sent.clone();
            let pinger = tokio::spawn(async move {
                let mut nonce = 1u64;
                loop {
                    tokio::time::sleep(Duration::from_secs(3)).await;
                    if let Ok(mut lp) = ping_tracker.lock() {
                        *lp = (nonce, Instant::now());
                    }
                    if ping_tx.send(ClientPacket::Ping { nonce }).is_err() {
                        break;
                    }
                    nonce = nonce.wrapping_add(1);
                }
            });

            let writer = tokio::spawn(async move {
                while let Some(pkt) = rx.recv().await {
                    if let Ok(mut line) = serde_json::to_string(&pkt) {
                        line.push('\n');
                        if write_half.write_all(line.as_bytes()).await.is_err() {
                            break;
                        }
                    }
                }
            });

            let mut lines = BufReader::new(read_half).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(pkt) = serde_json::from_str::<ServerPacket>(&line) else {
                    continue;
                };
                if let Ok(mut g) = st.lock() {
                    match pkt {
                        ServerPacket::Welcome {
                            user_id,
                            server_name,
                            server_description,
                            udp_port,
                            channels,
                            users,
                            history,
                        } => {
                            g.connected = true;
                            g.connecting = false;
                            g.status = "Bağlı".to_string();
                            g.my_user_id = user_id;
                            g.server_name = server_name;
                            g.server_description = server_description;
                            g.udp_port = udp_port;
                            g.channels = channels;
                            g.users = users;
                            g.messages = history;
                        }
                        ServerPacket::StateSync {
                            server_name,
                            server_description,
                            channels,
                            users,
                        } => {
                            g.server_name = server_name;
                            g.server_description = server_description;
                            g.channels = channels;
                            g.users = users;
                        }
                        ServerPacket::ChatBroadcast { message } => {
                            g.messages.push(message);
                            if g.messages.len() > 300 {
                                let excess = g.messages.len() - 300;
                                g.messages.drain(0..excess);
                            }
                        }
                        ServerPacket::Pong { nonce } => {
                            if let Ok(lp) = last_ping_sent.lock() {
                                if lp.0 == nonce {
                                    g.ping_ms = Some(lp.1.elapsed().as_millis() as u32);
                                }
                            }
                        }
                        ServerPacket::Error { message } => {
                            g.status = message;
                        }
                    }
                }
            }

            pinger.abort();
            writer.abort();
            if let Ok(mut g) = st.lock() {
                g.connected = false;
                g.connecting = false;
                g.ping_ms = None;
                g.status = "Sunucu bağlantısı koptu".to_string();
            }
        });
        self.conn_task = Some(handle);
    }

    pub fn send(&self, pkt: ClientPacket) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(pkt);
        }
    }

    pub fn send_chat(&self, channel_id: u32, text: String) {
        self.send(ClientPacket::SendChat { channel_id, text });
    }

    pub fn create_channel(&self, name: String, kind: ChannelKind) {
        self.send(ClientPacket::CreateChannel { name, kind });
    }

    pub fn delete_channel(&self, channel_id: u32) {
        self.send(ClientPacket::DeleteChannel { channel_id });
    }
}
