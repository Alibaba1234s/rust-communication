//! Persistent local user profile & audio/appearance settings (%APPDATA%\RustCommunication\profile.json).

use rc_proto::{PresenceStatus, DEFAULT_TCP_PORT};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AppTheme {
    #[default]
    DiscordDark,
    OledBlack,
    MidnightPurple,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalProfile {
    pub username: String,
    pub bio: String,
    pub color: [u8; 3],
    pub status: PresenceStatus,
    pub avatar_b64: Option<String>,
    pub server_host: String,
    pub input_device: Option<String>,
    pub output_device: Option<String>,
    pub input_gain: f32,
    pub output_gain: f32,
    pub vad_threshold: f32,
    pub theme: AppTheme,
    pub ui_scale: f32,
}

impl Default for LocalProfile {
    fn default() -> Self {
        let username = std::env::var("USERNAME").unwrap_or_else(|_| "Kullanıcı".to_string());
        Self {
            username,
            bio: "Rust Communication kullanıyor".to_string(),
            color: [88, 101, 242],
            status: PresenceStatus::Online,
            avatar_b64: None,
            server_host: format!("127.0.0.1:{DEFAULT_TCP_PORT}"),
            input_device: None,
            output_device: None,
            input_gain: 1.0,
            output_gain: 1.0,
            vad_threshold: 0.018,
            theme: AppTheme::DiscordDark,
            ui_scale: 1.0,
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
            if let Ok(p) = serde_json::from_str::<Self>(&raw) {
                return p;
            }
        }
        Self::default()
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
