#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod avatar;
mod net;
mod profile;
mod voice;

use avatar::{load_avatar_file_to_b64, AvatarCache};
use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Stroke, Vec2};
use net::{NetClient, SharedNetState};
use profile::{AppTheme, LocalProfile};
use rc_proto::{ChannelKind, ClientPacket, PresenceStatus, UserInfo};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use voice::{list_input_devices, list_output_devices, VoiceEngine};

const ACCENT_BLURPLE: Color32 = Color32::from_rgb(88, 101, 242);
const ACCENT_GREEN: Color32 = Color32::from_rgb(35, 165, 90);
const ACCENT_YELLOW: Color32 = Color32::from_rgb(240, 178, 50);
const ACCENT_RED: Color32 = Color32::from_rgb(218, 55, 60);
const ACCENT_GRAY: Color32 = Color32::from_rgb(128, 132, 142);
const TEXT_PRIMARY: Color32 = Color32::from_rgb(242, 243, 245);
const TEXT_MUTED: Color32 = Color32::from_rgb(148, 155, 164);

const PRESET_COLORS: &[[u8; 3]] = &[
    [88, 101, 242],
    [225, 29, 72],
    [35, 165, 90],
    [245, 158, 11],
    [168, 85, 247],
    [14, 165, 233],
    [236, 72, 153],
    [20, 184, 166],
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    Profile,
    Voice,
    Server,
    Appearance,
}

struct ThemePalette {
    rail: Color32,
    sidebar: Color32,
    chat: Color32,
    user_bar: Color32,
    input: Color32,
}

fn palette_for(theme: AppTheme) -> ThemePalette {
    match theme {
        AppTheme::DiscordDark => ThemePalette {
            rail: Color32::from_rgb(18, 19, 22),
            sidebar: Color32::from_rgb(27, 29, 34),
            chat: Color32::from_rgb(35, 37, 43),
            user_bar: Color32::from_rgb(22, 24, 28),
            input: Color32::from_rgb(45, 48, 56),
        },
        AppTheme::OledBlack => ThemePalette {
            rail: Color32::from_rgb(5, 5, 7),
            sidebar: Color32::from_rgb(11, 11, 14),
            chat: Color32::from_rgb(16, 16, 20),
            user_bar: Color32::from_rgb(8, 8, 10),
            input: Color32::from_rgb(26, 27, 33),
        },
        AppTheme::MidnightPurple => ThemePalette {
            rail: Color32::from_rgb(17, 13, 28),
            sidebar: Color32::from_rgb(25, 20, 40),
            chat: Color32::from_rgb(32, 26, 52),
            user_bar: Color32::from_rgb(20, 15, 33),
            input: Color32::from_rgb(45, 38, 70),
        },
    }
}

fn presence_color(status: PresenceStatus) -> Color32 {
    match status {
        PresenceStatus::Online => ACCENT_GREEN,
        PresenceStatus::Idle => ACCENT_YELLOW,
        PresenceStatus::Dnd => ACCENT_RED,
        PresenceStatus::Invisible => ACCENT_GRAY,
    }
}

fn presence_label(status: PresenceStatus) -> &'static str {
    match status {
        PresenceStatus::Online => "Çevrimiçi",
        PresenceStatus::Idle => "Boşta",
        PresenceStatus::Dnd => "Rahatsız Etmeyin",
        PresenceStatus::Invisible => "Görünmez",
    }
}

struct RustCommApp {
    net: NetClient,
    voice: VoiceEngine,
    profile: LocalProfile,
    avatars: AvatarCache,
    input_devices: Vec<String>,
    output_devices: Vec<String>,
    active_text_channel: u32,
    active_voice_channel: Option<u32>,
    chat_draft: String,
    show_settings: bool,
    settings_tab: SettingsTab,
    server_name_draft: String,
    server_desc_draft: String,
    new_channel_name: String,
    new_channel_kind: ChannelKind,
    show_new_channel: bool,
    selected_volume_user: Option<u32>,
    inspecting_user_id: Option<u32>,
    last_voice_sync: (bool, bool, bool),
    auto_connect_pending: Option<Instant>,
    toast: Option<(String, Instant)>,
    applied_theme: AppTheme,
}

