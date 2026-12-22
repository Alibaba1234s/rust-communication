//! Avatar loader & animated GIF / JPG / PNG texture cache for egui.

use base64::Engine;
use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
use image::codecs::gif::GifDecoder;
use image::imageops::FilterType;
use image::AnimationDecoder;
use std::collections::HashMap;
use std::io::Cursor;
use std::path::Path;
use std::time::Instant;

const AVATAR_PX: u32 = 96;
const MAX_GIF_FRAMES: usize = 24;
const MAX_RAW_GIF_BYTES: usize = 280_000;

pub struct CachedAvatar {
    pub hash: u64,
    pub frames: Vec<(TextureHandle, u64)>, // (texture, delay_ms)
    pub started_at: Instant,
}

impl CachedAvatar {
    pub fn current_texture(&self) -> Option<&TextureHandle> {
        if self.frames.is_empty() {
            return None;
        }
        if self.frames.len() == 1 {
            return Some(&self.frames[0].0);
        }
        let total_ms: u64 = self.frames.iter().map(|(_, d)| (*d).max(40)).sum();
        if total_ms == 0 {
            return Some(&self.frames[0].0);
        }
        let mut pos = (self.started_at.elapsed().as_millis() as u64) % total_ms;
        for (tex, delay) in &self.frames {
            let d = (*delay).max(40);
            if pos < d {
                return Some(tex);
            }
            pos -= d;
        }
        Some(&self.frames[0].0)
    }
}

pub struct AvatarCache {
    entries: HashMap<String, CachedAvatar>,
}

impl AvatarCache {
    pub fn new() -> Self {
        Self {
            entries: HashMap::new(),
        }
    }

    pub fn get_or_decode(
        &mut self,
        ctx: &egui::Context,
        key: &str,
        b64: &str,
    ) -> Option<&TextureHandle> {
        let h = quick_hash(b64.as_bytes());
        let needs_decode = self
            .entries
            .get(key)
            .map(|e| e.hash != h)
            .unwrap_or(true);

        if needs_decode {
            let raw = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
            let frames = decode_image_frames(ctx, key, &raw)?;
            self.entries.insert(
                key.to_string(),
                CachedAvatar {
                    hash: h,
                    frames,
                    started_at: Instant::now(),
                },
            );
        }

        self.entries.get(key).and_then(|e| e.current_texture())
    }

    pub fn has_animated(&self) -> bool {
        self.entries.values().any(|e| e.frames.len() > 1)
    }
}

fn quick_hash(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn decode_image_frames(
    ctx: &egui::Context,
    key: &str,
    raw: &[u8],
) -> Option<Vec<(TextureHandle, u64)>> {
    // Try animated GIF first if header is GIF87a/GIF89a
    if raw.len() >= 6 && (&raw[..6] == b"GIF89a" || &raw[..6] == b"GIF87a") {
        if let Ok(decoder) = GifDecoder::new(Cursor::new(raw)) {
            if let Ok(frames) = decoder.into_frames().collect_frames() {
                let mut out = Vec::new();
                for (idx, frame) in frames.into_iter().take(MAX_GIF_FRAMES).enumerate() {
                    let (num, den) = frame.delay().numer_denom_ms();
                    let delay_ms = if den == 0 { 80 } else { (num / den).max(40) as u64 };
                    let rgba = frame.into_buffer();
                    let resized = image::imageops::resize(
                        &rgba,
                        AVATAR_PX,
                        AVATAR_PX,
                        FilterType::Triangle,
                    );
                    let ci = ColorImage::from_rgba_unmultiplied(
                        [AVATAR_PX as usize, AVATAR_PX as usize],
                        resized.as_raw(),
                    );
                    let tex = ctx.load_texture(
                        format!("av-{key}-{idx}"),
                        ci,
                        TextureOptions::LINEAR,
                    );
                    out.push((tex, delay_ms));
                }
                if !out.is_empty() {
                    return Some(out);
                }
            }
        }
    }

    // Static PNG / JPEG / WebP
    let img = image::load_from_memory(raw).ok()?;
    let square = img.resize_to_fill(AVATAR_PX, AVATAR_PX, FilterType::Triangle);
    let rgba = square.to_rgba8();
    let ci = ColorImage::from_rgba_unmultiplied(
        [AVATAR_PX as usize, AVATAR_PX as usize],
        rgba.as_raw(),
    );
    let tex = ctx.load_texture(format!("av-{key}-0"), ci, TextureOptions::LINEAR);
    Some(vec![(tex, 1000)])
}

/// Loads an avatar file (JPG / PNG / GIF / WebP) from disk and encodes it as
/// compact base64 suitable for local storage and live sync to other peers.
pub fn load_avatar_file_to_b64(path: &Path) -> Result<String, String> {
    let raw = std::fs::read(path).map_err(|e| format!("Dosya okunamadı: {e}"))?;
    let is_gif = raw.len() >= 6 && (&raw[..6] == b"GIF89a" || &raw[..6] == b"GIF87a");

    if is_gif && raw.len() <= MAX_RAW_GIF_BYTES {
        return Ok(base64::engine::general_purpose::STANDARD.encode(&raw));
    }

    // Resize static images (or oversized GIF first frame) to crisp 96x96 PNG
    let img = image::load_from_memory(&raw)
        .map_err(|e| format!("Geçersiz görsel formatı (JPG/PNG/GIF/WebP olmalı): {e}"))?;
    let square = img.resize_to_fill(AVATAR_PX, AVATAR_PX, FilterType::Lanczos3);
    let mut out = Cursor::new(Vec::new());
    square
        .write_to(&mut out, image::ImageFormat::Png)
        .map_err(|e| format!("Görsel işlenemedi: {e}"))?;
    Ok(base64::engine::general_purpose::STANDARD.encode(out.into_inner()))
}
