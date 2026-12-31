//! Citadel, Prime, Knight and Velvet direct streams.
//!
//! The `parse_*` helpers are pure so they can be tested against saved fixtures.
//! Async fetchers resolve the signed URLs and enrich the media with the heights and
//! audio tracks advertised by the server's HLS masters when those are available.

use std::collections::HashMap;

use serde::Deserialize;

use super::detail::MediaType;
use super::{API_ORIGINS, SubtitleTrack, api_path, get_api, hls, language_code, non_empty};
use crate::jkanime::{JkClient, JkError, Result};

/// Velvet source resolver origins used by the ThugTV site, in fallback order.
pub const VELVET_SOURCE_ORIGINS: [&str; 3] = [
    "https://knight.thugtvrelay.icu/vc/src",
    "https://media2.thugtv.st/api/stream/source",
    "https://media.thugtv.cc/api/stream/source",
];

/// Direct providers resolved by Remo: Prime and Knight use `/stream/direct/...`
/// and Velvet uses the site's source resolver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirectProvider {
    Prime,
    Knight,
    Velvet,
}

impl DirectProvider {
    pub fn slug(self) -> &'static str {
        match self {
            Self::Prime => "prime",
            Self::Knight => "moviebox-edge",
            Self::Velvet => "moviebox",
        }
    }
}

/// One quality variant advertised by a direct server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QualityVariant {
    pub label: String,
    pub height: Option<u32>,
    pub url: String,
}

/// One audio track of a direct server and the heights available for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioStream {
    pub lang: String,
    pub label: String,
    pub url: String,
    pub heights: Vec<u32>,
}

/// Stream and options returned by a direct server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectMedia {
    pub url: String,
    /// Video-only master URL when the server advertises its audio tracks as
    /// separate HLS renditions (Velvet).
    pub video_url: Option<String>,
    pub quality: Option<String>,
    /// Distinct heights announced for the stream, highest first.
    pub heights: Vec<u32>,
    pub variants: Vec<QualityVariant>,
    pub audios: Vec<AudioStream>,
    pub subtitles: Vec<SubtitleTrack>,
}

fn season_suffix(media_type: MediaType, season: Option<u32>, episode: Option<u32>) -> String {
    match (media_type, season, episode) {
        (MediaType::Tv, Some(season), Some(episode)) => format!("/{season}/{episode}"),
        _ => String::new(),
    }
}

/// API path for a Citadel lookup (`/stream/movie/<id>` or `/stream/tv/<id>/<s>/<e>`).
pub fn stream_path(
    media_type: MediaType,
    tmdb_id: u64,
    season: Option<u32>,
    episode: Option<u32>,
) -> String {
    format!(
        "/stream/{}/{}{}",
        media_type.as_str(),
        tmdb_id,
        season_suffix(media_type, season, episode)
    )
}

/// Citadel API path including the optional IMDb query (`?imdb=tt…`).
pub fn stream_request_path(
    media_type: MediaType,
    tmdb_id: u64,
    imdb_id: Option<&str>,
    season: Option<u32>,
    episode: Option<u32>,
) -> String {
    let path = stream_path(media_type, tmdb_id, season, episode);
    match imdb_id.map(str::trim).filter(|id| !id.is_empty()) {
        Some(imdb) => format!("{path}?imdb={imdb}"),
        None => path,
    }
}

/// API path for a direct provider lookup.
pub fn direct_path(
    provider: DirectProvider,
    media_type: MediaType,
    tmdb_id: u64,
    season: Option<u32>,
    episode: Option<u32>,
) -> String {
    format!(
        "/stream/direct/{}/{}/{}{}",
        provider.slug(),
        media_type.as_str(),
        tmdb_id,
        season_suffix(media_type, season, episode)
    )
}

/// Velvet source resolver path (`/<type>/<tmdb_id>[/<season>/<episode>]`).
pub fn velvet_source_path(
    media_type: MediaType,
    tmdb_id: u64,
    season: Option<u32>,
    episode: Option<u32>,
) -> String {
    format!(
        "{}/{}{}",
        media_type.as_str(),
        tmdb_id,
        season_suffix(media_type, season, episode)
    )
}