impl RustCommApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let profile = LocalProfile::load();
        apply_theme(&cc.egui_ctx, profile.theme);

        let voice = VoiceEngine::new();
        voice.shared.set_input_gain(profile.input_gain);
        voice.shared.set_output_gain(profile.output_gain);
        voice.shared.set_vad_threshold(profile.vad_threshold);

        let net = NetClient::new();
        net.start_local_server("Rust Communication".to_string());

        let input_devices = list_input_devices();
        let output_devices = list_output_devices();

        Self {
            net,
            voice,
            applied_theme: profile.theme,
            profile,
            avatars: AvatarCache::new(),
            input_devices,
            output_devices,
            active_text_channel: 1,
            active_voice_channel: None,
            chat_draft: String::new(),
            show_settings: false,
            settings_tab: SettingsTab::Profile,
            server_name_draft: "Rust Communication".to_string(),
            server_desc_draft: "Düşük gecikmeli Rust ses ve sohbet sunucusu".to_string(),
            new_channel_name: String::new(),
            new_channel_kind: ChannelKind::Text,
            show_new_channel: false,
            selected_volume_user: None,
            inspecting_user_id: None,
            last_voice_sync: (false, false, false),
            auto_connect_pending: Some(Instant::now() + Duration::from_millis(240)),
            toast: None,
        }
    }

    fn show_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
    }

    fn host_only(&self) -> String {
        self.profile
            .server_host
            .split(':')
            .next()
            .unwrap_or("127.0.0.1")
            .trim()
            .to_string()
    }

    fn connect_now(&mut self) {
        self.net.connect(
            self.profile.server_host.clone(),
            self.profile.username.clone(),
            self.profile.color,
            self.profile.bio.clone(),
            self.profile.status,
            self.profile.avatar_b64.clone(),
        );
    }

    fn push_profile_to_server(&mut self) {
        self.profile.save();
        self.net.send(ClientPacket::UpdateProfile {
            username: self.profile.username.clone(),
            color: self.profile.color,
            bio: self.profile.bio.clone(),
            status: self.profile.status,
            avatar_b64: self.profile.avatar_b64.clone(),
        });
    }

    fn refresh_audio_devices(&mut self) {
        self.input_devices = list_input_devices();
        self.output_devices = list_output_devices();
    }

    fn join_voice(&mut self, channel_id: u32, snap: &SharedNetState) {
        if !snap.connected || snap.my_user_id == 0 {
            return;
        }
        self.active_voice_channel = Some(channel_id);
        self.net.send(ClientPacket::JoinVoice { channel_id });
        let udp_target = format!("{}:{}", self.host_only(), snap.udp_port);
        self.voice.start(
            udp_target,
            snap.my_user_id,
            channel_id,
            self.profile.input_device.clone(),
            self.profile.output_device.clone(),
        );
    }

    fn leave_voice(&mut self) {
        self.active_voice_channel = None;
        self.voice.stop();
        self.net.send(ClientPacket::LeaveVoice);
    }

    fn sync_voice_flags(&mut self, connected: bool) {
        if !connected {
            return;
        }
        let muted = self.voice.shared.muted.load(Ordering::Relaxed);
        let deafened = self.voice.shared.deafened.load(Ordering::Relaxed);
        let speaking = self.voice.shared.speaking.load(Ordering::Relaxed);
        let cur = (muted, deafened, speaking);
        if cur != self.last_voice_sync {
            self.last_voice_sync = cur;
            self.net.send(ClientPacket::UpdateVoiceState {
                muted,
                deafened,
                speaking,
            });
        }
    }

    fn pick_avatar_file(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .set_title("Profil Resmi Seç (JPG / PNG / GIF / WebP)")
            .add_filter("Görseller", &["png", "jpg", "jpeg", "gif", "webp"])
            .pick_file()
        {
            match load_avatar_file_to_b64(&path) {
                Ok(b64) => {
                    self.profile.avatar_b64 = Some(b64);
                    self.push_profile_to_server();
                    self.show_toast("Profil resmi güncellendi!");
                }
                Err(e) => {
                    self.show_toast(e);
                }
            }
        }
    }

    fn draw_user_avatar(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        cache_key: &str,
        name: &str,
        color: [u8; 3],
        avatar_b64: Option<&str>,
        size: f32,
        speaking: bool,
        presence: Option<PresenceStatus>,
    ) {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
        let painter = ui.painter();
        let center = rect.center();
        let radius = size * 0.5;

        if speaking {
            painter.circle_stroke(center, radius + 2.0_f32, Stroke::new(2.2_f32, ACCENT_GREEN));
        }

        let mut drew_img = false;
        if let Some(b64) = avatar_b64 {
            if let Some(tex) = self.avatars.get_or_decode(ctx, cache_key, b64) {
                let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
                painter.image(tex.id(), rect, uv, Color32::WHITE);
                // Crisp rounded border overlay
                painter.rect_stroke(
                    rect,
                    CornerRadius::same((size * 0.25) as u8),
                    Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 25)),
                    egui::StrokeKind::Inside,
                );
                drew_img = true;
            }
        }

        if !drew_img {
            painter.circle_filled(
                center,
                radius,
                Color32::from_rgb(color[0], color[1], color[2]),
            );
            let initial = name
                .chars()
                .next()
                .unwrap_or('?')
                .to_uppercase()
                .to_string();
            painter.text(
                center,
                egui::Align2::CENTER_CENTER,
                initial,
                egui::FontId::proportional(size * 0.46),
                Color32::WHITE,
            );
        }

        if let Some(st) = presence {
            let dot_r = (size * 0.17).clamp(3.5, 7.0);
            let dot_pos = egui::pos2(rect.max.x - dot_r * 0.6, rect.max.y - dot_r * 0.6);
            painter.circle_filled(dot_pos, dot_r + 1.5, Color32::from_rgb(22, 24, 28));
            painter.circle_filled(dot_pos, dot_r, presence_color(st));
        }
    }
}

fn apply_theme(ctx: &egui::Context, theme: AppTheme) {
    let pal = palette_for(theme);
    let mut visuals = egui::Visuals::dark();
    visuals.window_fill = pal.sidebar;
    visuals.panel_fill = pal.chat;
    visuals.extreme_bg_color = pal.input;
    visuals.selection.bg_fill = ACCENT_BLURPLE;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.inactive.bg_fill = pal.input;
    visuals.widgets.inactive.corner_radius = CornerRadius::same(8);
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(56, 60, 72);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(8);
    visuals.widgets.active.bg_fill = ACCENT_BLURPLE;
    visuals.widgets.active.corner_radius = CornerRadius::same(8);
    ctx.set_visuals(visuals);
}

