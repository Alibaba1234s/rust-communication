#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod avatar;
mod net;
mod profile;
mod voice;

use avatar::{load_avatar_file_to_b64, AvatarCache};
use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Stroke, Vec2};
use net::{NetClient, SharedNetState};
use profile::{AppTheme, LocalProfile};
use rc_proto::{ChannelKind, ClientPacket, PresenceStatus, ServerConfig, UserInfo};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use voice::{list_input_devices, list_output_devices, VoiceEngine};

const ACCENT_BLURPLE: Color32 = Color32::from_rgb(88, 101, 242);
const ACCENT_GREEN: Color32 = Color32::from_rgb(35, 165, 90);
const ACCENT_YELLOW: Color32 = Color32::from_rgb(240, 178, 50);
const ACCENT_RED: Color32 = Color32::from_rgb(218, 55, 60);
const ACCENT_GRAY: Color32 = Color32::from_rgb(116, 122, 134);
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
    [30, 41, 59],
    [124, 45, 18],
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    // User Settings
    MyAccount,
    ProfileCard,
    // App Settings
    VoiceAndVideo,
    Appearance,
    // Server Settings
    ServerOverview,
    ServerChannels,
    ServerMembers,
    ServerConnection,
}

#[derive(Clone, Copy)]
struct ThemePalette {
    rail: Color32,
    sidebar: Color32,
    chat: Color32,
    user_bar: Color32,
    input: Color32,
    card: Color32,
}

fn palette_for(theme: AppTheme) -> ThemePalette {
    match theme {
        AppTheme::DiscordDark => ThemePalette {
            rail: Color32::from_rgb(18, 19, 22),
            sidebar: Color32::from_rgb(27, 29, 34),
            chat: Color32::from_rgb(35, 37, 43),
            user_bar: Color32::from_rgb(20, 21, 25),
            input: Color32::from_rgb(45, 48, 56),
            card: Color32::from_rgb(17, 18, 20),
        },
        AppTheme::OledBlack => ThemePalette {
            rail: Color32::from_rgb(4, 4, 6),
            sidebar: Color32::from_rgb(10, 10, 13),
            chat: Color32::from_rgb(15, 15, 19),
            user_bar: Color32::from_rgb(7, 7, 9),
            input: Color32::from_rgb(24, 25, 31),
            card: Color32::from_rgb(8, 8, 11),
        },
        AppTheme::MidnightPurple => ThemePalette {
            rail: Color32::from_rgb(16, 12, 26),
            sidebar: Color32::from_rgb(24, 19, 38),
            chat: Color32::from_rgb(31, 25, 50),
            user_bar: Color32::from_rgb(18, 14, 30),
            input: Color32::from_rgb(44, 37, 68),
            card: Color32::from_rgb(15, 11, 25),
        },
    }
}

fn presence_color(status: PresenceStatus, online: bool) -> Color32 {
    if !online {
        return ACCENT_GRAY;
    }
    match status {
        PresenceStatus::Online => ACCENT_GREEN,
        PresenceStatus::Idle => ACCENT_YELLOW,
        PresenceStatus::Dnd => ACCENT_RED,
        PresenceStatus::Invisible => ACCENT_GRAY,
    }
}

fn presence_label(status: PresenceStatus, online: bool) -> &'static str {
    if !online {
        return "Çevrimdışı";
    }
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
    server_cfg_draft: ServerConfig,
    new_channel_name: String,
    new_channel_topic: String,
    new_channel_kind: ChannelKind,
    new_channel_limit: u32,
    editing_channel_id: Option<u32>,
    edit_ch_name: String,
    edit_ch_topic: String,
    edit_ch_limit: u32,
    member_search: String,
    show_new_channel_modal: bool,
    selected_volume_user: Option<u32>,
    inspecting_user_id: Option<u32>,
    last_voice_sync: (bool, bool, bool),
    auto_connect_pending: Option<Instant>,
    toast: Option<(String, Instant)>,
    applied_theme: AppTheme,
    applied_scale: f32,
}