/// Full Velvet source resolver URLs, in fallback order.
pub fn velvet_source_urls(
    media_type: MediaType,
    tmdb_id: u64,
    season: Option<u32>,
    episode: Option<u32>,
) -> Vec<String> {
    let path = velvet_source_path(media_type, tmdb_id, season, episode);
    VELVET_SOURCE_ORIGINS
        .iter()
        .map(|origin| format!("{origin}/{path}"))
        .collect()
}

#[derive(Deserialize)]
struct RawVariant {
    label: Option<String>,
    url: Option<String>,
}

#[derive(Deserialize)]
struct RawAudio {
    lang: Option<String>,
    label: Option<String>,
    url: Option<String>,
}

#[derive(Deserialize)]
struct RawSubtitle {
    lang: Option<String>,
    label: Option<String>,
    url: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawMedia {
    #[serde(rename = "type")]
    kind: Option<String>,
    url: Option<String>,
    quality: Option<String>,
    quality_variants: Option<Vec<RawVariant>>,
    audio_streams: Option<Vec<RawAudio>>,
    subtitles: Option<Vec<RawSubtitle>>,
}

#[derive(Deserialize)]
struct RawStreamSource {
    id: Option<String>,
    #[serde(flatten)]
    media: RawMedia,
}

#[derive(Deserialize)]
struct RawStreamResponse {
    sources: Option<Vec<RawStreamSource>>,
    pending: Option<bool>,
}

#[derive(Deserialize)]
struct RawDirectResponse {
    status: Option<String>,
    source: Option<RawMedia>,
    error: Option<String>,
    message: Option<String>,
}

fn parse_height(value: &str) -> Option<u32> {
    let trimmed = value.trim();
    let digits = trimmed
        .strip_suffix('p')
        .or_else(|| trimmed.strip_suffix('P'))
        .unwrap_or(trimmed);
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    digits.parse::<u32>().ok().filter(|height| *height > 0)
}

fn sorted_heights(mut heights: Vec<u32>) -> Vec<u32> {
    heights.sort_unstable_by(|a, b| b.cmp(a));
    heights.dedup();
    heights
}

fn raw_subtitles(raw: Vec<RawSubtitle>) -> Vec<SubtitleTrack> {
    raw.into_iter()
        .filter_map(|item| {
            let url = non_empty(item.url)?;
            let raw_lang = non_empty(item.lang).unwrap_or_default();
            let raw_label = non_empty(item.label).unwrap_or_default();
            let lang = language_code(&raw_lang)
                .or_else(|| language_code(&raw_label))
                .unwrap_or_else(|| {
                    if raw_lang.is_empty() {
                        "und".to_string()
                    } else {
                        raw_lang.to_ascii_lowercase()
                    }
                });
            let label = if raw_label.is_empty() {
                if lang == "und" {
                    "Subtítulos".to_string()
                } else {
                    lang.to_ascii_uppercase()
                }
            } else {
                raw_label
            };
            Some(SubtitleTrack { lang, label, url })
        })
        .collect()
}

fn media_from_raw(raw: RawMedia, context: &str) -> Result<DirectMedia> {
    let url = non_empty(raw.url)
        .ok_or_else(|| JkError::SiteChanged(format!("{context} no trae URL de stream")))?;
    let quality = non_empty(raw.quality);
    let mut heights: Vec<u32> = quality
        .as_deref()
        .and_then(parse_height)
        .into_iter()
        .collect();
    let variants: Vec<QualityVariant> = raw
        .quality_variants
        .unwrap_or_default()
        .into_iter()
        .filter_map(|variant| {
            let url = non_empty(variant.url)?;
            let raw_label = non_empty(variant.label).unwrap_or_default();
            let height = parse_height(&raw_label);
            if let Some(height) = height {
                heights.push(height);
            }
            let label = if raw_label.is_empty() {
                height.map(|h| format!("{h}p")).unwrap_or_default()
            } else {
                raw_label
            };
            Some(QualityVariant { label, height, url })
        })
        .collect();
    let heights = sorted_heights(heights);
    let audios = raw
        .audio_streams
        .unwrap_or_default()
        .into_iter()
        .filter_map(|item| {
            let url = non_empty(item.url)?;
            let raw_lang = non_empty(item.lang).unwrap_or_default();
            let raw_label = non_empty(item.label).unwrap_or_default();
            let lang = language_code(&raw_lang)
                .or_else(|| language_code(&raw_label))
                .unwrap_or_else(|| {
                    if raw_lang.is_empty() {
                        "und".to_string()
                    } else {
                        raw_lang.to_ascii_lowercase()
                    }
                });
            let label = if raw_label.is_empty() {
                if lang == "und" {
                    "Original".to_string()
                } else {
                    lang.to_ascii_uppercase()
                }
            } else {
                raw_label
            };
            Some(AudioStream {
                lang,
                label,
                url,
                heights: heights.clone(),
            })
        })
        .collect();
    Ok(DirectMedia {
        url,
        video_url: None,
        quality,
        heights,
        variants,
        audios,
        subtitles: raw_subtitles(raw.subtitles.unwrap_or_default()),
    })
}

/// Parse a `/stream/<type>/<id>` response and pick the Citadel HLS source.
pub fn parse_stream(json: &str, media_type: MediaType) -> Result<DirectMedia> {
    const CASTLE_MOVIE: &str = "server-direct-castle";
    const CASTLE_TV: &str = "server-direct-castle-tv";
    let response: RawStreamResponse = serde_json::from_str(json)
        .map_err(|e| JkError::SiteChanged(format!("respuesta de Citadel inválida: {e}")))?;
    let expected = match media_type {
        MediaType::Movie => CASTLE_MOVIE,
        MediaType::Tv => CASTLE_TV,
    };
    let sources = response
        .sources
        .ok_or_else(|| JkError::SiteChanged("la respuesta de Citadel no trae sources".into()))?;
    let selected = sources.into_iter().find(|source| {
        source.id.as_deref().map(str::trim) == Some(expected)
            && source
                .media
                .kind
                .as_deref()
                .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("hls"))
            && source
                .media
                .url
                .as_deref()
                .is_some_and(|url| !url.trim().is_empty())
    });
    if let Some(source) = selected {
        return media_from_raw(source.media, "Citadel");
    }
    if response.pending == Some(true) {
        return Err(JkError::NotFound("Citadel todavía está cargando".into()));
    }
    Err(JkError::NotFound(
        "Citadel no tiene copia para este título".into(),
    ))
}

