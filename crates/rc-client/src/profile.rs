//! Persistent local user profile, account creation date, stable handle,
//! and audio/appearance settings (%APPDATA%\RustCommunication\profile.json).

use rc_proto::{PresenceStatus, DEFAULT_TCP_PORT};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AppTheme {
    #[default]
    DiscordDark,
    OledBlack,
    MidnightPurple,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LocalProfile {
    pub handle: String,
    pub username: String,
    pub custom_status: String,
    pub bio: String,
    pub color: [u8; 3],
    pub banner_color: [u8; 3],
    pub status: PresenceStatus,
    pub account_created_at: String,
    pub avatar_b64: Option<String>,
    pub server_host: String,
    pub input_device: Option<String>,
    pub output_device: Option<String>,
    pub input_gain: f32,
    pub output_gain: f32,
    pub vad_threshold: f32,
    pub noise_filter: bool,
    pub theme: AppTheme,
    pub ui_scale: f32,
    pub compact_messages: bool,
}

fn generate_handle(username: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(4821);
    let tag = 1000 + (nanos % 9000);
    let clean: String = username
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == '_')
        .take(16)
        .collect();
    let base = if clean.is_empty() {
        "user".to_string()
    } else {
        clean.to_lowercase()
    };
    format!("{base}#{tag}")
}

impl Default for LocalProfile {
    fn default() -> Self {
        let username = std::env::var("USERNAME").unwrap_or_else(|_| "Kullanıcı".to_string());
        let handle = generate_handle(&username);
        Self {
            handle,
            username,
            custom_status: "Rust Communication'da".to_string(),
            bio: "Merhaba! Rust Communication kullanıyorum.".to_string(),
            color: [88, 101, 242],
            banner_color: [49, 51, 140],
            status: PresenceStatus::Online,
            account_created_at: "23 Ara 2026".to_string(),
            avatar_b64: None,
            server_host: format!("127.0.0.1:{DEFAULT_TCP_PORT}"),
            input_device: None,
            output_device: None,
            input_gain: 1.0,
            output_gain: 1.0,
            vad_threshold: 0.015,
            noise_filter: true,
            theme: AppTheme::DiscordDark,
            ui_scale: 1.0,
            compact_messages: false,
        }
    }
}

fn profile_path() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("RustCommunication").join("profile.json")
}

impl LocalProfile {
    pub fn load() -> Self {
        let path = profile_path();
        if let Ok(raw) = std::fs::read_to_string(&path) {
            if let Ok(mut p) = serde_json::from_str::<Self>(&raw) {
                if p.handle.trim().is_empty() {
                    p.handle = generate_handle(&p.username);
                }
                if p.account_created_at.trim().is_empty() {
                    p.account_created_at = "23 Ara 2026".to_string();
                }
                p.ui_scale = p.ui_scale.clamp(0.85, 1.25);
                return p;
            }
        }
        let fresh = Self::default();
        fresh.save();
        fresh
    }

    pub fn save(&self) {
        let path = profile_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(path, json);
        }
    }
}