impl RustCommApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let profile = LocalProfile::load();
        apply_theme(&cc.egui_ctx, profile.theme);
        cc.egui_ctx.set_pixels_per_point(profile.ui_scale);

        let voice = VoiceEngine::new();
        voice.shared.set_input_gain(profile.input_gain);
        voice.shared.set_output_gain(profile.output_gain);
        voice.shared.set_vad_threshold(profile.vad_threshold);
        voice
            .shared
            .noise_filter
            .store(profile.noise_filter, Ordering::Relaxed);

        let net = NetClient::new();
        net.start_local_server("Rust Communication".to_string());

        let input_devices = list_input_devices();
        let output_devices = list_output_devices();

        Self {
            net,
            voice,
            applied_theme: profile.theme,
            applied_scale: profile.ui_scale,
            profile,
            avatars: AvatarCache::new(),
            input_devices,
            output_devices,
            active_text_channel: 1,
            active_voice_channel: None,
            chat_draft: String::new(),
            show_settings: false,
            settings_tab: SettingsTab::MyAccount,
            server_cfg_draft: ServerConfig::default(),
            new_channel_name: String::new(),
            new_channel_topic: String::new(),
            new_channel_kind: ChannelKind::Text,
            new_channel_limit: 0,
            editing_channel_id: None,
            edit_ch_name: String::new(),
            edit_ch_topic: String::new(),
            edit_ch_limit: 0,
            member_search: String::new(),
            show_new_channel_modal: false,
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

    fn open_settings(&mut self, tab: SettingsTab, snap: &SharedNetState) {
        self.refresh_audio_devices();
        self.server_cfg_draft = snap.server_config.clone();
        self.settings_tab = tab;
        self.show_settings = true;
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
        self.net.connect_with_profile(&self.profile);
    }

    fn push_profile_to_server(&mut self) {
        self.profile.save();
        self.net.send(ClientPacket::UpdateProfile {
            username: self.profile.username.clone(),
            color: self.profile.color,
            banner_color: self.profile.banner_color,
            bio: self.profile.bio.clone(),
            custom_status: self.profile.custom_status.clone(),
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

    #[allow(clippy::too_many_arguments)]
    fn draw_avatar_rect(
        &mut self,
        painter: &egui::Painter,
        ctx: &egui::Context,
        rect: egui::Rect,
        cache_key: &str,
        name: &str,
        color: [u8; 3],
        avatar_b64: Option<&str>,
        speaking: bool,
        presence: Option<(PresenceStatus, bool)>,
        dimmed: bool,
        bg_ring_color: Color32,
    ) {
        let center = rect.center();
        let size = rect.width();
        let radius = size * 0.5;
        let tint = if dimmed {
            Color32::from_rgba_unmultiplied(180, 180, 190, 130)
        } else {
            Color32::WHITE
        };

        if speaking {
            painter.circle_stroke(center, radius + 2.2_f32, Stroke::new(2.3_f32, ACCENT_GREEN));
        }

        let mut drew_img = false;
        if let Some(b64) = avatar_b64 {
            if let Some(tex) = self.avatars.get_or_decode(ctx, cache_key, b64) {
                let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
                painter.image(tex.id(), rect, uv, tint);
                painter.rect_stroke(
                    rect,
                    CornerRadius::same((size * 0.25) as u8),
                    Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 24)),
                    egui::StrokeKind::Inside,
                );
                drew_img = true;
            }
        }

        if !drew_img {
            let base = if dimmed {
                Color32::from_rgba_unmultiplied(color[0] / 2, color[1] / 2, color[2] / 2, 165)
            } else {
                Color32::from_rgb(color[0], color[1], color[2])
            };
            painter.circle_filled(center, radius, base);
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
                tint,
            );
        }

        if let Some((st, online)) = presence {
            let dot_r = (size * 0.165).clamp(3.8, 7.5);
            let dot_pos = egui::pos2(rect.max.x - dot_r * 0.55, rect.max.y - dot_r * 0.55);
            painter.circle_filled(dot_pos, dot_r + 1.8, bg_ring_color);
            painter.circle_filled(dot_pos, dot_r, presence_color(st, online));
        }
    }

    #[allow(clippy::too_many_arguments)]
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
        presence: Option<(PresenceStatus, bool)>,
        dimmed: bool,
        bg_ring_color: Color32,
    ) {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
        let painter = ui.painter().clone();
        self.draw_avatar_rect(
            &painter,
            ctx,
            rect,
            cache_key,
            name,
            color,
            avatar_b64,
            speaking,
            presence,
            dimmed,
            bg_ring_color,
        );
    }

    /// Renders a rich Discord-style profile card (banner + overlapping avatar + badges + bio + join dates).
    fn render_discord_profile_card(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        user: &UserInfo,
        cache_key: &str,
        is_self: bool,
        pal: ThemePalette,
    ) {
        egui::Frame::NONE
            .fill(pal.card)
            .corner_radius(CornerRadius::same(14))
            .stroke(Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 18)))
            .show(ui, |ui| {
                let card_w = ui.available_width().clamp(280.0, 440.0);
                ui.set_width(card_w);

                // Top Banner + Overlapping Avatar header
                let banner_h = 74.0;
                let avatar_sz = 68.0;
                let header_h = banner_h + 36.0;
                let (hdr_rect, _) =
                    ui.allocate_exact_size(Vec2::new(card_w, header_h), egui::Sense::hover());
                let painter = ui.painter().clone();

                let banner_rect = egui::Rect::from_min_size(hdr_rect.min, Vec2::new(card_w, banner_h));
                painter.rect_filled(
                    banner_rect,
                    CornerRadius {
                        nw: 14,
                        ne: 14,
                        sw: 0,
                        se: 0,
                    },
                    Color32::from_rgb(
                        user.banner_color[0],
                        user.banner_color[1],
                        user.banner_color[2],
                    ),
                );

                // Role pill on top-right of banner
                if !user.role.is_empty() {
                    let role_bg = if user.role == "Kurucu" {
                        Color32::from_rgb(180, 118, 22)
                    } else {
                        Color32::from_rgba_unmultiplied(0, 0, 0, 155)
                    };
                    let pill_rect = egui::Rect::from_min_size(
                        egui::pos2(banner_rect.max.x - 86.0, banner_rect.min.y + 10.0),
                        Vec2::new(74.0, 22.0),
                    );
                    painter.rect_filled(pill_rect, CornerRadius::same(11), role_bg);
                    painter.text(
                        pill_rect.center(),
                        egui::Align2::CENTER_CENTER,
                        &user.role,
                        egui::FontId::proportional(11.0),
                        Color32::WHITE,
                    );
                }

                // Cutout ring + Avatar overlapping banner bottom
                let av_min = egui::pos2(hdr_rect.min.x + 16.0, hdr_rect.min.y + banner_h - 34.0);
                let av_rect = egui::Rect::from_min_size(av_min, Vec2::splat(avatar_sz));
                painter.circle_filled(av_rect.center(), avatar_sz * 0.5 + 5.0, pal.card);

                self.draw_avatar_rect(
                    &painter,
                    ctx,
                    av_rect,
                    cache_key,
                    &user.username,
                    user.color,
                    user.avatar_b64.as_deref(),
                    user.speaking,
                    Some((user.status, user.online)),
                    false,
                    pal.card,
                );

                // Body Details inside padded container
                egui::Frame::NONE
                    .inner_margin(Margin {
                        left: 16,
                        right: 16,
                        top: 4,
                        bottom: 16,
                    })
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(&user.username)
                                    .strong()
                                    .size(18.0)
                                    .color(TEXT_PRIMARY),
                            );
                            ui.label(
                                RichText::new(format!(
                                    "· {}",
                                    presence_label(user.status, user.online)
                                ))
                                .size(12.0)
                                .color(presence_color(user.status, user.online)),
                            );
                        });
                        if !user.handle.is_empty() {
                            ui.label(
                                RichText::new(format!("@{}", user.handle))
                                    .size(12.0)
                                    .color(TEXT_MUTED),
                            );
                        }
                        if !user.custom_status.is_empty() {
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(format!("💬 {}", user.custom_status))
                                    .size(12.5)
                                    .color(Color32::from_rgb(210, 214, 222)),
                            );
                        }

                        ui.add_space(10.0);

                        // Inner dark info box (Discord style)
                        egui::Frame::NONE
                            .fill(pal.user_bar)
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::same(12))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(
                                    RichText::new("HAKKIMDA")
                                        .strong()
                                        .size(10.5)
                                        .color(TEXT_MUTED),
                                );
                                ui.add_space(3.0);
                                let bio_txt = if user.bio.trim().is_empty() {
                                    "Henüz bir açıklama eklenmemiş."
                                } else {
                                    user.bio.as_str()
                                };
                                ui.label(RichText::new(bio_txt).size(12.5).color(TEXT_PRIMARY));

                                ui.add_space(10.0);
                                ui.separator();
                                ui.add_space(8.0);

                                ui.label(
                                    RichText::new("ÜYELİK TARİHLERİ")
                                        .strong()
                                        .size(10.5)
                                        .color(TEXT_MUTED),
                                );
                                ui.add_space(5.0);
                                ui.columns(2, |cols| {
                                    cols[0].label(
                                        RichText::new("Rust Comm Katılma")
                                            .size(10.5)
                                            .color(TEXT_MUTED),
                                    );
                                    let acc_dt = if user.account_created_at.is_empty() {
                                        "23 Ara 2026"
                                    } else {
                                        user.account_created_at.as_str()
                                    };
                                    cols[0].label(
                                        RichText::new(format!("📅 {acc_dt}"))
                                            .strong()
                                            .size(12.0)
                                            .color(TEXT_PRIMARY),
                                    );

                                    cols[1].label(
                                        RichText::new("Sunucuya Katılma")
                                            .size(10.5)
                                            .color(TEXT_MUTED),
                                    );
                                    let srv_dt = if user.server_joined_at.is_empty() {
                                        "Bugün"
                                    } else {
                                        user.server_joined_at.as_str()
                                    };
                                    cols[1].label(
                                        RichText::new(format!("🏠 {srv_dt}"))
                                            .strong()
                                            .size(12.0)
                                            .color(TEXT_PRIMARY),
                                    );
                                });

                                if !is_self {
                                    ui.add_space(10.0);
                                    ui.separator();
                                    ui.add_space(6.0);
                                    ui.label(
                                        RichText::new("KULLANICI SES SEVİYESİ")
                                            .strong()
                                            .size(10.5)
                                            .color(TEXT_MUTED),
                                    );
                                    let mut g = self.voice.shared.get_user_gain(user.id) * 100.0;
                                    if ui
                                        .add(egui::Slider::new(&mut g, 0.0..=200.0).suffix("%"))
                                        .changed()
                                    {
                                        self.voice.shared.set_user_gain(user.id, g / 100.0);
                                    }
                                }
                            });
                    });
            });
    }

    fn render_full_settings(&mut self, ctx: &egui::Context, snap: &SharedNetState, pal: ThemePalette) {
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.show_settings = false;
            return;
        }

        // Left Category Sidebar inside Full-Window Settings
        egui::SidePanel::left("settings_nav_rail")
            .exact_width(235.0)
            .resizable(false)
            .frame(egui::Frame::NONE.fill(pal.sidebar).inner_margin(Margin::symmetric(14, 18)))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    let mut nav_item = |ui: &mut egui::Ui, tab: SettingsTab, label: &str| {
                        let active = self.settings_tab == tab;
                        let btn = egui::Button::new(
                            RichText::new(label)
                                .size(13.5)
                                .color(if active { Color32::WHITE } else { TEXT_PRIMARY }),
                        )
                        .fill(if active {
                            ACCENT_BLURPLE
                        } else {
                            Color32::TRANSPARENT
                        })
                        .min_size(Vec2::new(ui.available_width(), 34.0));
                        if ui.add(btn).clicked() {
                            self.settings_tab = tab;
                            if tab == SettingsTab::VoiceAndVideo {
                                self.refresh_audio_devices();
                            } else if matches!(
                                tab,
                                SettingsTab::ServerOverview
                                    | SettingsTab::ServerChannels
                                    | SettingsTab::ServerMembers
                                    | SettingsTab::ServerConnection
                            ) {
                                self.server_cfg_draft = snap.server_config.clone();
                            }
                        }
                    };

                    ui.label(
                        RichText::new("KULLANICI AYARLARI")
                            .size(10.5)
                            .strong()
                            .color(TEXT_MUTED),
                    );
                    ui.add_space(4.0);
                    nav_item(ui, SettingsTab::MyAccount, "👤  Hesabım");
                    nav_item(ui, SettingsTab::ProfileCard, "🪪  Profil & PP (GIF/JPG)");

                    ui.add_space(14.0);
                    ui.separator();
                    ui.add_space(10.0);

                    ui.label(
                        RichText::new("UYGULAMA AYARLARI")
                            .size(10.5)
                            .strong()
                            .color(TEXT_MUTED),
                    );
                    ui.add_space(4.0);
                    nav_item(ui, SettingsTab::VoiceAndVideo, "🎤  Ses ve Cihazlar");
                    nav_item(ui, SettingsTab::Appearance, "🎨  Görünüm & Ölçek");

                    ui.add_space(14.0);
                    ui.separator();
                    ui.add_space(10.0);

                    ui.label(
                        RichText::new("SUNUCU AYARLARI")
                            .size(10.5)
                            .strong()
                            .color(TEXT_MUTED),
                    );
                    ui.add_space(4.0);
                    nav_item(ui, SettingsTab::ServerOverview, "🏠  Genel Bakış");
                    nav_item(ui, SettingsTab::ServerChannels, "📂  Kanallar");
                    nav_item(ui, SettingsTab::ServerMembers, "👥  Üyeler");
                    nav_item(ui, SettingsTab::ServerConnection, "🌐  Davet & Bağlantı");

                    ui.add_space(18.0);
                    ui.separator();
                    ui.add_space(10.0);
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("← Sohbete Dön (ESC)")
                                    .strong()
                                    .color(Color32::WHITE),
                            )
                            .fill(pal.input)
                            .min_size(Vec2::new(ui.available_width(), 36.0)),
                        )
                        .clicked()
                    {
                        self.show_settings = false;
                    }
                });
            });

        // Main Full-Window Settings Content Area
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(pal.chat).inner_margin(Margin::symmetric(28, 20)))
            .show(ctx, |ui| {
                // Top Bar with Title + Close (ESC) pill
                ui.horizontal(|ui| {
                    let title = match self.settings_tab {
                        SettingsTab::MyAccount => "Hesabım",
                        SettingsTab::ProfileCard => "Profil, PP & Banner",
                        SettingsTab::VoiceAndVideo => "Ses ve Cihaz Ayarları (48 kHz Stüdyo)",
                        SettingsTab::Appearance => "Görünüm ve Çözünürlük Ölçeği",
                        SettingsTab::ServerOverview => "Sunucu Genel Bakış",
                        SettingsTab::ServerChannels => "Sunucu Kanal Yönetimi",
                        SettingsTab::ServerMembers => "Sunucu Üyeleri",
                        SettingsTab::ServerConnection => "Sunucu Bağlantısı & Davet",
                    };
                    ui.heading(RichText::new(title).strong().size(20.0).color(TEXT_PRIMARY));

                    if let Some((ref msg, when)) = self.toast {
                        if when.elapsed() < Duration::from_secs(3) {
                            ui.add_space(12.0);
                            ui.label(RichText::new(msg).size(12.5).color(ACCENT_GREEN));
                        }
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("✕  ESC").strong().size(12.5).color(TEXT_PRIMARY),
                                )
                                .fill(pal.input)
                                .corner_radius(CornerRadius::same(18))
                                .min_size(Vec2::new(76.0, 34.0)),
                            )
                            .clicked()
                        {
                            self.show_settings = false;
                        }
                    });
                });
                ui.add_space(8.0);
                ui.separator();
                ui.add_space(12.0);

                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let content_w = ui.available_width().min(760.0);
                        ui.set_max_width(content_w);

                        let my_user = snap
                            .users
                            .iter()
                            .find(|u| u.id == snap.my_user_id)
                            .cloned()
                            .unwrap_or_else(|| UserInfo {
                                id: snap.my_user_id,
                                handle: self.profile.handle.clone(),
                                username: self.profile.username.clone(),
                                color: self.profile.color,
                                banner_color: self.profile.banner_color,
                                bio: self.profile.bio.clone(),
                                custom_status: self.profile.custom_status.clone(),
                                status: self.profile.status,
                                online: true,
                                role: "Kurucu".to_string(),
                                account_created_at: self.profile.account_created_at.clone(),
                                server_joined_at: "Bugün".to_string(),
                                avatar_b64: self.profile.avatar_b64.clone(),
                                voice_channel_id: self.active_voice_channel,
                                muted: false,
                                deafened: false,
                                speaking: false,
                            });

                        match self.settings_tab {
                            SettingsTab::MyAccount => {
                                self.render_discord_profile_card(
                                    ui, ctx, &my_user, "me", true, pal,
                                );
                                ui.add_space(16.0);

                                egui::Frame::NONE
                                    .fill(pal.sidebar)
                                    .corner_radius(CornerRadius::same(12))
                                    .inner_margin(Margin::same(16))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.label(
                                            RichText::new("HESAP BİLGİLERİ")
                                                .strong()
                                                .size(11.5)
                                                .color(TEXT_MUTED),
                                        );
                                        ui.add_space(8.0);
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new("Kullanıcı Etiketi:")
                                                    .color(TEXT_MUTED),
                                            );
                                            ui.label(
                                                RichText::new(format!("@{}", self.profile.handle))
                                                    .strong(),
                                            );
                                        });
                                        ui.add_space(6.0);
                                        ui.label(
                                            RichText::new("Görünen İsim")
                                                .size(11.5)
                                                .color(TEXT_MUTED),
                                        );
                                        ui.add_sized(
                                            Vec2::new(ui.available_width().min(420.0), 34.0),
                                            egui::TextEdit::singleline(&mut self.profile.username),
                                        );

                                        ui.add_space(8.0);
                                        ui.label(
                                            RichText::new("Çevrimiçi Durumu")
                                                .size(11.5)
                                                .color(TEXT_MUTED),
                                        );
                                        ui.horizontal_wrapped(|ui| {
                                            for st in [
                                                PresenceStatus::Online,
                                                PresenceStatus::Idle,
                                                PresenceStatus::Dnd,
                                                PresenceStatus::Invisible,
                                            ] {
                                                ui.selectable_value(
                                                    &mut self.profile.status,
                                                    st,
                                                    presence_label(st, true),
                                                );
                                            }
                                        });

                                        ui.add_space(12.0);
                                        ui.horizontal(|ui| {
                                            if ui
                                                .add(
                                                    egui::Button::new(
                                                        RichText::new("Kaydet & Güncelle")
                                                            .strong()
                                                            .color(Color32::WHITE),
                                                    )
                                                    .fill(ACCENT_GREEN)
                                                    .min_size(Vec2::new(150.0, 36.0)),
                                                )
                                                .clicked()
                                            {
                                                self.push_profile_to_server();
                                                self.show_toast("Hesap bilgileri güncellendi!");
                                            }
                                            if ui
                                                .add(
                                                    egui::Button::new("Profil & PP Düzenle →")
                                                        .min_size(Vec2::new(160.0, 36.0)),
                                                )
                                                .clicked()
                                            {
                                                self.settings_tab = SettingsTab::ProfileCard;
                                            }
                                        });
                                    });
                            }

                            SettingsTab::ProfileCard => {
                                ui.columns(2, |cols| {
                                    // Left column: Editors
                                    cols[0].label(
                                        RichText::new("PROFİL RESMİ (JPG / PNG / HAREKETLİ GIF)")
                                            .size(11.0)
                                            .strong()
                                            .color(TEXT_MUTED),
                                    );
                                    cols[0].add_space(6.0);
                                    cols[0].horizontal(|ui| {
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("🖼 PP Seç & Yükle")
                                                        .strong()
                                                        .color(Color32::WHITE),
                                                )
                                                .fill(ACCENT_BLURPLE)
                                                .min_size(Vec2::new(145.0, 34.0)),
                                            )
                                            .clicked()
                                        {
                                            self.pick_avatar_file();
                                        }
                                        if self.profile.avatar_b64.is_some()
                                            && ui
                                                .add(
                                                    egui::Button::new("PP Kaldır")
                                                        .min_size(Vec2::new(90.0, 34.0)),
                                                )
                                                .clicked()
                                        {
                                            self.profile.avatar_b64 = None;
                                            self.push_profile_to_server();
                                            self.show_toast("Profil resmi kaldırıldı");
                                        }
                                    });

                                    cols[0].add_space(12.0);
                                    cols[0].label(
                                        RichText::new("ÖZEL DURUM YAZISI")
                                            .size(11.0)
                                            .strong()
                                            .color(TEXT_MUTED),
                                    );
                                    cols[0].text_edit_singleline(&mut self.profile.custom_status);

                                    cols[0].add_space(10.0);
                                    cols[0].label(
                                        RichText::new("HAKKIMDA (BİO)")
                                            .size(11.0)
                                            .strong()
                                            .color(TEXT_MUTED),
                                    );
                                    cols[0].add(
                                        egui::TextEdit::multiline(&mut self.profile.bio)
                                            .desired_rows(3),
                                    );

                                    cols[0].add_space(10.0);
                                    cols[0].label(
                                        RichText::new("BANNER RENGİ")
                                            .size(11.0)
                                            .strong()
                                            .color(TEXT_MUTED),
                                    );
                                    cols[0].horizontal_wrapped(|ui| {
                                        for &c in PRESET_COLORS {
                                            let sel = self.profile.banner_color == c;
                                            let b = egui::Button::new("")
                                                .fill(Color32::from_rgb(c[0], c[1], c[2]))
                                                .stroke(if sel {
                                                    Stroke::new(2.0_f32, Color32::WHITE)
                                                } else {
                                                    Stroke::NONE
                                                })
                                                .corner_radius(CornerRadius::same(8))
                                                .min_size(Vec2::new(28.0, 22.0));
                                            if ui.add(b).clicked() {
                                                self.profile.banner_color = c;
                                            }
                                        }
                                    });

                                    cols[0].add_space(10.0);
                                    cols[0].label(
                                        RichText::new("VARSAYILAN AVATAR RENGİ")
                                            .size(11.0)
                                            .strong()
                                            .color(TEXT_MUTED),
                                    );
                                    cols[0].horizontal_wrapped(|ui| {
                                        for &c in PRESET_COLORS {
                                            let sel = self.profile.color == c;
                                            let b = egui::Button::new("")
                                                .fill(Color32::from_rgb(c[0], c[1], c[2]))
                                                .stroke(if sel {
                                                    Stroke::new(2.0_f32, Color32::WHITE)
                                                } else {
                                                    Stroke::NONE
                                                })
                                                .corner_radius(CornerRadius::same(13))
                                                .min_size(Vec2::splat(26.0));
                                            if ui.add(b).clicked() {
                                                self.profile.color = c;
                                            }
                                        }
                                    });

                                    cols[0].add_space(14.0);
                                    if cols[0]
                                        .add(
                                            egui::Button::new(
                                                RichText::new("Profili Kaydet")
                                                    .strong()
                                                    .color(Color32::WHITE),
                                            )
                                            .fill(ACCENT_GREEN)
                                            .min_size(Vec2::new(160.0, 36.0)),
                                        )
                                        .clicked()
                                    {
                                        self.push_profile_to_server();
                                        self.show_toast("Profil kartı güncellendi!");
                                    }

                                    // Right column: Live Discord Card Preview
                                    cols[1].label(
                                        RichText::new("CANLI PROFİL KARTI ÖNİZLEMESİ")
                                            .size(11.0)
                                            .strong()
                                            .color(TEXT_MUTED),
                                    );
                                    cols[1].add_space(6.0);
                                    let preview_user = UserInfo {
                                        username: self.profile.username.clone(),
                                        color: self.profile.color,
                                        banner_color: self.profile.banner_color,
                                        bio: self.profile.bio.clone(),
                                        custom_status: self.profile.custom_status.clone(),
                                        status: self.profile.status,
                                        avatar_b64: self.profile.avatar_b64.clone(),
                                        ..my_user
                                    };
                                    self.render_discord_profile_card(
                                        &mut cols[1],
                                        ctx,
                                        &preview_user,
                                        "me",
                                        true,
                                        pal,
                                    );
                                });
                            }

                            SettingsTab::VoiceAndVideo => {
                                egui::Frame::NONE
                                    .fill(pal.sidebar)
                                    .corner_radius(CornerRadius::same(12))
                                    .inner_margin(Margin::same(16))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new("SES CİHAZLARI (48 kHz 16-bit Stüdyo PCM)")
                                                    .strong()
                                                    .size(12.0)
                                                    .color(ACCENT_GREEN),
                                            );
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    if ui.button("🔄 Cihazları Yenile").clicked() {
                                                        self.refresh_audio_devices();
                                                    }
                                                },
                                            );
                                        });
                                        ui.add_space(10.0);

                                        let mut dev_changed = false;
                                        let combo_w = (ui.available_width() - 20.0).clamp(240.0, 520.0);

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
                                        egui::ComboBox::from_id_salt("rc_in_picker")
                                            .width(combo_w)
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
                                                    dev_changed = true;
                                                }
                                                for name in &self.input_devices {
                                                    let sel = self.profile.input_device.as_deref()
                                                        == Some(name.as_str());
                                                    if ui.selectable_label(sel, name).clicked() {
                                                        self.profile.input_device =
                                                            Some(name.clone());
                                                        dev_changed = true;
                                                    }
                                                }
                                            });

                                        ui.add_space(10.0);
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
                                        egui::ComboBox::from_id_salt("rc_out_picker")
                                            .width(combo_w)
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
                                                    dev_changed = true;
                                                }
                                                for name in &self.output_devices {
                                                    let sel = self.profile.output_device.as_deref()
                                                        == Some(name.as_str());
                                                    if ui.selectable_label(sel, name).clicked() {
                                                        self.profile.output_device =
                                                            Some(name.clone());
                                                        dev_changed = true;
                                                    }
                                                }
                                            });

                                        if dev_changed {
                                            self.profile.save();
                                            self.voice.restart_with_devices(
                                                self.profile.input_device.clone(),
                                                self.profile.output_device.clone(),
                                            );
                                            self.show_toast("Ses cihazı anında değiştirildi!");
                                        }

                                        ui.add_space(14.0);
                                        let mut in_gain = self.profile.input_gain * 100.0;
                                        if ui
                                            .add(
                                                egui::Slider::new(&mut in_gain, 0.0..=250.0)
                                                    .text("Mikrofon Ses Düzeyi %"),
                                            )
                                            .changed()
                                        {
                                            self.profile.input_gain = in_gain / 100.0;
                                            self.voice
                                                .shared
                                                .set_input_gain(self.profile.input_gain);
                                            self.profile.save();
                                        }

                                        let mut out_gain = self.profile.output_gain * 100.0;
                                        if ui
                                            .add(
                                                egui::Slider::new(&mut out_gain, 0.0..=200.0)
                                                    .text("Çıkış (Kulaklık) Ses Düzeyi %"),
                                            )
                                            .changed()
                                        {
                                            self.profile.output_gain = out_gain / 100.0;
                                            self.voice
                                                .shared
                                                .set_output_gain(self.profile.output_gain);
                                            self.profile.save();
                                        }

                                        let mut vad = self.profile.vad_threshold * 1000.0;
                                        if ui
                                            .add(
                                                egui::Slider::new(&mut vad, 2.0..=150.0)
                                                    .text("Giriş Hassasiyeti / Gürültü Kapısı"),
                                            )
                                            .changed()
                                        {
                                            self.profile.vad_threshold = vad / 1000.0;
                                            self.voice
                                                .shared
                                                .set_vad_threshold(self.profile.vad_threshold);
                                            self.profile.save();
                                        }

                                        ui.add_space(6.0);
                                        if ui
                                            .checkbox(
                                                &mut self.profile.noise_filter,
                                                "Cızırtı & Dip Gürültü Filtresi (85 Hz High-Pass + Soft Limiter)",
                                            )
                                            .changed()
                                        {
                                            self.voice
                                                .shared
                                                .noise_filter
                                                .store(self.profile.noise_filter, Ordering::Relaxed);
                                            self.profile.save();
                                        }

                                        ui.add_space(14.0);
                                        ui.label(
                                            RichText::new("MİKROFON TESTİ")
                                                .size(11.0)
                                                .strong()
                                                .color(TEXT_MUTED),
                                        );
                                        let testing =
                                            self.voice.shared.loopback.load(Ordering::Relaxed)
                                                || self.voice.is_local_test_only();
                                        let btn_txt = if testing {
                                            "⏹ Testi Durdur"
                                        } else {
                                            "🎤 Kontrol Edelim (Kendini Dinle)"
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
                                                .min_size(Vec2::new(230.0, 36.0)),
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

                                        ui.add_space(8.0);
                                        let lvl = self.voice.shared.mic_level();
                                        let (bar_rect, _) = ui.allocate_exact_size(
                                            Vec2::new(combo_w, 12.0),
                                            egui::Sense::hover(),
                                        );
                                        ui.painter().rect_filled(
                                            bar_rect,
                                            CornerRadius::same(6),
                                            pal.input,
                                        );
                                        let fill = egui::Rect::from_min_size(
                                            bar_rect.min,
                                            Vec2::new(bar_rect.width() * lvl, bar_rect.height()),
                                        );
                                        ui.painter().rect_filled(
                                            fill,
                                            CornerRadius::same(6),
                                            ACCENT_GREEN,
                                        );
                                    });
                            }

                            SettingsTab::Appearance => {
                                egui::Frame::NONE
                                    .fill(pal.sidebar)
                                    .corner_radius(CornerRadius::same(12))
                                    .inner_margin(Margin::same(16))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.label(
                                            RichText::new("RENK TEMASI")
                                                .size(11.0)
                                                .strong()
                                                .color(TEXT_MUTED),
                                        );
                                        ui.add_space(6.0);
                                        ui.horizontal_wrapped(|ui| {
                                            for (th, label) in [
                                                (AppTheme::DiscordDark, "Discord Koyu"),
                                                (AppTheme::OledBlack, "OLED Tam Siyah"),
                                                (AppTheme::MidnightPurple, "Gece Moru"),
                                            ] {
                                                if ui
                                                    .selectable_label(
                                                        self.profile.theme == th,
                                                        label,
                                                    )
                                                    .clicked()
                                                {
                                                    self.profile.theme = th;
                                                    self.profile.save();
                                                }
                                            }
                                        });

                                        ui.add_space(16.0);
                                        ui.label(
                                            RichText::new("ARAYÜZ ÖLÇEĞİ (ÇÖZÜNÜRLÜK SIĞDIRMA)")
                                                .size(11.0)
                                                .strong()
                                                .color(TEXT_MUTED),
                                        );
                                        ui.add_space(6.0);
                                        ui.horizontal(|ui| {
                                            for (sc, label) in [
                                                (0.90_f32, "%90 Kompakt"),
                                                (1.00_f32, "%100 Normal"),
                                                (1.10_f32, "%110 Büyük"),
                                                (1.20_f32, "%120 Geniş"),
                                            ] {
                                                let active =
                                                    (self.profile.ui_scale - sc).abs() < 0.03;
                                                if ui.selectable_label(active, label).clicked() {
                                                    self.profile.ui_scale = sc;
                                                    self.profile.save();
                                                }
                                            }
                                        });

                                        ui.add_space(12.0);
                                        if ui
                                            .checkbox(
                                                &mut self.profile.compact_messages,
                                                "Kompakt sohbet mesaj görünümü",
                                            )
                                            .changed()
                                        {
                                            self.profile.save();
                                        }
                                    });
                            }

                            SettingsTab::ServerOverview => {
                                egui::Frame::NONE
                                    .fill(pal.sidebar)
                                    .corner_radius(CornerRadius::same(12))
                                    .inner_margin(Margin::same(16))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.label(
                                            RichText::new("SUNUCU KİMLİĞİ")
                                                .size(11.0)
                                                .strong()
                                                .color(TEXT_MUTED),
                                        );
                                        ui.add_space(6.0);
                                        ui.label("Sunucu Adı");
                                        ui.text_edit_singleline(&mut self.server_cfg_draft.name);

                                        ui.add_space(8.0);
                                        ui.label("Sunucu Açıklaması");
                                        ui.add(
                                            egui::TextEdit::multiline(
                                                &mut self.server_cfg_draft.description,
                                            )
                                            .desired_rows(2),
                                        );

                                        ui.add_space(10.0);
                                        ui.label("Sunucu İkon Rengi");
                                        ui.horizontal_wrapped(|ui| {
                                            for &c in PRESET_COLORS {
                                                let sel = self.server_cfg_draft.icon_color == c;
                                                let b = egui::Button::new("")
                                                    .fill(Color32::from_rgb(c[0], c[1], c[2]))
                                                    .stroke(if sel {
                                                        Stroke::new(2.0_f32, Color32::WHITE)
                                                    } else {
                                                        Stroke::NONE
                                                    })
                                                    .corner_radius(CornerRadius::same(8))
                                                    .min_size(Vec2::splat(26.0));
                                                if ui.add(b).clicked() {
                                                    self.server_cfg_draft.icon_color = c;
                                                }
                                            }
                                        });

                                        ui.add_space(12.0);
                                        ui.separator();
                                        ui.add_space(8.0);

                                        ui.checkbox(
                                            &mut self.server_cfg_draft.welcome_messages,
                                            "Yeni katılan üyeler için otomatik hoş geldin mesajı gönder",
                                        );

                                        ui.add_space(8.0);
                                        ui.horizontal(|ui| {
                                            ui.label("AFK Zaman Aşımı (dakika):");
                                            ui.add(egui::Slider::new(
                                                &mut self.server_cfg_draft.afk_timeout_mins,
                                                1..=60,
                                            ));
                                        });

                                        ui.add_space(14.0);
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("Sunucu Ayarlarını Kaydet")
                                                        .strong()
                                                        .color(Color32::WHITE),
                                                )
                                                .fill(ACCENT_GREEN)
                                                .min_size(Vec2::new(190.0, 36.0)),
                                            )
                                            .clicked()
                                        {
                                            self.net.send(ClientPacket::UpdateServerConfig {
                                                config: self.server_cfg_draft.clone(),
                                            });
                                            self.show_toast("Sunucu ayarları kaydedildi!");
                                        }
                                    });
                            }

                            SettingsTab::ServerChannels => {
                                // Create New Channel Box
                                egui::Frame::NONE
                                    .fill(pal.sidebar)
                                    .corner_radius(CornerRadius::same(12))
                                    .inner_margin(Margin::same(14))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.label(
                                            RichText::new("YENİ KANAL OLUŞTUR")
                                                .size(11.0)
                                                .strong()
                                                .color(TEXT_MUTED),
                                        );
                                        ui.add_space(6.0);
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
                                        ui.horizontal(|ui| {
                                            ui.label("Kanal Adı:");
                                            ui.text_edit_singleline(&mut self.new_channel_name);
                                        });
                                        ui.horizontal(|ui| {
                                            ui.label("Konu / Açıklama:");
                                            ui.text_edit_singleline(&mut self.new_channel_topic);
                                        });
                                        if self.new_channel_kind == ChannelKind::Voice {
                                            ui.horizontal(|ui| {
                                                ui.label("Kişi Limiti (0 = Sınırsız):");
                                                ui.add(egui::Slider::new(
                                                    &mut self.new_channel_limit,
                                                    0..=50,
                                                ));
                                            });
                                        }
                                        ui.add_space(6.0);
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("+ Kanal Ekle")
                                                        .strong()
                                                        .color(Color32::WHITE),
                                                )
                                                .fill(ACCENT_BLURPLE),
                                            )
                                            .clicked()
                                            && !self.new_channel_name.trim().is_empty()
                                        {
                                            let name = std::mem::take(&mut self.new_channel_name);
                                            let topic = std::mem::take(&mut self.new_channel_topic);
                                            self.net.send(ClientPacket::CreateChannel {
                                                name,
                                                kind: self.new_channel_kind,
                                                topic,
                                                user_limit: self.new_channel_limit,
                                            });
                                            self.new_channel_limit = 0;
                                            self.show_toast("Yeni kanal oluşturuldu!");
                                        }
                                    });

                                ui.add_space(14.0);
                                ui.label(
                                    RichText::new("MEVCUT KANALLAR")
                                        .size(11.0)
                                        .strong()
                                        .color(TEXT_MUTED),
                                );
                                ui.add_space(6.0);

                                for ch in &snap.channels {
                                    egui::Frame::NONE
                                        .fill(pal.sidebar)
                                        .corner_radius(CornerRadius::same(10))
                                        .inner_margin(Margin::symmetric(12, 8))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            ui.horizontal(|ui| {
                                                let icon = if ch.kind == ChannelKind::Text {
                                                    "#"
                                                } else {
                                                    "🔊"
                                                };
                                                ui.label(
                                                    RichText::new(format!("{icon} {}", ch.name))
                                                        .strong()
                                                        .size(13.5),
                                                );
                                                if ch.kind == ChannelKind::Voice && ch.user_limit > 0
                                                {
                                                    ui.label(
                                                        RichText::new(format!(
                                                            "(Limit: {})",
                                                            ch.user_limit
                                                        ))
                                                        .size(11.5)
                                                        .color(TEXT_MUTED),
                                                    );
                                                }
                                                if !ch.topic.is_empty() {
                                                    ui.label(
                                                        RichText::new(format!("— {}", ch.topic))
                                                            .size(11.5)
                                                            .color(TEXT_MUTED),
                                                    );
                                                }
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(egui::Align::Center),
                                                    |ui| {
                                                        if ui
                                                            .add(
                                                                egui::Button::new(
                                                                    RichText::new("Sil")
                                                                        .size(11.5)
                                                                        .color(Color32::WHITE),
                                                                )
                                                                .fill(ACCENT_RED),
                                                            )
                                                            .clicked()
                                                        {
                                                            self.net.send(
                                                                ClientPacket::DeleteChannel {
                                                                    channel_id: ch.id,
                                                                },
                                                            );
                                                        }
                                                        if ui.small_button("Düzenle").clicked() {
                                                            self.editing_channel_id = Some(ch.id);
                                                            self.edit_ch_name = ch.name.clone();
                                                            self.edit_ch_topic = ch.topic.clone();
                                                            self.edit_ch_limit = ch.user_limit;
                                                        }
                                                        if ui.small_button("↓").clicked() {
                                                            self.net.send(
                                                                ClientPacket::MoveChannel {
                                                                    channel_id: ch.id,
                                                                    delta: 1,
                                                                },
                                                            );
                                                        }
                                                        if ui.small_button("↑").clicked() {
                                                            self.net.send(
                                                                ClientPacket::MoveChannel {
                                                                    channel_id: ch.id,
                                                                    delta: -1,
                                                                },
                                                            );
                                                        }
                                                    },
                                                );
                                            });

                                            if self.editing_channel_id == Some(ch.id) {
                                                ui.add_space(6.0);
                                                ui.separator();
                                                ui.horizontal(|ui| {
                                                    ui.label("Ad:");
                                                    ui.text_edit_singleline(&mut self.edit_ch_name);
                                                    ui.label("Konu:");
                                                    ui.text_edit_singleline(
                                                        &mut self.edit_ch_topic,
                                                    );
                                                });
                                                if ch.kind == ChannelKind::Voice {
                                                    ui.horizontal(|ui| {
                                                        ui.label("Limit:");
                                                        ui.add(egui::Slider::new(
                                                            &mut self.edit_ch_limit,
                                                            0..=50,
                                                        ));
                                                    });
                                                }
                                                ui.horizontal(|ui| {
                                                    if ui
                                                        .add(
                                                            egui::Button::new(
                                                                RichText::new("Kaydet")
                                                                    .color(Color32::WHITE),
                                                            )
                                                            .fill(ACCENT_GREEN),
                                                        )
                                                        .clicked()
                                                    {
                                                        self.net.send(
                                                            ClientPacket::UpdateChannel {
                                                                channel_id: ch.id,
                                                                name: self.edit_ch_name.clone(),
                                                                topic: self.edit_ch_topic.clone(),
                                                                user_limit: self.edit_ch_limit,
                                                            },
                                                        );
                                                        self.editing_channel_id = None;
                                                    }
                                                    if ui.button("İptal").clicked() {
                                                        self.editing_channel_id = None;
                                                    }
                                                });
                                            }
                                        });
                                    ui.add_space(6.0);
                                }
                            }

                            SettingsTab::ServerMembers => {
                                ui.horizontal(|ui| {
                                    ui.label("Üye Ara:");
                                    ui.text_edit_singleline(&mut self.member_search);
                                });
                                ui.add_space(10.0);
                                let q = self.member_search.trim().to_lowercase();
                                let filtered: Vec<UserInfo> = snap
                                    .users
                                    .iter()
                                    .filter(|u| {
                                        q.is_empty()
                                            || u.username.to_lowercase().contains(&q)
                                            || u.handle.to_lowercase().contains(&q)
                                    })
                                    .cloned()
                                    .collect();

                                for u in filtered {
                                    egui::Frame::NONE
                                        .fill(pal.sidebar)
                                        .corner_radius(CornerRadius::same(10))
                                        .inner_margin(Margin::symmetric(12, 8))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            ui.horizontal(|ui| {
                                                let key = format!("u-{}", u.id);
                                                self.draw_user_avatar(
                                                    ui,
                                                    ctx,
                                                    &key,
                                                    &u.username,
                                                    u.color,
                                                    u.avatar_b64.as_deref(),
                                                    34.0,
                                                    u.speaking,
                                                    Some((u.status, u.online)),
                                                    !u.online,
                                                    pal.sidebar,
                                                );
                                                ui.vertical(|ui| {
                                                    ui.horizontal(|ui| {
                                                        ui.label(
                                                            RichText::new(&u.username)
                                                                .strong()
                                                                .size(13.5),
                                                        );
                                                        if !u.role.is_empty() {
                                                            ui.label(
                                                                RichText::new(format!(
                                                                    "[{}]",
                                                                    u.role
                                                                ))
                                                                .size(11.0)
                                                                .color(ACCENT_BLURPLE),
                                                            );
                                                        }
                                                    });
                                                    ui.label(
                                                        RichText::new(format!(
                                                            "@{} · Sunucuya katılma: {}",
                                                            u.handle,
                                                            if u.server_joined_at.is_empty() {
                                                                "Bugün"
                                                            } else {
                                                                &u.server_joined_at
                                                            }
                                                        ))
                                                        .size(11.0)
                                                        .color(TEXT_MUTED),
                                                    );
                                                });
                                            });
                                        });
                                    ui.add_space(6.0);
                                }
                            }

                            SettingsTab::ServerConnection => {
                                egui::Frame::NONE
                                    .fill(pal.sidebar)
                                    .corner_radius(CornerRadius::same(12))
                                    .inner_margin(Margin::same(16))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.label(
                                            RichText::new("SUNUCUYA BAĞLAN (IP:PORT)")
                                                .size(11.0)
                                                .strong()
                                                .color(TEXT_MUTED),
                                        );
                                        ui.add_space(6.0);
                                        ui.horizontal(|ui| {
                                            ui.add_sized(
                                                Vec2::new(260.0, 34.0),
                                                egui::TextEdit::singleline(
                                                    &mut self.profile.server_host,
                                                ),
                                            );
                                            if ui
                                                .add(
                                                    egui::Button::new(
                                                        RichText::new("Bağlan")
                                                            .strong()
                                                            .color(Color32::WHITE),
                                                    )
                                                    .fill(ACCENT_BLURPLE)
                                                    .min_size(Vec2::new(90.0, 34.0)),
                                                )
                                                .clicked()
                                            {
                                                self.profile.save();
                                                self.connect_now();
                                            }
                                            if ui
                                                .add(
                                                    egui::Button::new("Yerel Sunucu Başlat")
                                                        .min_size(Vec2::new(145.0, 34.0)),
                                                )
                                                .clicked()
                                            {
                                                self.net.start_local_server(
                                                    self.server_cfg_draft.name.clone(),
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
                                        ui.label(
                                            RichText::new(format!(
                                                "Durum: {} {}",
                                                snap.status,
                                                snap.ping_ms
                                                    .map(|m| format!("({m} ms)"))
                                                    .unwrap_or_default()
                                            ))
                                            .size(12.5)
                                            .color(if snap.connected {
                                                ACCENT_GREEN
                                            } else {
                                                TEXT_MUTED
                                            }),
                                        );
                                    });
                            }
                        }
                    });
            });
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
        if (self.applied_scale - self.profile.ui_scale).abs() > 0.01 {
            ctx.set_pixels_per_point(self.profile.ui_scale);
            self.applied_scale = self.profile.ui_scale;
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

        let fast_repaint =
            self.voice.shared.running.load(Ordering::Relaxed) || self.avatars.has_animated();
        ctx.request_repaint_after(Duration::from_millis(if fast_repaint { 33 } else { 150 }));

        // FULL-WINDOW SETTINGS VIEW (fills entire window cleanly like Discord!)
        if self.show_settings {
            self.render_full_settings(ctx, &snap, pal);
            return;
        }

        let srv_col = snap.server_config.icon_color;

        // 1. Far-left Server Rail
        egui::SidePanel::left("server_rail")
            .exact_width(64.0)
            .resizable(false)
            .frame(egui::Frame::NONE.fill(pal.rail).inner_margin(Margin::symmetric(8, 12)))
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    let initials: String = snap
                        .server_config
                        .name
                        .split_whitespace()
                        .filter_map(|w| w.chars().next())
                        .take(2)
                        .collect();
                    let badge = if initials.is_empty() {
                        "RC".to_string()
                    } else {
                        initials.to_uppercase()
                    };
                    let logo_btn = egui::Button::new(
                        RichText::new(badge).strong().size(16.0).color(Color32::WHITE),
                    )
                    .fill(Color32::from_rgb(srv_col[0], srv_col[1], srv_col[2]))
                    .corner_radius(CornerRadius::same(16))
                    .min_size(Vec2::splat(44.0));
                    if ui
                        .add(logo_btn)
                        .on_hover_text("Sunucu Ayarları")
                        .clicked()
                    {
                        self.open_settings(SettingsTab::ServerOverview, &snap);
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
                        self.show_new_channel_modal = true;
                    }

                    ui.add_space(8.0);
                    if ui
                        .add(
                            egui::Button::new(RichText::new("⚙").size(18.0).color(TEXT_PRIMARY))
                                .fill(pal.sidebar)
                                .corner_radius(CornerRadius::same(22))
                                .min_size(Vec2::splat(42.0)),
                        )
                        .on_hover_text("Ayarlar")
                        .clicked()
                    {
                        self.open_settings(SettingsTab::MyAccount, &snap);
                    }
                });
            });

        // 2. Left Channels & Voice Sidebar
        egui::SidePanel::left("channels_sidebar")
            .exact_width(248.0)
            .resizable(false)
            .frame(egui::Frame::NONE.fill(pal.sidebar))
            .show(ctx, |ui| {
                egui::Frame::NONE
                    .fill(pal.sidebar)
                    .inner_margin(Margin::symmetric(14, 12))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let hdr = ui.add(
                                egui::Label::new(
                                    RichText::new(&snap.server_config.name)
                                        .strong()
                                        .size(15.0)
                                        .color(TEXT_PRIMARY),
                                )
                                .sense(egui::Sense::click()),
                            );
                            if hdr.on_hover_text("Sunucu Ayarları").clicked() {
                                self.open_settings(SettingsTab::ServerOverview, &snap);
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
                                    self.open_settings(SettingsTab::ServerOverview, &snap);
                                }
                            });
                        });
                        if !snap.server_config.description.is_empty() {
                            let short_d: String =
                                snap.server_config.description.chars().take(34).collect();
                            ui.label(RichText::new(short_d).size(10.5).color(TEXT_MUTED));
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
                                                RichText::new("Ses Bağlandı · 48kHz")
                                                    .strong()
                                                    .size(11.5)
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
                                        Some((my_st, snap.connected)),
                                        false,
                                        pal.user_bar,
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
                                            RichText::new(presence_label(
                                                self.profile.status,
                                                snap.connected,
                                            ))
                                            .size(10.0)
                                            .color(presence_color(
                                                self.profile.status,
                                                snap.connected,
                                            )),
                                        );
                                        r
                                    });
                                    if name_col.inner.on_hover_text("Profili aç").clicked() {
                                        self.open_settings(SettingsTab::MyAccount, &snap);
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
                                                .on_hover_text("Ayarlar")
                                                .clicked()
                                            {
                                                self.open_settings(SettingsTab::VoiceAndVideo, &snap);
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

                // Channels List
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
                                                self.show_new_channel_modal = true;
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
                                                self.show_new_channel_modal = true;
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
                                    let voice_users: Vec<UserInfo> = snap
                                        .users
                                        .iter()
                                        .filter(|u| u.voice_channel_id == Some(ch.id))
                                        .cloned()
                                        .collect();
                                    let title = if ch.user_limit > 0 {
                                        format!(
                                            "🔊  {}  ({}/{})",
                                            ch.name,
                                            voice_users.len(),
                                            ch.user_limit
                                        )
                                    } else {
                                        format!("🔊  {}", ch.name)
                                    };
                                    let btn = egui::Button::new(
                                        RichText::new(title)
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
                                                false,
                                                pal.sidebar,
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

        // 3. Right Members Roster — Discord-style ONLINE & OFFLINE sections!
        egui::SidePanel::right("members_panel")
            .exact_width(225.0)
            .resizable(false)
            .frame(egui::Frame::NONE.fill(pal.sidebar).inner_margin(Margin::symmetric(12, 12)))
            .show(ctx, |ui| {
                let online_users: Vec<UserInfo> =
                    snap.users.iter().filter(|u| u.online).cloned().collect();
                let offline_users: Vec<UserInfo> =
                    snap.users.iter().filter(|u| !u.online).cloned().collect();

                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(format!("ÇEVRİMİÇİ — {}", online_users.len()))
                                .size(11.0)
                                .strong()
                                .color(TEXT_MUTED),
                        );
                        ui.add_space(6.0);
                        for u in online_users {
                            let row = ui.horizontal(|ui| {
                                let key = format!("u-{}", u.id);
                                self.draw_user_avatar(
                                    ui,
                                    ctx,
                                    &key,
                                    &u.username,
                                    u.color,
                                    u.avatar_b64.as_deref(),
                                    32.0,
                                    u.speaking,
                                    Some((u.status, true)),
                                    false,
                                    pal.sidebar,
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
                                    } else if !u.custom_status.is_empty() {
                                        let st_txt: String =
                                            u.custom_status.chars().take(24).collect();
                                        ui.label(RichText::new(st_txt).size(10.5).color(TEXT_MUTED));
                                    }
                                    nm
                                })
                                .inner
                            });
                            if row.inner.clicked() {
                                self.inspecting_user_id = Some(u.id);
                            }
                            ui.add_space(6.0);
                        }

                        if !offline_users.is_empty() {
                            ui.add_space(12.0);
                            ui.label(
                                RichText::new(format!("ÇEVRİMDIŞI — {}", offline_users.len()))
                                    .size(11.0)
                                    .strong()
                                    .color(TEXT_MUTED),
                            );
                            ui.add_space(6.0);
                            for u in offline_users {
                                let row = ui.horizontal(|ui| {
                                    let key = format!("u-{}", u.id);
                                    self.draw_user_avatar(
                                        ui,
                                        ctx,
                                        &key,
                                        &u.username,
                                        u.color,
                                        u.avatar_b64.as_deref(),
                                        32.0,
                                        false,
                                        Some((PresenceStatus::Invisible, false)),
                                        true,
                                        pal.sidebar,
                                    );
                                    ui.vertical(|ui| {
                                        let nm = ui.add(
                                            egui::Label::new(
                                                RichText::new(&u.username)
                                                    .size(13.0)
                                                    .color(TEXT_MUTED),
                                            )
                                            .sense(egui::Sense::click()),
                                        );
                                        ui.label(
                                            RichText::new("Çevrimdışı")
                                                .size(10.0)
                                                .color(ACCENT_GRAY),
                                        );
                                        nm
                                    })
                                    .inner
                                });
                                if row.inner.clicked() {
                                    self.inspecting_user_id = Some(u.id);
                                }
                                ui.add_space(6.0);
                            }
                        }
                    });
            });

        // 4. Center Chat Area
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(pal.chat))
            .show(ctx, |ui| {
                let active_ch = snap
                    .channels
                    .iter()
                    .find(|c| c.id == self.active_text_channel)
                    .cloned();
                let active_ch_name = active_ch
                    .as_ref()
                    .map(|c| c.name.clone())
                    .unwrap_or_else(|| "genel".to_string());
                let active_ch_topic = active_ch
                    .as_ref()
                    .map(|c| c.topic.clone())
                    .unwrap_or_default();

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
                            if !active_ch_topic.is_empty() {
                                ui.separator();
                                ui.label(
                                    RichText::new(&active_ch_topic)
                                        .size(12.0)
                                        .color(TEXT_MUTED),
                                );
                            }
                            if let Some((ref msg, when)) = self.toast {
                                if when.elapsed() < Duration::from_secs(3) {
                                    ui.add_space(10.0);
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
                                    .hint_text(format!(
                                        "#{active_ch_name} kanalına mesaj gönder..."
                                    ))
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
                                    if self.profile.compact_messages {
                                        ui.horizontal_wrapped(|ui| {
                                            ui.label(
                                                RichText::new(&m.timestamp)
                                                    .size(10.5)
                                                    .color(TEXT_MUTED),
                                            );
                                            ui.label(
                                                RichText::new(format!("{}:", m.author_name))
                                                    .strong()
                                                    .size(13.0)
                                                    .color(Color32::from_rgb(
                                                        m.author_color[0].saturating_add(40),
                                                        m.author_color[1].saturating_add(40),
                                                        m.author_color[2].saturating_add(40),
                                                    )),
                                            );
                                            ui.label(
                                                RichText::new(&m.text)
                                                    .size(13.0)
                                                    .color(TEXT_PRIMARY),
                                            );
                                        });
                                        ui.add_space(4.0);
                                    } else {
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
                                                false,
                                                pal.chat,
                                            );
                                            ui.add_space(6.0);
                                            ui.vertical(|ui| {
                                                ui.horizontal(|ui| {
                                                    let author_click = ui.add(
                                                        egui::Label::new(
                                                            RichText::new(&m.author_name)
                                                                .strong()
                                                                .size(13.5)
                                                                .color(Color32::from_rgb(
                                                                    m.author_color[0]
                                                                        .saturating_add(40),
                                                                    m.author_color[1]
                                                                        .saturating_add(40),
                                                                    m.author_color[2]
                                                                        .saturating_add(40),
                                                                )),
                                                        )
                                                        .sense(egui::Sense::click()),
                                                    );
                                                    if m.author_id > 0 && author_click.clicked() {
                                                        self.inspecting_user_id = Some(m.author_id);
                                                    }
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
                                }
                            });
                    });
            });

        // 5. Rich Discord Member Profile Popover Window
        if let Some(uid) = self.inspecting_user_id {
            if let Some(u) = snap.users.iter().find(|u| u.id == uid).cloned() {
                let mut open = true;
                egui::Window::new(format!("Profil — {}", u.username))
                    .open(&mut open)
                    .collapsible(false)
                    .resizable(false)
                    .default_width(340.0)
                    .frame(egui::Frame::NONE.fill(Color32::TRANSPARENT))
                    .show(ctx, |ui| {
                        let key = if u.id == snap.my_user_id {
                            "me".to_string()
                        } else {
                            format!("u-{}", u.id)
                        };
                        self.render_discord_profile_card(
                            ui,
                            ctx,
                            &u,
                            &key,
                            u.id == snap.my_user_id,
                            pal,
                        );
                    });
                if !open {
                    self.inspecting_user_id = None;
                }
            } else {
                self.inspecting_user_id = None;
            }
        }

        // 6. Quick New Channel Modal
        if self.show_new_channel_modal {
            let mut open = true;
            egui::Window::new("Yeni Kanal Oluştur")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .default_width(320.0)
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
                    ui.label("Kanal Adı");
                    ui.text_edit_singleline(&mut self.new_channel_name);
                    ui.add_space(4.0);
                    ui.label("Konu / Açıklama (isteğe bağlı)");
                    ui.text_edit_singleline(&mut self.new_channel_topic);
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
                        let topic = std::mem::take(&mut self.new_channel_topic);
                        self.net.send(ClientPacket::CreateChannel {
                            name,
                            kind: self.new_channel_kind,
                            topic,
                            user_limit: 0,
                        });
                        self.show_new_channel_modal = false;
                    }
                });
            if !open {
                self.show_new_channel_modal = false;
            }
        }
    }
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Rust Communication")
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([860.0, 560.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Rust Communication",
        options,
        Box::new(|cc| Ok(Box::new(RustCommApp::new(cc)))),
    )
}