/// Parse a ready `/stream/direct/...` response body.
pub fn parse_direct(json: &str) -> Result<DirectMedia> {
    let response: RawDirectResponse = serde_json::from_str(json)
        .map_err(|e| JkError::SiteChanged(format!("respuesta directa inválida: {e}")))?;
    let status = response
        .status
        .as_deref()
        .map(str::trim)
        .unwrap_or_default();
    if matches!(
        status,
        "unavailable" | "delivery_unavailable" | "upstream_error"
    ) {
        let message = non_empty(response.error)
            .or_else(|| non_empty(response.message))
            .unwrap_or_else(|| "el servidor no tiene copia de este título".to_string());
        return Err(JkError::NotFound(message));
    }
    if let Some(source) = response.source {
        return media_from_raw(source, "el servidor directo");
    }
    if let Some(message) = non_empty(response.error).or_else(|| non_empty(response.message)) {
        return Err(JkError::NotFound(message));
    }
    Err(JkError::SiteChanged(
        "la respuesta directa no trae source".into(),
    ))
}

/// Parse a `/stream/direct/...` HTTP response: 404 "Unknown direct provider" means
/// the provider is not supported by the site's API.
pub fn parse_direct_http(status: u16, body: &str) -> Result<DirectMedia> {
    if (200..300).contains(&status) {
        return parse_direct(body);
    }
    if status == 404 {
        #[derive(Deserialize)]
        struct RawNotFound {
            message: Option<String>,
            error: Option<String>,
        }
        let message = serde_json::from_str::<RawNotFound>(body)
            .ok()
            .and_then(|raw| non_empty(raw.message).or_else(|| non_empty(raw.error)));
        return match message {
            Some(message) if message.eq_ignore_ascii_case("Unknown direct provider") => {
                Err(JkError::Unsupported(message))
            }
            Some(message) => Err(JkError::NotFound(message)),
            None => Err(JkError::NotFound(
                "el proveedor directo respondió 404".into(),
            )),
        };
    }
    Err(JkError::Unavailable(format!(
        "ThugTV respondió HTTP {status}"
    )))
}

