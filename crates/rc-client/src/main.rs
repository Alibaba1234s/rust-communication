#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod net;
mod voice;

use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Stroke, Vec2};
use net::{NetClient, SharedNetState};
use rc_proto::{ChannelKind, ClientPacket, DEFAULT_TCP_PORT};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use voice::VoiceEngine;

const BG_SERVER_RAIL: Color32 = Color32::from_rgb(18, 19, 22);
const BG_SIDEBAR: Color32 = Color32::from_rgb(27, 29, 34);
const BG_CHAT: Color32 = Color32::from_rgb(35, 37, 43);
const BG_USER_BAR: Color32 = Color32::from_rgb(22, 24, 28);
const BG_INPUT: Color32 = Color32::from_rgb(45, 48, 56);
const ACCENT_BLURPLE: Color32 = Color32::from_rgb(88, 101, 242);
const ACCENT_GREEN: Color32 = Color32::from_rgb(35, 165, 90);
const ACCENT_RED: Color32 = Color32::from_rgb(218, 55, 60);
const TEXT_PRIMARY: Color32 = Color32::from_rgb(242, 243, 245);
const TEXT_MUTED: Color32 = Color32::from_rgb(148, 155, 164);

struct RustCommApp {
    net: NetClient,
    voice: VoiceEngine,
    username: String,
    user_color: [u8; 3],
    server_host: String,
    active_text_channel: u32,
    active_voice_channel: Option<u32>,
    chat_draft: String,
    show_settings: bool,
    show_new_channel: bool,
    new_channel_name: String,
    new_channel_kind: ChannelKind,
    selected_volume_user: Option<u32>,
    last_voice_sync: (bool, bool, bool),
    auto_connect_pending: Option<Instant>,
}

impl RustCommApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        configure_style(&cc.egui_ctx);
        let net = NetClient::new();
        net.start_local_server("Rust Communication".to_string());

        let default_user = std::env::var("USERNAME").unwrap_or_else(|_| "Kullanıcı".to_string());
        Self {
            net,
            voice: VoiceEngine::new(),
            username: default_user,
            user_color: [88, 101, 242],
            server_host: format!("127.0.0.1:{DEFAULT_TCP_PORT}"),
            active_text_channel: 1,
            active_voice_channel: None,
            chat_draft: String::new(),
            show_settings: false,
            show_new_channel: false,
            new_channel_name: String::new(),
            new_channel_kind: ChannelKind::Text,
            selected_volume_user: None,
            last_voice_sync: (false, false, false),
            auto_connect_pending: Some(Instant::now() + Duration::from_millis(220)),
        }
    }

    fn host_only(&self) -> String {
        self.server_host
            .split(':')
            .next()
            .unwrap_or("127.0.0.1")
            .trim()
            .to_string()
    }

    fn join_voice(&mut self, channel_id: u32, snap: &SharedNetState) {
        if !snap.connected || snap.my_user_id == 0 {
            return;
        }
        self.active_voice_channel = Some(channel_id);
        self.net.send(ClientPacket::JoinVoice { channel_id });
        let udp_target = format!("{}:{}", self.host_only(), snap.udp_port);
        self.voice.start(udp_target, snap.my_user_id, channel_id);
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
}

fn configure_style(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.window_fill = BG_SIDEBAR;
    visuals.panel_fill = BG_CHAT;
    visuals.extreme_bg_color = BG_INPUT;
    visuals.selection.bg_fill = ACCENT_BLURPLE;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
    visuals.widgets.inactive.bg_fill = BG_INPUT;
    visuals.widgets.inactive.corner_radius = CornerRadius::same(8);
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(56, 60, 70);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(8);
    visuals.widgets.active.bg_fill = ACCENT_BLURPLE;
    visuals.widgets.active.corner_radius = CornerRadius::same(8);
    ctx.set_visuals(visuals);
}

fn draw_avatar(ui: &mut egui::Ui, name: &str, color: [u8; 3], size: f32, speaking: bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
    let painter = ui.painter();
    let center = rect.center();
    let radius = size * 0.5;
    if speaking {
        painter.circle_stroke(center, radius + 2.0, Stroke::new(2.2, ACCENT_GREEN));
    }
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
        egui::FontId::proportional(size * 0.48),
        Color32::WHITE,
    );
}

