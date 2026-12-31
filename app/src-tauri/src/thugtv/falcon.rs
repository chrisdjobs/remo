//! Falcon (api.insertunit.ws) embed parser and master playlist options.

use serde::Deserialize;

use super::hls;
use super::{SubtitleTrack, language_code};
use crate::jkanime::{JkClient, JkError, Result};

const EMBED_BASE: &str = "https://api.insertunit.ws/embed/imdb";

/// Media information embedded in a Falcon player page.
#[derive(Debug, Clone, PartialEq)]
pub struct FalconMedia {
    pub hls: String,
    pub audio_names: Vec<String>,
    pub subtitles: Vec<SubtitleTrack>,
}

/// One audio track from the Falcon master playlist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FalconAudio {
    pub lang: String,
    pub label: String,
}

/// Heights and matched audio tracks of a Falcon master playlist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FalconMaster {
    pub heights: Vec<u32>,
    pub audios: Vec<FalconAudio>,
}

pub fn embed_url(imdb_id: &str) -> String {
    format!("{EMBED_BASE}/{}", imdb_id.trim())
}

/// Find an object key outside of string literals.
fn find_key(text: &str, key: &str, from: usize) -> Option<usize> {
    if from >= text.len() || !text.is_char_boundary(from) {
        return None;
    }
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (offset, ch) in text[from..].char_indices() {
        let index = from + offset;
        if let Some(active) = quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == active {
                quote = None;
            }
            continue;
        }
        if matches!(ch, '"' | '\'' | '`') {
            quote = Some(ch);
            continue;
        }
        if text[index..].starts_with(key) {
            let previous = text[..index].chars().next_back();
            if previous.is_none_or(|c| !(c.is_alphanumeric() || matches!(c, '_' | '-'))) {
                return Some(index);
            }
        }
    }
    None
}

fn value_offset(text: &str, after_key: usize) -> Option<usize> {
    text[after_key..]
        .char_indices()
        .find(|(_, ch)| !ch.is_whitespace())
        .map(|(offset, _)| after_key + offset)
}

/// Extract a balanced JSON object or array that follows `key:`.
fn extract_json<'a>(text: &'a str, key_index: usize, key: &str) -> Option<&'a str> {
    let start = value_offset(text, key_index + key.len())?;
    let open = text[start..].chars().next()?;
    let close = match open {
        '{' => '}',
        '[' => ']',
        _ => return None,
    };
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (offset, ch) in text[start..].char_indices() {
        if let Some(active) = quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == active {
                quote = None;
            }
            continue;
        }
        if matches!(ch, '"' | '\'' | '`') {
            quote = Some(ch);
            continue;
        }
        if ch == open {
            depth += 1;
        } else if ch == close {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                let end = start + offset + ch.len_utf8();
                return Some(&text[start..end]);
            }
        }
    }
    None
}