fn apply_master_impl(media: &mut DirectMedia, m3u8: &str, velvet: bool) -> Result<()> {
    let hls::MasterPlaylist {
        heights,
        audios,
        subtitles,
    } = hls::parse_master(m3u8)
        .ok_or_else(|| JkError::SiteChanged("el máster HLS no es válido".into()))?;
    if !heights.is_empty() {
        media.heights = heights.clone();
        for audio in &mut media.audios {
            audio.heights = heights.clone();
        }
    }
    if !audios.is_empty() {
        let heights = media.heights.clone();
        let base = media.url.clone();
        let urls: Vec<String> = audios
            .iter()
            .map(|audio| {
                if velvet {
                    audio
                        .uri
                        .as_deref()
                        .and_then(|uri| hls::resolve_uri(&base, uri))
                        .unwrap_or_else(|| base.clone())
                } else {
                    base.clone()
                }
            })
            .collect();
        media.audios = audios
            .into_iter()
            .zip(urls)
            .map(|(audio, url)| {
                let raw_lang = audio.lang.trim();
                let name = audio.name.trim();
                let label = if name.is_empty() {
                    if raw_lang.is_empty() {
                        "Audio".to_string()
                    } else {
                        raw_lang.to_ascii_uppercase()
                    }
                } else {
                    name.to_string()
                };
                let lang = if raw_lang.is_empty() {
                    language_code(&label).unwrap_or_else(|| "und".to_string())
                } else {
                    raw_lang.to_string()
                };
                AudioStream {
                    lang,
                    label,
                    url,
                    heights: heights.clone(),
                }
            })
            .collect();
        media.video_url = velvet.then_some(base);
    } else {
        media.video_url = None;
    }
    if velvet && !subtitles.is_empty() {
        let base = media.url.clone();
        media.subtitles = subtitles
            .into_iter()
            .filter_map(|subtitle| {
                let url = subtitle
                    .uri
                    .as_deref()
                    .and_then(|uri| hls::resolve_uri(&base, uri))?;
                let raw_lang = subtitle.lang.trim();
                let name = subtitle.name.trim();
                let label = if name.is_empty() {
                    if raw_lang.is_empty() {
                        "Subtítulos".to_string()
                    } else {
                        raw_lang.to_ascii_uppercase()
                    }
                } else {
                    name.to_string()
                };
                let lang = if raw_lang.is_empty() {
                    language_code(&label).unwrap_or_else(|| "und".to_string())
                } else {
                    raw_lang.to_string()
                };
                Some(SubtitleTrack { lang, label, url })
            })
            .collect();
    }
    Ok(())
}

/// Replace or fill heights and audio languages with the ones advertised by a
/// server's master playlist. The stream URL itself never changes.
pub fn apply_master(media: &mut DirectMedia, m3u8: &str) -> Result<()> {
    apply_master_impl(media, m3u8, false)
}

/// Like [`apply_master`], but Velvet audio renditions keep their own playlist
/// URLs, the master becomes the video-only [`DirectMedia::video_url`], and its
/// subtitle renditions become the available subtitle tracks.
pub fn apply_velvet_master(media: &mut DirectMedia, m3u8: &str) -> Result<()> {
    apply_master_impl(media, m3u8, true)
}

async fn fetch_direct_http(client: &JkClient, path: &str) -> Result<DirectMedia> {
    let mut not_found: Option<String> = None;
    let mut last_error: Option<JkError> = None;
    for origin in API_ORIGINS {
        match client.get_text_status(&api_path(origin, path), None).await {
            Ok((status, body)) if (200..300).contains(&status) => {
                return parse_direct_http(status, &body);
            }
            Ok((404, body)) => not_found = Some(body),
            Ok((status, _)) => {
                last_error = Some(JkError::Unavailable(format!(
                    "ThugTV respondió HTTP {status}"
                )));
            }
            Err(error) => last_error = Some(error),
        }
    }
    if let Some(body) = not_found {
        return parse_direct_http(404, &body);
    }
    Err(last_error.unwrap_or_else(|| JkError::Unavailable("ThugTV no responde".into())))
}

fn error_priority(error: &JkError) -> u8 {
    match error {
        JkError::NotFound(_) => 4,
        JkError::SiteChanged(_) => 3,
        JkError::Unavailable(_) => 2,
        JkError::Unsupported(_) => 1,
    }
}