impl eframe::App for RustCommApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.applied_theme != self.profile.theme {
            apply_theme(ctx, self.profile.theme);
            self.applied_theme = self.profile.theme;
        }
        let pal = palette_for(self.profile.theme);

        if let Some(when) = self.auto_connect_pending {
            if Instant::now() >= when {
                self.auto_connect_pending = None;
                self.connect_now();
            }
        }

        let snap = self
            .net
            .state
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();

        if !snap.connected && self.active_voice_channel.is_some() {
            self.active_voice_channel = None;
            self.voice.stop();
        }
        self.sync_voice_flags(snap.connected);

        // Repaint fast when voice active or animated GIF present
        let fast_repaint = self.voice.shared.running.load(Ordering::Relaxed)
            || self.avatars.has_animated();
        ctx.request_repaint_after(Duration::from_millis(if fast_repaint { 33 } else { 150 }));

        // 1. Far-left Server Rail
        egui::SidePanel::left("server_rail")
            .exact_width(64.0)
            .resizable(false)
            .frame(egui::Frame::NONE.fill(pal.rail).inner_margin(Margin::symmetric(8, 12)))
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    let logo_btn = egui::Button::new(
                        RichText::new("RC").strong().size(17.0).color(Color32::WHITE),
                    )
                    .fill(ACCENT_BLURPLE)
                    .corner_radius(CornerRadius::same(16))
                    .min_size(Vec2::splat(44.0));
                    if ui.add(logo_btn).on_hover_text("Sunucu Ayarları").clicked() {
                        self.server_name_draft = snap.server_name.clone();
                        self.server_desc_draft = snap.server_description.clone();
                        self.settings_tab = SettingsTab::Server;
                        self.show_settings = true;
                    }

                    ui.add_space(10.0);
                    let dot_color = if snap.connected {
                        ACCENT_GREEN
                    } else if snap.connecting {
                        ACCENT_YELLOW
                    } else {
                        ACCENT_RED
                    };
                    let (dot_rect, _) =
                        ui.allocate_exact_size(Vec2::splat(12.0), egui::Sense::hover());
                    ui.painter().circle_filled(dot_rect.center(), 5.0, dot_color);
                    if let Some(ms) = snap.ping_ms {
                        ui.label(RichText::new(format!("{ms}ms")).size(10.0).color(TEXT_MUTED));
                    }

                    ui.add_space(12.0);
                    if ui
                        .add(
                            egui::Button::new(RichText::new("+").size(20.0).color(ACCENT_GREEN))
                                .fill(pal.sidebar)
                                .corner_radius(CornerRadius::same(22))
                                .min_size(Vec2::splat(42.0)),
                        )
                        .on_hover_text("Yeni kanal oluştur")
                        .clicked()
                    {
                        self.show_new_channel = true;
                    }

                    ui.add_space(8.0);
                    if ui
                        .add(
                            egui::Button::new(RichText::new("⚙").size(18.0).color(TEXT_PRIMARY))
                                .fill(pal.sidebar)
                                .corner_radius(CornerRadius::same(22))
                                .min_size(Vec2::splat(42.0)),
                        )
                        .on_hover_text("Kullanıcı, Ses ve Sunucu Ayarları")
                        .clicked()
                    {
                        self.refresh_audio_devices();
                        self.server_name_draft = snap.server_name.clone();
                        self.server_desc_draft = snap.server_description.clone();
                        self.show_settings = !self.show_settings;
                    }
                });
            });

        // 2. Left Channels & Voice Sidebar
        egui::SidePanel::left("channels_sidebar")
            .exact_width(250.0)
            .resizable(false)
            .frame(egui::Frame::NONE.fill(pal.sidebar))
            .show(ctx, |ui| {
                // Clickable Server Header -> opens Server Settings
                egui::Frame::NONE
                    .fill(pal.sidebar)
                    .inner_margin(Margin::symmetric(14, 12))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let hdr = ui.add(
                                egui::Label::new(
                                    RichText::new(&snap.server_name)
                                        .strong()
                                        .size(15.0)
                                        .color(TEXT_PRIMARY),
                                )
                                .sense(egui::Sense::click()),
                            );
                            if hdr.on_hover_text("Sunucu ayarlarını aç").clicked() {
                                self.server_name_draft = snap.server_name.clone();
                                self.server_desc_draft = snap.server_description.clone();
                                self.settings_tab = SettingsTab::Server;
                                self.show_settings = true;
                            }
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui
                                    .add(
                                        egui::Button::new(RichText::new("⚙").size(13.0))
                                            .fill(Color32::TRANSPARENT),
                                    )
                                    .on_hover_text("Sunucu Ayarları")
                                    .clicked()
                                {
                                    self.server_name_draft = snap.server_name.clone();
                                    self.server_desc_draft = snap.server_description.clone();
                                    self.settings_tab = SettingsTab::Server;
                                    self.show_settings = true;
                                }
                            });
                        });
                        if !snap.server_description.is_empty() {
                            ui.label(
                                RichText::new(&snap.server_description)
                                    .size(10.5)
                                    .color(TEXT_MUTED),
                            );
                        }
                    });
                ui.separator();

                // Bottom Voice Status + User Profile Bar
                egui::TopBottomPanel::bottom("user_controls_bottom")
                    .frame(egui::Frame::NONE.fill(pal.user_bar))
                    .show_inside(ui, |ui| {
                        if let Some(vc_id) = self.active_voice_channel {
                            let ch_name = snap
                                .channels
                                .iter()
                                .find(|c| c.id == vc_id)
                                .map(|c| c.name.as_str())
                                .unwrap_or("Ses Odası");
                            let out_name = self
                                .voice
                                .shared
                                .active_output_name
                                .lock()
                                .map(|s| s.clone())
                                .unwrap_or_default();

                            egui::Frame::NONE
                                .fill(Color32::from_rgb(20, 32, 26))
                                .inner_margin(Margin::symmetric(12, 8))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.vertical(|ui| {
                                            ui.label(
                                                RichText::new("Ses Bağlandı")
                                                    .strong()
                                                    .size(12.0)
                                                    .color(ACCENT_GREEN),
                                            );
                                            ui.label(
                                                RichText::new(format!("🔊 {ch_name}"))
                                                    .size(11.0)
                                                    .color(TEXT_PRIMARY),
                                            );
                                            if !out_name.is_empty() {
                                                let short: String =
                                                    out_name.chars().take(24).collect();
                                                ui.label(
                                                    RichText::new(format!("🎧 {short}"))
                                                        .size(10.0)
                                                        .color(TEXT_MUTED),
                                                );
                                            }
                                        });
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if ui
                                                    .add(
                                                        egui::Button::new(
                                                            RichText::new("Ayrıl")
                                                                .size(11.0)
                                                                .color(Color32::WHITE),
                                                        )
                                                        .fill(ACCENT_RED)
                                                        .corner_radius(CornerRadius::same(6)),
                                                    )
                                                    .clicked()
                                                {
                                                    self.leave_voice();
                                                }
                                            },
                                        );
                                    });
                                    let lvl = self.voice.shared.mic_level();
                                    let (bar_rect, _) = ui.allocate_exact_size(
                                        Vec2::new(ui.available_width(), 4.0),
                                        egui::Sense::hover(),
                                    );
                                    ui.painter().rect_filled(
                                        bar_rect,
                                        CornerRadius::same(2),
                                        Color32::from_rgb(40, 44, 52),
                                    );
                                    let fill_rect = egui::Rect::from_min_size(
                                        bar_rect.min,
                                        Vec2::new(bar_rect.width() * lvl, bar_rect.height()),
                                    );
                                    ui.painter().rect_filled(
                                        fill_rect,
                                        CornerRadius::same(2),
                                        ACCENT_GREEN,
                                    );
                                });
                        }

                        // User Control Bar (Avatar + Name + Mute / Deafen / Settings)
                        egui::Frame::NONE
                            .fill(pal.user_bar)
                            .inner_margin(Margin::symmetric(10, 8))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    let speaking =
                                        self.voice.shared.speaking.load(Ordering::Relaxed);
                                    let my_name = self.profile.username.clone();
                                    let my_color = self.profile.color;
                                    let my_av = self.profile.avatar_b64.clone();
                                    let my_st = self.profile.status;
                                    self.draw_user_avatar(
                                        ui,
                                        ctx,
                                        "me",
                                        &my_name,
                                        my_color,
                                        my_av.as_deref(),
                                        32.0,
                                        speaking,
                                        Some(my_st),
                                    );
                                    let name_col = ui.vertical(|ui| {
                                        let r = ui.add(
                                            egui::Label::new(
                                                RichText::new(&self.profile.username)
                                                    .strong()
                                                    .size(12.5)
                                                    .color(TEXT_PRIMARY),
                                            )
                                            .sense(egui::Sense::click()),
                                        );
                                        ui.label(
                                            RichText::new(presence_label(self.profile.status))
                                                .size(10.0)
                                                .color(presence_color(self.profile.status)),
                                        );
                                        r
                                    });
                                    if name_col.inner.on_hover_text("Profili düzenle").clicked() {
                                        self.settings_tab = SettingsTab::Profile;
                                        self.show_settings = true;
                                    }
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui
                                                .add(
                                                    egui::Button::new(RichText::new("⚙").size(14.0))
                                                        .fill(pal.input)
                                                        .min_size(Vec2::splat(26.0)),
                                                )
                                                .on_hover_text("Kullanıcı & Ses Ayarları")
                                                .clicked()
                                            {
                                                self.refresh_audio_devices();
                                                self.settings_tab = SettingsTab::Voice;
                                                self.show_settings = true;
                                            }
                                            let deaf =
                                                self.voice.shared.deafened.load(Ordering::Relaxed);
                                            if ui
                                                .add(
                                                    egui::Button::new(
                                                        RichText::new(if deaf { "🔇" } else { "🎧" })
                                                            .size(13.5),
                                                    )
                                                    .fill(if deaf { ACCENT_RED } else { pal.input })
                                                    .min_size(Vec2::splat(26.0)),
                                                )
                                                .on_hover_text(if deaf {
                                                    "Sağırlaştırmayı Kapat"
                                                } else {
                                                    "Sağırlaştır"
                                                })
                                                .clicked()
                                            {
                                                let next = !deaf;
                                                self.voice
                                                    .shared
                                                    .deafened
                                                    .store(next, Ordering::Relaxed);
                                                if next {
                                                    self.voice
                                                        .shared
                                                        .muted
                                                        .store(true, Ordering::Relaxed);
                                                }
                                            }
                                            let muted =
                                                self.voice.shared.muted.load(Ordering::Relaxed);
                                            if ui
                                                .add(
                                                    egui::Button::new(
                                                        RichText::new(if muted { "🚫" } else { "🎤" })
                                                            .size(13.5),
                                                    )
                                                    .fill(if muted { ACCENT_RED } else { pal.input })
                                                    .min_size(Vec2::splat(26.0)),
                                                )
                                                .on_hover_text(if muted {
                                                    "Mikrofonu Aç"
                                                } else {
                                                    "Mikrofonu Sustur"
                                                })
                                                .clicked()
                                            {
                                                self.voice
                                                    .shared
                                                    .muted
                                                    .store(!muted, Ordering::Relaxed);
                                            }
                                        },
                                    );
                                });
                            });
                    });

                // Scrollable Channel List
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        egui::Frame::NONE
                            .inner_margin(Margin::symmetric(10, 8))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new("METİN KANALLARI")
                                            .size(11.0)
                                            .strong()
                                            .color(TEXT_MUTED),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui.small_button("+").clicked() {
                                                self.new_channel_kind = ChannelKind::Text;
                                                self.show_new_channel = true;
                                            }
                                        },
                                    );
                                });
                                ui.add_space(4.0);
                                for ch in snap
                                    .channels
                                    .iter()
                                    .filter(|c| c.kind == ChannelKind::Text)
                                {
                                    let active = self.active_text_channel == ch.id;
                                    let btn = egui::Button::new(
                                        RichText::new(format!("#  {}", ch.name))
                                            .size(13.5)
                                            .color(if active { TEXT_PRIMARY } else { TEXT_MUTED }),
                                    )
                                    .fill(if active {
                                        Color32::from_rgb(56, 60, 72)
                                    } else {
                                        Color32::TRANSPARENT
                                    })
                                    .min_size(Vec2::new(ui.available_width(), 30.0));
                                    if ui.add(btn).clicked() {
                                        self.active_text_channel = ch.id;
                                    }
                                }

                                ui.add_space(14.0);
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new("SES KANALLARI")
                                            .size(11.0)
                                            .strong()
                                            .color(TEXT_MUTED),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui.small_button("+").clicked() {
                                                self.new_channel_kind = ChannelKind::Voice;
                                                self.show_new_channel = true;
                                            }
                                        },
                                    );
                                });
                                ui.add_space(4.0);
                                for ch in snap
                                    .channels
                                    .iter()
                                    .filter(|c| c.kind == ChannelKind::Voice)
                                {
                                    let joined = self.active_voice_channel == Some(ch.id);
                                    let btn = egui::Button::new(
                                        RichText::new(format!("🔊  {}", ch.name))
                                            .size(13.5)
                                            .color(if joined { ACCENT_GREEN } else { TEXT_MUTED }),
                                    )
                                    .fill(if joined {
                                        Color32::from_rgb(34, 48, 40)
                                    } else {
                                        Color32::TRANSPARENT
                                    })
                                    .min_size(Vec2::new(ui.available_width(), 30.0));
                                    if ui.add(btn).clicked() {
                                        if joined {
                                            self.leave_voice();
                                        } else {
                                            self.join_voice(ch.id, &snap);
                                        }
                                    }

                                    let voice_users: Vec<UserInfo> = snap
                                        .users
                                        .iter()
                                        .filter(|u| u.voice_channel_id == Some(ch.id))
                                        .cloned()
                                        .collect();
                                    for u in voice_users {
                                        ui.horizontal(|ui| {
                                            ui.add_space(16.0);
                                            let key = format!("u-{}", u.id);
                                            self.draw_user_avatar(
                                                ui,
                                                ctx,
                                                &key,
                                                &u.username,
                                                u.color,
                                                u.avatar_b64.as_deref(),
                                                22.0,
                                                u.speaking,
                                                None,
                                            );
                                            let label_text = if u.deafened {
                                                format!("{} 🔇", u.username)
                                            } else if u.muted {
                                                format!("{} 🚫", u.username)
                                            } else {
                                                u.username.clone()
                                            };
                                            let resp = ui.add(
                                                egui::Label::new(
                                                    RichText::new(label_text)
                                                        .size(12.5)
                                                        .color(if u.speaking {
                                                            Color32::WHITE
                                                        } else {
                                                            TEXT_PRIMARY
                                                        }),
                                                )
                                                .sense(egui::Sense::click()),
                                            );
                                            if u.id != snap.my_user_id && resp.clicked() {
                                                self.selected_volume_user =
                                                    if self.selected_volume_user == Some(u.id) {
                                                        None
                                                    } else {
                                                        Some(u.id)
                                                    };
                                            }
                                        });
                                        if self.selected_volume_user == Some(u.id) {
                                            ui.horizontal(|ui| {
                                                ui.add_space(22.0);
                                                let mut g =
                                                    self.voice.shared.get_user_gain(u.id) * 100.0;
                                                if ui
                                                    .add(
                                                        egui::Slider::new(&mut g, 0.0..=200.0)
                                                            .suffix("%"),
                                                    )
                                                    .changed()
                                                {
                                                    self.voice
                                                        .shared
                                                        .set_user_gain(u.id, g / 100.0);
                                                }
                                            });
                                        }
                                    }
                                }
                            });
                    });
            });

        // 3. Right Online Members Panel
        egui::SidePanel::right("members_panel")
            .exact_width(215.0)
            .resizable(false)
            .frame(egui::Frame::NONE.fill(pal.sidebar).inner_margin(Margin::symmetric(12, 12)))
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(format!("ÇEVRİMİÇİ — {}", snap.users.len()))
                        .size(11.0)
                        .strong()
                        .color(TEXT_MUTED),
                );
                ui.add_space(8.0);
                let users_clone = snap.users.clone();
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for u in users_clone {
                        let row = ui.horizontal(|ui| {
                            let key = format!("u-{}", u.id);
                            self.draw_user_avatar(
                                ui,
                                ctx,
                                &key,
                                &u.username,
                                u.color,
                                u.avatar_b64.as_deref(),
                                30.0,
                                u.speaking,
                                Some(u.status),
                            );
                            ui.vertical(|ui| {
                                let nm = ui.add(
                                    egui::Label::new(
                                        RichText::new(&u.username)
                                            .strong()
                                            .size(13.0)
                                            .color(TEXT_PRIMARY),
                                    )
                                    .sense(egui::Sense::click()),
                                );
                                if let Some(vc) = u.voice_channel_id {
                                    let cname = snap
                                        .channels
                                        .iter()
                                        .find(|c| c.id == vc)
                                        .map(|c| c.name.as_str())
                                        .unwrap_or("Ses");
                                    ui.label(
                                        RichText::new(format!("🔊 {cname}"))
                                            .size(10.5)
                                            .color(ACCENT_GREEN),
                                    );
                                } else if !u.bio.is_empty() {
                                    let short_bio: String = u.bio.chars().take(24).collect();
                                    ui.label(RichText::new(short_bio).size(10.5).color(TEXT_MUTED));
                                }
                                nm
                            })
                            .inner
                        });
                        if row.inner.clicked() {
                            self.inspecting_user_id = Some(u.id);
                        }
                        ui.add_space(7.0);
                    }
                });
            });

        // 4. Center Chat Area
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(pal.chat))
            .show(ctx, |ui| {
                let active_ch_name = snap
                    .channels
                    .iter()
                    .find(|c| c.id == self.active_text_channel)
                    .map(|c| c.name.clone())
                    .unwrap_or_else(|| "genel".to_string());

                egui::TopBottomPanel::top("chat_header")
                    .frame(egui::Frame::NONE.fill(pal.chat).inner_margin(Margin::symmetric(16, 12)))
                    .show_inside(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!("#  {active_ch_name}"))
                                    .strong()
                                    .size(15.5)
                                    .color(TEXT_PRIMARY),
                            );
                            if let Some((ref msg, when)) = self.toast {
                                if when.elapsed() < Duration::from_secs(3) {
                                    ui.add_space(12.0);
                                    ui.label(RichText::new(msg).size(12.0).color(ACCENT_GREEN));
                                }
                            }
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if !snap.connected {
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new("Bağlan").color(Color32::WHITE),
                                            )
                                            .fill(ACCENT_BLURPLE),
                                        )
                                        .clicked()
                                    {
                                        self.connect_now();
                                    }
                                }
                            });
                        });
                    });

                egui::TopBottomPanel::bottom("chat_input_bar")
                    .frame(egui::Frame::NONE.fill(pal.chat).inner_margin(Margin::symmetric(16, 12)))
                    .show_inside(ui, |ui| {
                        ui.horizontal(|ui| {
                            let input_resp = ui.add_sized(
                                Vec2::new(ui.available_width() - 88.0, 38.0),
                                egui::TextEdit::singleline(&mut self.chat_draft)
                                    .hint_text(format!("#{active_ch_name} kanalına mesaj gönder..."))
                                    .margin(Margin::symmetric(12, 9)),
                            );
                            let enter_pressed = input_resp.lost_focus()
                                && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            let send_clicked = ui
                                .add_sized(
                                    Vec2::new(78.0, 38.0),
                                    egui::Button::new(
                                        RichText::new("Gönder").strong().color(Color32::WHITE),
                                    )
                                    .fill(ACCENT_BLURPLE),
                                )
                                .clicked();

                            if (enter_pressed || send_clicked) && !self.chat_draft.trim().is_empty()
                            {
                                let msg = std::mem::take(&mut self.chat_draft);
                                self.net.send_chat(self.active_text_channel, msg);
                                input_resp.request_focus();
                            }
                        });
                    });

                let msgs: Vec<_> = snap
                    .messages
                    .iter()
                    .filter(|m| m.channel_id == self.active_text_channel)
                    .cloned()
                    .collect();

                egui::ScrollArea::vertical()
                    .stick_to_bottom(true)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        egui::Frame::NONE
                            .inner_margin(Margin::symmetric(16, 12))
                            .show(ui, |ui| {
                                for m in msgs {
                                    let author_av = snap
                                        .users
                                        .iter()
                                        .find(|u| u.id == m.author_id)
                                        .and_then(|u| u.avatar_b64.clone());
                                    ui.horizontal_top(|ui| {
                                        let key = format!("u-{}", m.author_id);
                                        self.draw_user_avatar(
                                            ui,
                                            ctx,
                                            &key,
                                            &m.author_name,
                                            m.author_color,
                                            author_av.as_deref(),
                                            36.0,
                                            false,
                                            None,
                                        );
                                        ui.add_space(6.0);
                                        ui.vertical(|ui| {
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new(&m.author_name)
                                                        .strong()
                                                        .size(13.5)
                                                        .color(Color32::from_rgb(
                                                            m.author_color[0].saturating_add(40),
                                                            m.author_color[1].saturating_add(40),
                                                            m.author_color[2].saturating_add(40),
                                                        )),
                                                );
                                                ui.label(
                                                    RichText::new(&m.timestamp)
                                                        .size(11.0)
                                                        .color(TEXT_MUTED),
                                                );
                                            });
                                            ui.label(
                                                RichText::new(&m.text)
                                                    .size(13.5)
                                                    .color(TEXT_PRIMARY),
                                            );
                                        });
                                    });
                                    ui.add_space(10.0);
                                }
                            });
                    });
            });

        // 5. Full Discord-Style Settings Window (Profile / Voice & Devices / Server / Appearance)
        if self.show_settings {
            let mut open = true;
            egui::Window::new("Ayarlar")
                .open(&mut open)
                .collapsible(false)
                .resizable(true)
                .default_size(Vec2::new(660.0, 480.0))
                .show(ctx, |ui| {
                    ui.horizontal_top(|ui| {
                        // Left Navigation Tabs
                        ui.vertical(|ui| {
                            ui.set_width(155.0);
                            ui.label(
                                RichText::new("KULLANICI AYARLARI")
                                    .size(10.5)
                                    .strong()
                                    .color(TEXT_MUTED),
                            );
                            ui.add_space(4.0);
                            for (tab, label) in [
                                (SettingsTab::Profile, "👤  Profil & PP"),
                                (SettingsTab::Voice, "🎤  Ses ve Cihazlar"),
                                (SettingsTab::Appearance, "🎨  Görünüm"),
                            ] {
                                let sel = self.settings_tab == tab;
                                if ui
                                    .add(
                                        egui::Button::new(RichText::new(label).size(13.0).color(
                                            if sel { Color32::WHITE } else { TEXT_PRIMARY },
                                        ))
                                        .fill(if sel { ACCENT_BLURPLE } else { Color32::TRANSPARENT })
                                        .min_size(Vec2::new(148.0, 32.0)),
                                    )
                                    .clicked()
                                {
                                    self.settings_tab = tab;
                                    if tab == SettingsTab::Voice {
                                        self.refresh_audio_devices();
                                    }
                                }
                            }
                            ui.add_space(12.0);
                            ui.label(
                                RichText::new("SUNUCU")
                                    .size(10.5)
                                    .strong()
                                    .color(TEXT_MUTED),
                            );
                            ui.add_space(4.0);
                            let srv_sel = self.settings_tab == SettingsTab::Server;
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("🌐  Sunucu Ayarları").size(13.0).color(
                                            if srv_sel { Color32::WHITE } else { TEXT_PRIMARY },
                                        ),
                                    )
                                    .fill(if srv_sel {
                                        ACCENT_BLURPLE
                                    } else {
                                        Color32::TRANSPARENT
                                    })
                                    .min_size(Vec2::new(148.0, 32.0)),
                                )
                                .clicked()
                            {
                                self.server_name_draft = snap.server_name.clone();
                                self.server_desc_draft = snap.server_description.clone();
                                self.settings_tab = SettingsTab::Server;
                            }
                        });

                        ui.separator();

                        // Right Settings Content
                        egui::ScrollArea::vertical().show(ui, |ui| {
                            ui.set_min_width(460.0);
                            match self.settings_tab {
                                SettingsTab::Profile => {
                                    ui.heading("Profil & Hesap Ayarları");
                                    ui.add_space(8.0);

                                    // Live Profile Preview Card
                                    egui::Frame::NONE
                                        .fill(pal.user_bar)
                                        .corner_radius(CornerRadius::same(12))
                                        .inner_margin(Margin::same(14))
                                        .show(ui, |ui| {
                                            ui.horizontal(|ui| {
                                                let nm = self.profile.username.clone();
                                                let col = self.profile.color;
                                                let av = self.profile.avatar_b64.clone();
                                                let st = self.profile.status;
                                                self.draw_user_avatar(
                                                    ui,
                                                    ctx,
                                                    "me",
                                                    &nm,
                                                    col,
                                                    av.as_deref(),
                                                    64.0,
                                                    false,
                                                    Some(st),
                                                );
                                                ui.add_space(10.0);
                                                ui.vertical(|ui| {
                                                    ui.label(
                                                        RichText::new(&self.profile.username)
                                                            .strong()
                                                            .size(16.0),
                                                    );
                                                    ui.label(
                                                        RichText::new(presence_label(
                                                            self.profile.status,
                                                        ))
                                                        .size(12.0)
                                                        .color(presence_color(self.profile.status)),
                                                    );
                                                    ui.add_space(4.0);
                                                    ui.horizontal(|ui| {
                                                        if ui
                                                            .add(
                                                                egui::Button::new(
                                                                    RichText::new(
                                                                        "PP Yükle (JPG/PNG/GIF)",
                                                                    )
                                                                    .color(Color32::WHITE),
                                                                )
                                                                .fill(ACCENT_BLURPLE),
                                                            )
                                                            .clicked()
                                                        {
                                                            self.pick_avatar_file();
                                                        }
                                                        if self.profile.avatar_b64.is_some()
                                                            && ui.button("PP Kaldır").clicked()
                                                        {
                                                            self.profile.avatar_b64 = None;
                                                            self.push_profile_to_server();
                                                            self.show_toast("Profil resmi kaldırıldı");
                                                        }
                                                    });
                                                });
                                            });
                                        });

                                    ui.add_space(12.0);
                                    ui.label(RichText::new("GÖRÜNEN İSİM").size(11.0).color(TEXT_MUTED));
                                    ui.text_edit_singleline(&mut self.profile.username);

                                    ui.add_space(8.0);
                                    ui.label(RichText::new("HAKKINDA / ÖZEL DURUM").size(11.0).color(TEXT_MUTED));
                                    ui.text_edit_singleline(&mut self.profile.bio);

                                    ui.add_space(8.0);
                                    ui.label(RichText::new("DURUM").size(11.0).color(TEXT_MUTED));
                                    ui.horizontal(|ui| {
                                        for st in [
                                            PresenceStatus::Online,
                                            PresenceStatus::Idle,
                                            PresenceStatus::Dnd,
                                            PresenceStatus::Invisible,
                                        ] {
                                            ui.selectable_value(
                                                &mut self.profile.status,
                                                st,
                                                presence_label(st),
                                            );
                                        }
                                    });

                                    ui.add_space(8.0);
                                    ui.label(RichText::new("AVATAR RENGİ").size(11.0).color(TEXT_MUTED));
                                    ui.horizontal(|ui| {
                                        for &c in PRESET_COLORS {
                                            let selected = self.profile.color == c;
                                            let btn = egui::Button::new("")
                                                .fill(Color32::from_rgb(c[0], c[1], c[2]))
                                                .stroke(if selected {
                                                    Stroke::new(2.0_f32, Color32::WHITE)
                                                } else {
                                                    Stroke::NONE
                                                })
                                                .corner_radius(CornerRadius::same(14))
                                                .min_size(Vec2::splat(26.0));
                                            if ui.add(btn).clicked() {
                                                self.profile.color = c;
                                            }
                                        }
                                    });

                                    ui.add_space(14.0);
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new("Profili Kaydet & Uygula")
                                                    .strong()
                                                    .color(Color32::WHITE),
                                            )
                                            .fill(ACCENT_GREEN)
                                            .min_size(Vec2::new(180.0, 34.0)),
                                        )
                                        .clicked()
                                    {
                                        self.push_profile_to_server();
                                        self.show_toast("Profil kaydedildi!");
                                    }
                                }

                                SettingsTab::Voice => {
                                    ui.horizontal(|ui| {
                                        ui.heading("Ses ve Cihaz Ayarları");
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if ui.button("🔄 Cihazları Yenile").clicked() {
                                                    self.refresh_audio_devices();
                                                }
                                            },
                                        );
                                    });
                                    ui.add_space(8.0);

                                    let mut device_changed = false;

                                    // Input Device Picker
                                    ui.label(
                                        RichText::new("GİRİŞ CİHAZI (MİKROFON)")
                                            .size(11.0)
                                            .strong()
                                            .color(TEXT_MUTED),
                                    );
                                    let cur_in = self
                                        .profile
                                        .input_device
                                        .as_deref()
                                        .unwrap_or("Varsayılan Sistem Mikrofonu");
                                    egui::ComboBox::from_id_salt("rc_input_dev")
                                        .width(420.0)
                                        .selected_text(cur_in)
                                        .show_ui(ui, |ui| {
                                            if ui
                                                .selectable_label(
                                                    self.profile.input_device.is_none(),
                                                    "Varsayılan Sistem Mikrofonu",
                                                )
                                                .clicked()
                                            {
                                                self.profile.input_device = None;
                                                device_changed = true;
                                            }
                                            for name in &self.input_devices {
                                                let sel = self.profile.input_device.as_deref()
                                                    == Some(name.as_str());
                                                if ui.selectable_label(sel, name).clicked() {
                                                    self.profile.input_device = Some(name.clone());
                                                    device_changed = true;
                                                }
                                            }
                                        });

                                    ui.add_space(10.0);

                                    // Output Device Picker (Headphones / Speakers / Monitor)
                                    ui.label(
                                        RichText::new("ÇIKIŞ CİHAZI (KULAKLIK / HOPARLÖR)")
                                            .size(11.0)
                                            .strong()
                                            .color(TEXT_MUTED),
                                    );
                                    let cur_out = self
                                        .profile
                                        .output_device
                                        .as_deref()
                                        .unwrap_or("Varsayılan Sistem Çıkışı");
                                    egui::ComboBox::from_id_salt("rc_output_dev")
                                        .width(420.0)
                                        .selected_text(cur_out)
                                        .show_ui(ui, |ui| {
                                            if ui
                                                .selectable_label(
                                                    self.profile.output_device.is_none(),
                                                    "Varsayılan Sistem Çıkışı",
                                                )
                                                .clicked()
                                            {
                                                self.profile.output_device = None;
                                                device_changed = true;
                                            }
                                            for name in &self.output_devices {
                                                let sel = self.profile.output_device.as_deref()
                                                    == Some(name.as_str());
                                                if ui.selectable_label(sel, name).clicked() {
                                                    self.profile.output_device = Some(name.clone());
                                                    device_changed = true;
                                                }
                                            }
                                        });

                                    if device_changed {
                                        self.profile.save();
                                        self.voice.restart_with_devices(
                                            self.profile.input_device.clone(),
                                            self.profile.output_device.clone(),
                                        );
                                        self.show_toast("Ses cihazı değiştirildi!");
                                    }

                                    ui.add_space(12.0);
                                    let mut in_gain = self.profile.input_gain * 100.0;
                                    if ui
                                        .add(
                                            egui::Slider::new(&mut in_gain, 0.0..=250.0)
                                                .text("Mikrofon Kazancı %"),
                                        )
                                        .changed()
                                    {
                                        self.profile.input_gain = in_gain / 100.0;
                                        self.voice.shared.set_input_gain(self.profile.input_gain);
                                        self.profile.save();
                                    }

                                    let mut out_gain = self.profile.output_gain * 100.0;
                                    if ui
                                        .add(
                                            egui::Slider::new(&mut out_gain, 0.0..=200.0)
                                                .text("Çıkış Sesi %"),
                                        )
                                        .changed()
                                    {
                                        self.profile.output_gain = out_gain / 100.0;
                                        self.voice.shared.set_output_gain(self.profile.output_gain);
                                        self.profile.save();
                                    }

                                    let mut vad = self.profile.vad_threshold * 1000.0;
                                    if ui
                                        .add(
                                            egui::Slider::new(&mut vad, 2.0..=150.0)
                                                .text("Gürültü Eşiği (VAD)"),
                                        )
                                        .changed()
                                    {
                                        self.profile.vad_threshold = vad / 1000.0;
                                        self.voice
                                            .shared
                                            .set_vad_threshold(self.profile.vad_threshold);
                                        self.profile.save();
                                    }

                                    ui.add_space(12.0);
                                    ui.label(
                                        RichText::new("MİKROFON TESTİ")
                                            .size(11.0)
                                            .strong()
                                            .color(TEXT_MUTED),
                                    );
                                    let testing = self.voice.shared.loopback.load(Ordering::Relaxed)
                                        || self.voice.is_local_test_only();
                                    ui.horizontal(|ui| {
                                        let btn_txt = if testing {
                                            "⏹ Testi Durdur"
                                        } else {
                                            "🎤 Mikrofonu Test Et (Kendini Dinle)"
                                        };
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new(btn_txt)
                                                        .strong()
                                                        .color(Color32::WHITE),
                                                )
                                                .fill(if testing {
                                                    ACCENT_RED
                                                } else {
                                                    ACCENT_BLURPLE
                                                })
                                                .min_size(Vec2::new(230.0, 34.0)),
                                            )
                                            .clicked()
                                        {
                                            if testing {
                                                self.voice
                                                    .shared
                                                    .loopback
                                                    .store(false, Ordering::Relaxed);
                                                if self.voice.is_local_test_only() {
                                                    self.voice.stop();
                                                }
                                            } else {
                                                self.voice
                                                    .shared
                                                    .loopback
                                                    .store(true, Ordering::Relaxed);
                                                if !self.voice.shared.running.load(Ordering::Relaxed)
                                                {
                                                    self.voice.start_local_test(
                                                        self.profile.input_device.clone(),
                                                        self.profile.output_device.clone(),
                                                    );
                                                }
                                            }
                                        }
                                    });

                                    ui.add_space(6.0);
                                    let lvl = self.voice.shared.mic_level();
                                    let (bar_rect, _) = ui.allocate_exact_size(
                                        Vec2::new(420.0, 10.0),
                                        egui::Sense::hover(),
                                    );
                                    ui.painter().rect_filled(
                                        bar_rect,
                                        CornerRadius::same(5),
                                        pal.input,
                                    );
                                    let fill = egui::Rect::from_min_size(
                                        bar_rect.min,
                                        Vec2::new(bar_rect.width() * lvl, bar_rect.height()),
                                    );
                                    ui.painter().rect_filled(
                                        fill,
                                        CornerRadius::same(5),
                                        ACCENT_GREEN,
                                    );
                                }

                                SettingsTab::Server => {
                                    ui.heading("Sunucu Ayarları");
                                    ui.add_space(8.0);

                                    ui.label(
                                        RichText::new("SUNUCU BAĞLANTISI (IP:PORT)")
                                            .size(11.0)
                                            .strong()
                                            .color(TEXT_MUTED),
                                    );
                                    ui.horizontal(|ui| {
                                        ui.text_edit_singleline(&mut self.profile.server_host);
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("Bağlan").color(Color32::WHITE),
                                                )
                                                .fill(ACCENT_BLURPLE),
                                            )
                                            .clicked()
                                        {
                                            self.profile.save();
                                            self.connect_now();
                                        }
                                        if ui.button("Yerel Sunucu").clicked() {
                                            self.net.start_local_server(
                                                self.server_name_draft.clone(),
                                            );
                                            self.profile.server_host = format!(
                                                "127.0.0.1:{}",
                                                rc_proto::DEFAULT_TCP_PORT
                                            );
                                            self.profile.save();
                                            self.connect_now();
                                        }
                                    });

                                    ui.add_space(12.0);
                                    ui.separator();
                                    ui.add_space(8.0);

                                    ui.label(
                                        RichText::new("SUNUCU ADI")
                                            .size(11.0)
                                            .strong()
                                            .color(TEXT_MUTED),
                                    );
                                    ui.text_edit_singleline(&mut self.server_name_draft);
                                    ui.add_space(6.0);
                                    ui.label(
                                        RichText::new("SUNUCU AÇIKLAMASI")
                                            .size(11.0)
                                            .strong()
                                            .color(TEXT_MUTED),
                                    );
                                    ui.text_edit_singleline(&mut self.server_desc_draft);
                                    ui.add_space(8.0);
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new("Sunucu Bilgilerini Güncelle")
                                                    .color(Color32::WHITE),
                                            )
                                            .fill(ACCENT_GREEN),
                                        )
                                        .clicked()
                                    {
                                        self.net.send(ClientPacket::UpdateServerSettings {
                                            server_name: self.server_name_draft.clone(),
                                            description: self.server_desc_draft.clone(),
                                        });
                                        self.show_toast("Sunucu ayarları güncellendi!");
                                    }

                                    ui.add_space(12.0);
                                    ui.separator();
                                    ui.add_space(8.0);
                                    ui.label(
                                        RichText::new("KANAL YÖNETİMİ")
                                            .size(11.0)
                                            .strong()
                                            .color(TEXT_MUTED),
                                    );
                                    for ch in &snap.channels {
                                        ui.horizontal(|ui| {
                                            let prefix = if ch.kind == ChannelKind::Text {
                                                "#"
                                            } else {
                                                "🔊"
                                            };
                                            ui.label(format!("{prefix} {}", ch.name));
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    if ui
                                                        .add(
                                                            egui::Button::new(
                                                                RichText::new("Sil")
                                                                    .size(11.0)
                                                                    .color(Color32::WHITE),
                                                            )
                                                            .fill(ACCENT_RED),
                                                        )
                                                        .clicked()
                                                    {
                                                        self.net.delete_channel(ch.id);
                                                    }
                                                },
                                            );
                                        });
                                    }
                                }

                                SettingsTab::Appearance => {
                                    ui.heading("Görünüm");
                                    ui.add_space(8.0);
                                    ui.label(RichText::new("TEMA").size(11.0).color(TEXT_MUTED));
                                    ui.horizontal(|ui| {
                                        for (th, label) in [
                                            (AppTheme::DiscordDark, "Discord Koyu"),
                                            (AppTheme::OledBlack, "OLED Siyah"),
                                            (AppTheme::MidnightPurple, "Gece Moru"),
                                        ] {
                                            if ui
                                                .selectable_label(self.profile.theme == th, label)
                                                .clicked()
                                            {
                                                self.profile.theme = th;
                                                self.profile.save();
                                            }
                                        }
                                    });
                                }
                            }
                        });
                    });
                });
            if !open {
                self.show_settings = false;
            }
        }

        // 6. Member Profile Popover Card
        if let Some(uid) = self.inspecting_user_id {
            if let Some(u) = snap.users.iter().find(|u| u.id == uid).cloned() {
                let mut open = true;
                egui::Window::new(format!("Profil — {}", u.username))
                    .open(&mut open)
                    .collapsible(false)
                    .resizable(false)
                    .default_width(280.0)
                    .show(ctx, |ui| {
                        ui.horizontal(|ui| {
                            let key = format!("u-{}", u.id);
                            self.draw_user_avatar(
                                ui,
                                ctx,
                                &key,
                                &u.username,
                                u.color,
                                u.avatar_b64.as_deref(),
                                56.0,
                                u.speaking,
                                Some(u.status),
                            );
                            ui.vertical(|ui| {
                                ui.label(RichText::new(&u.username).strong().size(15.0));
                                ui.label(
                                    RichText::new(presence_label(u.status))
                                        .size(11.5)
                                        .color(presence_color(u.status)),
                                );
                            });
                        });
                        if !u.bio.is_empty() {
                            ui.add_space(8.0);
                            ui.label(RichText::new(&u.bio).size(12.5).color(TEXT_PRIMARY));
                        }
                        if u.id != snap.my_user_id {
                            ui.add_space(8.0);
                            let mut g = self.voice.shared.get_user_gain(u.id) * 100.0;
                            if ui
                                .add(egui::Slider::new(&mut g, 0.0..=200.0).text("Kullanıcı Sesi %"))
                                .changed()
                            {
                                self.voice.shared.set_user_gain(u.id, g / 100.0);
                            }
                        }
                    });
                if !open {
                    self.inspecting_user_id = None;
                }
            } else {
                self.inspecting_user_id = None;
            }
        }

        // 7. New Channel Modal
        if self.show_new_channel {
            let mut open = true;
            egui::Window::new("Yeni Kanal Oluştur")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .default_width(300.0)
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.selectable_value(
                            &mut self.new_channel_kind,
                            ChannelKind::Text,
                            "# Metin Kanalı",
                        );
                        ui.selectable_value(
                            &mut self.new_channel_kind,
                            ChannelKind::Voice,
                            "🔊 Ses Kanalı",
                        );
                    });
                    ui.add_space(6.0);
                    ui.text_edit_singleline(&mut self.new_channel_name);
                    ui.add_space(8.0);
                    if ui
                        .add(
                            egui::Button::new(RichText::new("Oluştur").color(Color32::WHITE))
                                .fill(ACCENT_BLURPLE),
                        )
                        .clicked()
                        && !self.new_channel_name.trim().is_empty()
                    {
                        let name = std::mem::take(&mut self.new_channel_name);
                        self.net.create_channel(name, self.new_channel_kind);
                        self.show_new_channel = false;
                    }
                });
            if !open {
                self.show_new_channel = false;
            }
        }
    }
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Rust Communication")
            .with_inner_size([1140.0, 740.0])
            .with_min_inner_size([820.0, 540.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Rust Communication",
        options,
        Box::new(|cc| Ok(Box::new(RustCommApp::new(cc)))),
    )
}