/// Extract a quoted string that follows `key:`.
fn extract_string(text: &str, key_index: usize, key: &str) -> Option<String> {
    let start = value_offset(text, key_index + key.len())?;
    let rest = &text[start..];
    let quote = rest.chars().next()?;
    if !matches!(quote, '"' | '\'' | '`') {
        return None;
    }
    let mut escaped = false;
    let mut out = String::new();
    for ch in rest[quote.len_utf8()..].chars() {
        if escaped {
            out.push(ch);
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == quote {
            return Some(out);
        } else {
            out.push(ch);
        }
    }
    None
}

#[derive(Debug, Clone, Deserialize)]
struct RawAudio {
    #[serde(default)]
    names: Option<Vec<String>>,
}

#[derive(Debug, Clone, Deserialize)]
struct RawSubtitle {
    url: Option<String>,
    name: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum RawNumber {
    Number(u64),
    Text(String),
}

impl RawNumber {
    fn as_u32(&self) -> Option<u32> {
        match self {
            Self::Number(value) => u32::try_from(*value).ok(),
            Self::Text(value) => value.trim().parse::<u32>().ok(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
struct RawEpisode {
    episode: Option<RawNumber>,
    hls: Option<String>,
    audio: Option<RawAudio>,
    cc: Option<Vec<RawSubtitle>>,
}

#[derive(Debug, Clone, Deserialize)]
struct RawSeason {
    season: Option<RawNumber>,
    #[serde(default)]
    blocked: bool,
    #[serde(default)]
    episodes: Vec<RawEpisode>,
}

fn clean_subtitle_label(name: &str) -> String {
    let normalized = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some((head, tail)) = normalized.rsplit_once(" - ")
        && !tail.is_empty()
        && tail.chars().all(|c| c.is_ascii_digit())
    {
        return head.trim().to_string();
    }
    normalized
}

fn subtitles(raw: Option<Vec<RawSubtitle>>) -> Vec<SubtitleTrack> {
    raw.unwrap_or_default()
        .into_iter()
        .filter_map(|item| {
            let url = item.url?.trim().to_string();
            if url.is_empty() {
                return None;
            }
            let raw_name = item.name.unwrap_or_default();
            let label = clean_subtitle_label(&raw_name);
            Some(SubtitleTrack {
                lang: language_code(&raw_name).unwrap_or_else(|| "und".to_string()),
                label: if label.is_empty() {
                    "Subtítulos".to_string()
                } else {
                    label
                },
                url,
            })
        })
        .collect()
}

fn media_from_parts(
    hls: Option<String>,
    audio: Option<RawAudio>,
    cc: Option<Vec<RawSubtitle>>,
    context: &str,
) -> Result<FalconMedia> {
    let hls = hls
        .map(|url| url.trim().to_string())
        .filter(|url| !url.is_empty())
        .ok_or_else(|| JkError::NotFound(format!("Falcon no tiene copia para {context}")))?;
    let audio_names = audio
        .and_then(|audio| audio.names)
        .unwrap_or_default()
        .into_iter()
        .map(|name| name.trim().to_string())
        .collect();
    Ok(FalconMedia {
        hls,
        audio_names,
        subtitles: subtitles(cc),
    })
}

/// Parse a movie embed page (`source.hls`, `source.cc`, `source.audio.names`).
pub fn parse_movie(html: &str) -> Result<FalconMedia> {
    let source = find_key(html, "source:", 0)
        .ok_or_else(|| JkError::SiteChanged("el embed de Falcon no tiene source".into()))?;
    let hls_key = find_key(html, "hls:", source);
    let audio_key = find_key(html, "audio:", source);
    let cc_key = find_key(html, "cc:", source);
    let hls = hls_key.and_then(|index| extract_string(html, index, "hls:"));
    let audio = audio_key
        .and_then(|index| extract_json(html, index, "audio:"))
        .map(serde_json::from_str::<RawAudio>)
        .transpose()
        .map_err(|e| JkError::SiteChanged(format!("audio de Falcon inválido: {e}")))?;
    let cc = cc_key
        .and_then(|index| extract_json(html, index, "cc:"))
        .map(serde_json::from_str::<Vec<RawSubtitle>>)
        .transpose()
        .map_err(|e| JkError::SiteChanged(format!("subtítulos de Falcon inválidos: {e}")))?;
    media_from_parts(hls, audio, cc, "la película")
}

fn find_episode(html: &str, season: u32, episode: u32) -> Result<RawEpisode> {
    let key = find_key(html, "seasons:", 0)
        .ok_or_else(|| JkError::SiteChanged("el embed de Falcon no tiene seasons".into()))?;
    let raw = extract_json(html, key, "seasons:")
        .ok_or_else(|| JkError::SiteChanged("seasons de Falcon no es una lista".into()))?;
    let seasons: Vec<RawSeason> = serde_json::from_str(raw)
        .map_err(|e| JkError::SiteChanged(format!("temporadas de Falcon inválidas: {e}")))?;
    let selected_season = seasons
        .into_iter()
        .find(|item| item.season.as_ref().and_then(RawNumber::as_u32) == Some(season))
        .ok_or_else(|| {
            JkError::NotFound(format!(
                "Falcon no tiene la temporada {season} de esta serie"
            ))
        })?;
    if selected_season.blocked {
        return Err(JkError::NotFound(format!(
            "Falcon tiene bloqueada la temporada {season}"
        )));
    }
    selected_season
        .episodes
        .into_iter()
        .find(|item| item.episode.as_ref().and_then(RawNumber::as_u32) == Some(episode))
        .ok_or_else(|| {
            JkError::NotFound(format!(
                "Falcon no tiene el episodio {season}x{episode:02} de esta serie"
            ))
        })
}

/// Parse a series embed page and select one episode.
pub fn parse_episode(html: &str, season: u32, episode: u32) -> Result<FalconMedia> {
    let selected = find_episode(html, season, episode)?;
    let context = format!("el episodio {season}x{episode:02}");
    media_from_parts(selected.hls, selected.audio, selected.cc, &context)
}

/// Parse either a movie or a series embed page.
pub fn parse_embed(html: &str, season: Option<u32>, episode: Option<u32>) -> Result<FalconMedia> {
    match (season, episode) {
        (Some(season), Some(episode)) => parse_episode(html, season, episode),
        _ => parse_movie(html),
    }
}

/// Parse a Falcon master playlist and match its audio language codes with the HTML names.
pub fn parse_master(m3u8: &str, audio_names: &[String]) -> Result<FalconMaster> {
    let playlist = hls::parse_master(m3u8)
        .ok_or_else(|| JkError::SiteChanged("el máster HLS de Falcon no es válido".into()))?;
    if playlist.heights.is_empty() {
        return Err(JkError::SiteChanged(
            "el máster HLS de Falcon no trae calidades".into(),
        ));
    }
    let mut audios: Vec<FalconAudio> = playlist
        .audios
        .into_iter()
        .enumerate()
        .map(|(index, audio)| {
            let label = audio_names
                .get(index)
                .map(|name| name.trim())
                .filter(|name| !name.is_empty())
                .map(str::to_string)
                .or_else(|| (!audio.name.is_empty()).then_some(audio.name))
                .unwrap_or_else(|| {
                    if audio.lang.is_empty() {
                        format!("Audio {}", index + 1)
                    } else {
                        audio.lang.clone()
                    }
                });
            let lang = if audio.lang.is_empty() {
                language_code(&label).unwrap_or_else(|| "und".to_string())
            } else {
                audio.lang
            };
            FalconAudio { lang, label }
        })
        .collect();
    if audios.is_empty() {
        audios = audio_names
            .iter()
            .filter_map(|name| {
                let label = name.trim();
                if label.is_empty() {
                    return None;
                }
                let lang = language_code(label).unwrap_or_else(|| "und".to_string());
                Some(FalconAudio {
                    lang,
                    label: label.to_string(),
                })
            })
            .collect();
    }
    if audios.is_empty() {
        return Err(JkError::SiteChanged(
            "el máster HLS de Falcon no trae pistas de audio".into(),
        ));
    }
    Ok(FalconMaster {
        heights: playlist.heights,
        audios,
    })
}

/// Download and parse the Falcon embed page.
pub async fn fetch_media(
    client: &JkClient,
    imdb_id: &str,
    season: Option<u32>,
    episode: Option<u32>,
) -> Result<FalconMedia> {
    let html = client.get_text(&embed_url(imdb_id), None).await?;
    parse_embed(&html, season, episode)
}

/// Download and parse the master playlist for a parsed Falcon media item.
pub async fn fetch_master(client: &JkClient, media: &FalconMedia) -> Result<FalconMaster> {
    let m3u8 = client.get_text(&media.hls, None).await?;
    parse_master(&m3u8, &media.audio_names)
}