async fn fetch_velvet_http(
    client: &JkClient,
    media_type: MediaType,
    tmdb_id: u64,
    season: Option<u32>,
    episode: Option<u32>,
) -> Result<DirectMedia> {
    let mut best_error: Option<JkError> = None;
    for url in velvet_source_urls(media_type, tmdb_id, season, episode) {
        let error = match client.get_text_status(&url, None).await {
            Ok((status, body)) if (200..300).contains(&status) => {
                match parse_direct_http(status, &body) {
                    Ok(media) => return Ok(media),
                    Err(error) => error,
                }
            }
            Ok((status, body)) => match parse_direct_http(status, &body) {
                Err(error) => error,
                Ok(_) => {
                    JkError::SiteChanged(format!("respuesta inesperada de Velvet (HTTP {status})"))
                }
            },
            Err(error) => error,
        };
        log::debug!("Velvet {url}: {error}");
        if best_error
            .as_ref()
            .is_none_or(|current| error_priority(&error) > error_priority(current))
        {
            best_error = Some(error);
        }
    }
    Err(best_error.unwrap_or_else(|| JkError::Unavailable("ThugTV no responde".into())))
}

async fn enrich_from_master(client: &JkClient, media: &mut DirectMedia, velvet: bool) {
    match client.get_text(&media.url, None).await {
        Ok(m3u8) => {
            let result = if velvet {
                apply_velvet_master(media, &m3u8)
            } else {
                apply_master(media, &m3u8)
            };
            if let Err(error) = result {
                log::warn!("máster HLS de servidor directo ignorado: {error}");
            }
        }
        Err(error) => log::warn!("no se pudo leer el máster HLS: {error}"),
    }
}

async fn enrich_prime_audios(client: &JkClient, media: &mut DirectMedia) {
    let mut cache: HashMap<String, Vec<u32>> = HashMap::new();
    for audio in &mut media.audios {
        let heights = if let Some(cached) = cache.get(&audio.url) {
            cached.clone()
        } else {
            let mut heights = match client.get_text(&audio.url, None).await {
                Ok(m3u8) => hls::parse_master(&m3u8)
                    .map(|master| master.heights)
                    .unwrap_or_default(),
                Err(_) => Vec::new(),
            };
            if heights.is_empty()
                && let Some(height) = super::poka::infer_height(&audio.url)
            {
                heights.push(height);
            }
            let heights = sorted_heights(heights);
            cache.insert(audio.url.clone(), heights.clone());
            heights
        };
        if !heights.is_empty() {
            audio.heights = heights;
        }
    }
    let all: Vec<u32> = media
        .audios
        .iter()
        .flat_map(|audio| audio.heights.iter().copied())
        .collect();
    if !all.is_empty() {
        media.heights = sorted_heights(all);
    }
}

/// Fetch Citadel for a movie or episode (`/stream/<type>/<id>?imdb=…`).
pub async fn fetch_stream(
    client: &JkClient,
    media_type: MediaType,
    tmdb_id: u64,
    imdb_id: Option<&str>,
    season: Option<u32>,
    episode: Option<u32>,
) -> Result<DirectMedia> {
    let path = stream_request_path(media_type, tmdb_id, imdb_id, season, episode);
    let body = get_api(client, &path).await?;
    parse_stream(&body, media_type)
}

/// Fetch Prime, Knight or Velvet. Knight and Velvet take heights and languages from
/// their master playlist when it is available; Velvet resolves through the site's
/// source endpoints and keeps its separate audio renditions; Prime reads each audio
/// track's own master playlist when present.
pub async fn fetch_direct(
    client: &JkClient,
    provider: DirectProvider,
    media_type: MediaType,
    tmdb_id: u64,
    season: Option<u32>,
    episode: Option<u32>,
) -> Result<DirectMedia> {
    let mut media = match provider {
        DirectProvider::Velvet => {
            fetch_velvet_http(client, media_type, tmdb_id, season, episode).await?
        }
        _ => {
            let path = direct_path(provider, media_type, tmdb_id, season, episode);
            fetch_direct_http(client, &path).await?
        }
    };
    match provider {
        DirectProvider::Prime => enrich_prime_audios(client, &mut media).await,
        DirectProvider::Knight => enrich_from_master(client, &mut media, false).await,
        DirectProvider::Velvet => enrich_from_master(client, &mut media, true).await,
    }
    Ok(media)
}