impl eframe::App for RustCommApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Trigger initial auto-connect once local server is up
        if let Some(when) = self.auto_connect_pending {
            if Instant::now() >= when {
                self.auto_connect_pending = None;
                self.net
                    .connect(self.server_host.clone(), self.username.clone(), self.user_color);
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

        // Keep live VU meter & speaking rings smooth without wasting CPU
        ctx.request_repaint_after(Duration::from_millis(if self.active_voice_channel.is_some() {
            33
        } else {
            150
        }));

        // 1. Far-left Server Rail
        egui::SidePanel::left("server_rail")
            .exact_width(64.0)
            .resizable(false)
            .frame(egui::Frame::NONE.fill(BG_SERVER_RAIL).inner_margin(Margin::symmetric(8, 12)))
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    let logo_btn = egui::Button::new(
                        RichText::new("RC").strong().size(17.0).color(Color32::WHITE),
                    )
                    .fill(ACCENT_BLURPLE)
                    .corner_radius(CornerRadius::same(16))
                    .min_size(Vec2::splat(44.0));
                    if ui.add(logo_btn).on_hover_text("Rust Communication").clicked() {
                        self.show_settings = !self.show_settings;
                    }

                    ui.add_space(10.0);
                    let dot_color = if snap.connected {
                        ACCENT_GREEN
                    } else if snap.connecting {
                        Color32::from_rgb(240, 178, 50)
                    } else {
                        ACCENT_RED
                    };
                    let (dot_rect, _) = ui.allocate_exact_size(Vec2::splat(12.0), egui::Sense::hover());
                    ui.painter().circle_filled(dot_rect.center(), 5.0, dot_color);
                    if let Some(ms) = snap.ping_ms {
                        ui.label(RichText::new(format!("{ms}ms")).size(10.0).color(TEXT_MUTED));
                    }

                    ui.add_space(12.0);
                    if ui
                        .add(
                            egui::Button::new(RichText::new("+").size(20.0).color(ACCENT_GREEN))
                                .fill(BG_SIDEBAR)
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
                                .fill(BG_SIDEBAR)
                                .corner_radius(CornerRadius::same(22))
                                .min_size(Vec2::splat(42.0)),
                        )
                        .on_hover_text("Ses & Sunucu Ayarları")
                        .clicked()
                    {
                        self.show_settings = !self.show_settings;
                    }
                });
            });

        // 2. Left Channels & Voice Sidebar
        egui::SidePanel::left("channels_sidebar")
            .exact_width(242.0)
            .resizable(false)
            .frame(egui::Frame::NONE.fill(BG_SIDEBAR))
            .show(ctx, |ui| {
                // Server header
                egui::Frame::NONE
                    .fill(BG_SIDEBAR)
                    .inner_margin(Margin::symmetric(14, 12))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(&snap.server_name)
                                    .strong()
                                    .size(15.0)
                                    .color(TEXT_PRIMARY),
                            );
                        });
                        ui.label(RichText::new(&snap.status).size(11.0).color(TEXT_MUTED));
                    });
                ui.separator();

                // Bottom Voice Connected + User Bar
                egui::TopBottomPanel::bottom("user_controls_bottom")
                    .frame(egui::Frame::NONE.fill(BG_USER_BAR))
                    .show_inside(ui, |ui| {
                        // Active Voice Connection Strip
                        if let Some(vc_id) = self.active_voice_channel {
                            let ch_name = snap
                                .channels
                                .iter()
                                .find(|c| c.id == vc_id)
                                .map(|c| c.name.as_str())
                                .unwrap_or("Ses Odası");
                            let v_status = self
                                .voice
                                .shared
                                .status_msg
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
                                            ui.label(
                                                RichText::new(v_status)
                                                    .size(10.0)
                                                    .color(TEXT_MUTED),
                                            );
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
                                    // Live mic level bar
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
                                    let fill_w = bar_rect.width() * lvl;
                                    let fill_rect = egui::Rect::from_min_size(
                                        bar_rect.min,
                                        Vec2::new(fill_w, bar_rect.height()),
                                    );
                                    ui.painter().rect_filled(
                                        fill_rect,
                                        CornerRadius::same(2),
                                        ACCENT_GREEN,
                                    );
                                });
                        }

                        // User Bar (Avatar + Name + Mute / Deafen / Settings)
                        egui::Frame::NONE
                            .fill(BG_USER_BAR)
                            .inner_margin(Margin::symmetric(10, 8))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    let speaking =
                                        self.voice.shared.speaking.load(Ordering::Relaxed);
                                    draw_avatar(ui, &self.username, self.user_color, 30.0, speaking);
                                    ui.vertical(|ui| {
                                        ui.label(
                                            RichText::new(&self.username)
                                                .strong()
                                                .size(12.5)
                                                .color(TEXT_PRIMARY),
                                        );
                                        ui.label(
                                            RichText::new(if snap.connected {
                                                "Çevrimiçi"
                                            } else {
                                                "Çevrimdışı"
                                            })
                                            .size(10.5)
                                            .color(if snap.connected {
                                                ACCENT_GREEN
                                            } else {
                                                TEXT_MUTED
                                            }),
                                        );
                                    });
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            let muted =
                                                self.voice.shared.muted.load(Ordering::Relaxed);
                                            let deaf =
                                                self.voice.shared.deafened.load(Ordering::Relaxed);
                                            if ui
                                                .add(
                                                    egui::Button::new(
                                                        RichText::new(if deaf { "🔇" } else { "🎧" })
                                                            .size(14.0),
                                                    )
                                                    .fill(if deaf { ACCENT_RED } else { BG_INPUT })
                                                    .min_size(Vec2::splat(28.0)),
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
                                            if ui
                                                .add(
                                                    egui::Button::new(
                                                        RichText::new(if muted { "🚫" } else { "🎤" })
                                                            .size(14.0),
                                                    )
                                                    .fill(if muted { ACCENT_RED } else { BG_INPUT })
                                                    .min_size(Vec2::splat(28.0)),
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
                                ui.label(
                                    RichText::new("METİN KANALLARI")
                                        .size(11.0)
                                        .strong()
                                        .color(TEXT_MUTED),
                                );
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
                                ui.label(
                                    RichText::new("SES KANALLARI")
                                        .size(11.0)
                                        .strong()
                                        .color(TEXT_MUTED),
                                );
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

                                    // Users currently inside this voice channel
                                    for u in snap
                                        .users
                                        .iter()
                                        .filter(|u| u.voice_channel_id == Some(ch.id))
                                    {
                                        ui.horizontal(|ui| {
                                            ui.add_space(18.0);
                                            draw_avatar(
                                                ui,
                                                &u.username,
                                                u.color,
                                                22.0,
                                                u.speaking,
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
                                                            .suffix("%")
                                                            .show_value(true),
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
            .exact_width(200.0)
            .resizable(false)
            .frame(egui::Frame::NONE.fill(BG_SIDEBAR).inner_margin(Margin::symmetric(12, 12)))
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(format!("ÇEVRİMİÇİ — {}", snap.users.len()))
                        .size(11.0)
                        .strong()
                        .color(TEXT_MUTED),
                );
                ui.add_space(8.0);
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for u in &snap.users {
                        ui.horizontal(|ui| {
                            draw_avatar(ui, &u.username, u.color, 28.0, u.speaking);
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new(&u.username)
                                        .size(13.0)
                                        .color(TEXT_PRIMARY),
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
                                }
                            });
                        });
                        ui.add_space(6.0);
                    }
                });
            });

        // 4. Center Chat Area
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(BG_CHAT))
            .show(ctx, |ui| {
                let active_ch_name = snap
                    .channels
                    .iter()
                    .find(|c| c.id == self.active_text_channel)
                    .map(|c| c.name.clone())
                    .unwrap_or_else(|| "genel".to_string());

                // Top channel header bar
                egui::TopBottomPanel::top("chat_header")
                    .frame(egui::Frame::NONE.fill(BG_CHAT).inner_margin(Margin::symmetric(16, 12)))
                    .show_inside(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!("#  {active_ch_name}"))
                                    .strong()
                                    .size(15.5)
                                    .color(TEXT_PRIMARY),
                            );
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
                                        self.net.connect(
                                            self.server_host.clone(),
                                            self.username.clone(),
                                            self.user_color,
                                        );
                                    }
                                }
                            });
                        });
                    });

                // Bottom chat input bar
                egui::TopBottomPanel::bottom("chat_input_bar")
                    .frame(egui::Frame::NONE.fill(BG_CHAT).inner_margin(Margin::symmetric(16, 12)))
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

                // Scrollable messages list
                egui::ScrollArea::vertical()
                    .stick_to_bottom(true)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        egui::Frame::NONE
                            .inner_margin(Margin::symmetric(16, 12))
                            .show(ui, |ui| {
                                for m in snap
                                    .messages
                                    .iter()
                                    .filter(|m| m.channel_id == self.active_text_channel)
                                {
                                    ui.horizontal_top(|ui| {
                                        draw_avatar(ui, &m.author_name, m.author_color, 34.0, false);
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

        // Settings Modal Window
        if self.show_settings {
            let mut open = true;
            egui::Window::new("Ses & Sunucu Ayarları")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .default_width(380.0)
                .show(ctx, |ui| {
                    ui.label(RichText::new("BAĞLANTI").strong().size(11.0).color(TEXT_MUTED));
                    ui.horizontal(|ui| {
                        ui.label("Kullanıcı Adı:");
                        ui.text_edit_singleline(&mut self.username);
                    });
                    ui.horizontal(|ui| {
                        ui.label("Sunucu (IP:Port):");
                        ui.text_edit_singleline(&mut self.server_host);
                    });
                    ui.horizontal(|ui| {
                        if ui
                            .add(
                                egui::Button::new(RichText::new("Bağlan").color(Color32::WHITE))
                                    .fill(ACCENT_BLURPLE),
                            )
                            .clicked()
                        {
                            self.net.connect(
                                self.server_host.clone(),
                                self.username.clone(),
                                self.user_color,
                            );
                        }
                        if ui.button("Yerel Sunucu Başlat").clicked() {
                            self.net.start_local_server("Rust Communication".to_string());
                        }
                    });

                    ui.separator();
                    ui.label(RichText::new("SES (WASAPI 24kHz)").strong().size(11.0).color(TEXT_MUTED));

                    let mut in_gain = self.voice.shared.input_gain() * 100.0;
                    if ui
                        .add(egui::Slider::new(&mut in_gain, 0.0..=250.0).text("Mikrofon Kazancı %"))
                        .changed()
                    {
                        self.voice.shared.set_input_gain(in_gain / 100.0);
                    }

                    let mut out_gain = self.voice.shared.output_gain() * 100.0;
                    if ui
                        .add(egui::Slider::new(&mut out_gain, 0.0..=200.0).text("Çıkış Sesi %"))
                        .changed()
                    {
                        self.voice.shared.set_output_gain(out_gain / 100.0);
                    }

                    let mut vad = self.voice.shared.vad_threshold() * 1000.0;
                    if ui
                        .add(egui::Slider::new(&mut vad, 2.0..=150.0).text("Gürültü Eşiği (VAD)"))
                        .changed()
                    {
                        self.voice.shared.set_vad_threshold(vad / 1000.0);
                    }

                    let mut loopback = self.voice.shared.loopback.load(Ordering::Relaxed);
                    if ui
                        .checkbox(&mut loopback, "Mikrofon Testi (Kendini Dinle)")
                        .changed()
                    {
                        self.voice.shared.loopback.store(loopback, Ordering::Relaxed);
                    }
                });
            if !open {
                self.show_settings = false;
            }
        }

        // New Channel Dialog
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
            .with_inner_size([1120.0, 720.0])
            .with_min_inner_size([780.0, 520.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Rust Communication",
        options,
        Box::new(|cc| Ok(Box::new(RustCommApp::new(cc)))),
    )
}
