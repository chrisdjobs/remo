//! Poka: encrypted stream URLs from the vidrock.net API.

use std::collections::BTreeMap;

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::Deserialize;

use super::detail::MediaType;
use super::language_code;
use crate::jkanime::{JkClient, JkError, Result};

pub const API_BASE: &str = "https://vidrock.net/api";
/// Static key used by the site's frontend for the AES-256-GCM payloads.
pub const KEY_HEX: &str = "7f3e9c2a8b5d1f4e6a9c3b7d2e5f8a1c4b6d9e2f5a8c1b4d7e9f2a5c8b1d4e7f";

const ALLOWED_DOMAINS: [&str; 2] = ["hscow.com", "fcxmb.com"];
const COMMON_HEIGHTS: [u32; 11] = [144, 240, 360, 480, 540, 576, 720, 1080, 1440, 2160, 4320];

/// One decrypted Poka track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PokaTrack {
    pub lang: String,
    pub label: String,
    pub height: u32,
    pub url: String,
}

pub fn api_url(
    media_type: MediaType,
    tmdb_id: u64,
    season: Option<u32>,
    episode: Option<u32>,
) -> String {
    match media_type {
        MediaType::Movie => format!("{API_BASE}/movie/{tmdb_id}"),
        MediaType::Tv => match (season, episode) {
            (Some(season), Some(episode)) => format!("{API_BASE}/tv/{tmdb_id}/{season}/{episode}"),
            _ => format!("{API_BASE}/tv/{tmdb_id}"),
        },
    }
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn decode_key(hex: &str) -> Option<[u8; 32]> {
    let bytes = hex.as_bytes();
    if bytes.len() != 64 {
        return None;
    }
    let mut key = [0u8; 32];
    for (index, pair) in bytes.chunks_exact(2).enumerate() {
        key[index] = (hex_digit(pair[0])? << 4) | hex_digit(pair[1])?;
    }
    Some(key)
}

/// Decrypt one base64url (no padding) AES-256-GCM token: 12-byte IV + ciphertext + tag.
pub fn decrypt_url(token: &str) -> Option<String> {
    let encoded = token.trim().trim_end_matches('=');
    let raw = URL_SAFE_NO_PAD.decode(encoded).ok()?;
    if raw.len() < 12 + 16 {
        return None;
    }
    let (iv, ciphertext) = raw.split_at(12);
    let key = decode_key(KEY_HEX)?;
    let cipher = Aes256Gcm::new_from_slice(&key).ok()?;
    let nonce = Nonce::try_from(iv).ok()?;
    let plaintext = cipher.decrypt(&nonce, ciphertext).ok()?;
    String::from_utf8(plaintext).ok()
}

fn allowed_url(url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(url) else {
        return false;
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return false;
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    ALLOWED_DOMAINS
        .iter()
        .any(|domain| host == *domain || host.ends_with(&format!(".{domain}")))
}

/// Infer a video height from a path segment such as `/720/index_266.m3u8`.
pub fn infer_height(url: &str) -> Option<u32> {
    let parsed = url::Url::parse(url).ok()?;
    for segment in parsed.path().split('/') {
        let candidate = segment
            .trim()
            .strip_suffix('p')
            .or_else(|| segment.trim().strip_suffix('P'))
            .unwrap_or_else(|| segment.trim());
        if candidate.is_empty() || candidate.len() > 4 {
            continue;
        }
        let Ok(height) = candidate.parse::<u32>() else {
            continue;
        };
        if COMMON_HEIGHTS.contains(&height) {
            return Some(height);
        }
    }
    None
}

#[derive(Deserialize)]
struct RawEntry {
    url: Option<String>,
    language: Option<String>,
}

/// Parse and decrypt the vidrock.net JSON response, keeping allowed HLS hosts only.
pub fn parse_response(json: &str) -> Result<Vec<PokaTrack>> {
    let entries: BTreeMap<String, RawEntry> = serde_json::from_str(json)
        .map_err(|e| JkError::SiteChanged(format!("respuesta de Poka inválida: {e}")))?;
    let mut tracks = Vec::new();
    for entry in entries.into_values() {
        let Some(token) = entry
            .url
            .map(|url| url.trim().to_string())
            .filter(|url| !url.is_empty())
        else {
            continue;
        };
        let Some(url) = decrypt_url(&token) else {
            continue;
        };
        if !allowed_url(&url) {
            continue;
        }
        let Some(height) = infer_height(&url) else {
            continue;
        };
        let raw_lang = entry.language.unwrap_or_default().trim().to_string();
        let lang = language_code(&raw_lang).unwrap_or_else(|| {
            if raw_lang.is_empty() {
                "und".to_string()
            } else {
                raw_lang.to_ascii_lowercase()
            }
        });
        let label = if raw_lang.is_empty() {
            if lang == "und" {
                "Original".to_string()
            } else {
                raw_lang.to_ascii_uppercase()
            }
        } else {
            raw_lang
        };
        tracks.push(PokaTrack {
            lang,
            label,
            height,
            url,
        });
    }
    tracks.sort_by(|a, b| {
        a.lang
            .cmp(&b.lang)
            .then_with(|| b.height.cmp(&a.height))
            .then_with(|| a.label.cmp(&b.label))
            .then_with(|| a.url.cmp(&b.url))
    });
    Ok(tracks)
}

/// Fetch and decrypt the tracks for a movie or an episode.
pub async fn fetch(
    client: &JkClient,
    media_type: MediaType,
    tmdb_id: u64,
    season: Option<u32>,
    episode: Option<u32>,
) -> Result<Vec<PokaTrack>> {
    let body = client
        .get_text(&api_url(media_type, tmdb_id, season, episode), None)
        .await?;
    parse_response(&body)
}
