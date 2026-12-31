//! Server options and download plans for ThugTV.
//!
//! Each server is resolved separately: `options` returns the selectable audio and
//! subtitle tracks (provider failures become `ServerOptions::error`, while transport
//! and 5xx errors stay `JkError::Unavailable`), and `resolve` returns a fresh stream
//! URL and yt-dlp format selector for the chosen audio, subtitle and height.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::detail::{MediaType, ThugtvInfo, canonical_url};
use super::direct::{self, DirectProvider};
use super::{SubtitleTrack, falcon, poka};
use crate::jkanime::{JkClient, JkError, Result};

/// A server available for a ThugTV movie or episode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Server {
    Falcon,
    Citadel,
    Prime,
    Poka,
    Knight,
    Velvet,
}

impl Server {
    pub const ALL: [Server; 6] = [
        Server::Falcon,
        Server::Citadel,
        Server::Prime,
        Server::Poka,
        Server::Knight,
        Server::Velvet,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Falcon => "falcon",
            Self::Citadel => "citadel",
            Self::Prime => "prime",
            Self::Poka => "poka",
            Self::Knight => "knight",
            Self::Velvet => "velvet",
        }
    }

    /// Name shown in the UI.
    pub fn label(self) -> &'static str {
        match self {
            Self::Falcon => "Falcon",
            Self::Citadel => "Citadel",
            Self::Prime => "Prime",
            Self::Poka => "Poka",
            Self::Knight => "Knight",
            Self::Velvet => "Velvet",
        }
    }

    pub fn from_api(value: &str) -> Option<Self> {
        let trimmed = value.trim();
        Self::ALL.into_iter().find(|server| {
            server.as_str().eq_ignore_ascii_case(trimmed)
                || server.label().eq_ignore_ascii_case(trimmed)
        })
    }
}

impl std::fmt::Display for Server {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

/// One selectable audio track and the heights available for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioOption {
    pub lang: String,
    pub label: String,
    pub heights: Vec<u32>,
}

/// One selectable subtitle track.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubtitleOption {
    pub lang: String,
    pub label: String,
}

/// What a server offers for a title or episode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerOptions {
    pub server: Server,
    pub audios: Vec<AudioOption>,
    pub subtitles: Vec<SubtitleOption>,
    /// Provider message when this server has no usable copy; transport errors are
    /// returned as `JkError::Unavailable` instead.
    pub error: Option<String>,
}

/// Everything needed to download the chosen copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadPlan {
    pub stream_url: String,
    /// HTTP referer to send with the stream; empty when none is needed.
    pub referer: String,
    /// yt-dlp `-f` format selector.
    pub format: String,
    /// Subtitle track to fetch before the video, when one was chosen.
    pub subtitle: Option<SubtitleTrack>,
}

struct FetchedAudio {
    lang: String,
    label: String,
    heights: Vec<u32>,
    /// URLs by height; a `None` height means a single URL valid for all heights.
    urls: Vec<(Option<u32>, String)>,
}

impl FetchedAudio {
    fn single(lang: String, label: String, heights: Vec<u32>, url: String) -> Self {
        Self {
            lang,
            label,
            heights,
            urls: vec![(None, url)],
        }
    }

    fn option(&self) -> AudioOption {
        AudioOption {
            lang: self.lang.clone(),
            label: self.label.clone(),
            heights: self.heights.clone(),
        }
    }

    fn url_for(&self, height: u32) -> Option<&str> {
        if let Some((_, url)) = self.urls.iter().find(|(item, _)| item.is_none()) {
            return Some(url);
        }
        if let Some((_, url)) = self.urls.iter().find(|(item, _)| *item == Some(height)) {
            return Some(url);
        }
        if let Some((_, url)) = self
            .urls
            .iter()
            .filter(|(item, _)| item.is_some_and(|item| item <= height))
            .max_by_key(|(item, _)| item.unwrap_or(0))
        {
            return Some(url);
        }
        self.urls
            .iter()
            .filter(|(item, _)| item.is_some())
            .min_by_key(|(item, _)| item.unwrap_or(u32::MAX))
            .map(|(_, url)| url.as_str())
    }
}

struct Fetched {
    audios: Vec<FetchedAudio>,
    subtitles: Vec<SubtitleTrack>,
    referer: String,
}

/// yt-dlp format selector for a server, height and (for Falcon) audio language.
pub fn format_selector(server: Server, height: u32, audio_lang: Option<&str>) -> String {
    let general = format!("bv*[height<={height}]+ba/b[height<={height}]/b");
    match server {
        Server::Falcon => match audio_lang.map(str::trim).filter(|lang| !lang.is_empty()) {
            Some(lang) => format!("bv*[height<={height}]+ba[language={lang}]"),
            None => general,
        },
        _ => general,
    }
}

/// yt-dlp arguments to download a resolved ThugTV stream.
pub fn download_args(
    plan: &DownloadPlan,
    template: &Path,
    progress_template: &str,
) -> Vec<OsString> {
    let mut args: Vec<OsString> = ["--newline", "--no-colors", "--concurrent-fragments", "4"]
        .into_iter()
        .map(OsString::from)
        .collect();
    let referer = plan.referer.trim();
    if !referer.is_empty() {
        args.push("--referer".into());
        args.push(referer.into());
    }
    args.extend(
        [
            "--merge-output-format",
            "mp4",
            "--progress-template",
            progress_template,
            "-f",
        ]
        .into_iter()
        .map(OsString::from),
    );
    args.push(plan.format.clone().into());
    args.push("-o".into());
    args.push(template.as_os_str().to_owned());
    args.push(plan.stream_url.trim().into());
    args
}

/// Path of the selected subtitle next to the video (`…es.srt`).
pub fn subtitle_path(output: &Path, lang: &str) -> PathBuf {
    let lang: String = lang
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .collect();
    let lang = if lang.is_empty() {
        "und".to_string()
    } else {
        lang
    };
    output.with_extension(format!("{lang}.srt"))
}

fn is_vtt(text: &str) -> bool {
    text.lines()
        .map(str::trim_start)
        .find(|line| !line.trim().is_empty())
        .is_some_and(|line| line.starts_with("WEBVTT"))
}

fn srt_timestamp(raw: &str) -> Option<String> {
    let normalized = raw.trim().replace('.', ",");
    let parts: Vec<&str> = normalized.split(':').collect();
    let (hours, minutes, seconds) = match parts.as_slice() {
        [minutes, seconds] => (0u32, minutes.parse::<u32>().ok()?, *seconds),
        [hours, minutes, seconds] => (
            hours.parse::<u32>().ok()?,
            minutes.parse::<u32>().ok()?,
            *seconds,
        ),
        _ => return None,
    };
    let (secs, millis) = match seconds.split_once(',') {
        Some((secs, millis)) => (secs.parse::<u32>().ok()?, millis.trim()),
        None => (seconds.parse::<u32>().ok()?, "000"),
    };
    if !millis.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let millis: String = millis.chars().take(3).collect();
    let millis = format!("{millis:0<3}");
    Some(format!("{hours:02}:{minutes:02}:{secs:02},{millis}"))
}

fn keep_tag(tag: &str) -> bool {
    matches!(
        tag.trim().to_ascii_lowercase().as_str(),
        "i" | "/i" | "b" | "/b" | "u" | "/u"
    )
}

fn clean_cue_line(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line.trim();
    while let Some(open) = rest.find('<') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('>') else {
            out.push_str(&rest[open..]);
            rest = "";
            break;
        };
        let tag = &after[..close];
        if keep_tag(tag) {
            out.push('<');
            out.push_str(tag.trim());
            out.push('>');
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    out.trim()
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
        .replace("&lrm;", "")
        .replace("&rlm;", "")
        .trim()
        .to_string()
}

/// Convert a WebVTT document to SubRip; an input that is already SRT is returned
/// unchanged.
pub fn to_srt(captions: &str) -> String {
    let text = captions.trim_start_matches('\u{feff}');
    if !is_vtt(text) {
        return captions.to_string();
    }

    let lines: Vec<&str> = text.lines().collect();
    let mut cues: Vec<String> = Vec::new();
    let mut block: Vec<&str> = Vec::new();
    let mut push_block = |block: &mut Vec<&str>| {
        if block.is_empty() {
            return;
        }
        let first = block[0].trim_start();
        if first.starts_with("NOTE")
            || first.starts_with("STYLE")
            || first.starts_with("REGION")
            || first.starts_with("WEBVTT")
        {
            block.clear();
            return;
        }
        let Some(timing_index) = block.iter().position(|line| line.contains("-->")) else {
            block.clear();
            return;
        };
        let timing = block[timing_index].trim();
        let Some((start_raw, rest)) = timing.split_once("-->") else {
            block.clear();
            return;
        };
        let Some(end_raw) = rest.split_whitespace().next() else {
            block.clear();
            return;
        };
        if let (Some(start), Some(end)) = (srt_timestamp(start_raw), srt_timestamp(end_raw)) {
            let cue_text: Vec<String> = block[timing_index + 1..]
                .iter()
                .map(|line| clean_cue_line(line))
                .filter(|line| !line.is_empty())
                .collect();
            if !cue_text.is_empty() {
                let number = cues.len() + 1;
                cues.push(format!(
                    "{number}\n{start} --> {end}\n{}",
                    cue_text.join("\n")
                ));
            }
        }
        block.clear();
    };
    for line in lines {
        if line.trim().is_empty() {
            push_block(&mut block);
        } else {
            block.push(line);
        }
    }
    push_block(&mut block);
    if cues.is_empty() {
        String::new()
    } else {
        format!("{}\n", cues.join("\n\n"))
    }
}

fn episode_context(
    info: &ThugtvInfo,
    season: Option<u32>,
    episode: Option<u32>,
) -> Result<(Option<u32>, Option<u32>)> {
    match info.media_type {
        MediaType::Movie => Ok((None, None)),
        MediaType::Tv => match (season, episode) {
            (Some(season), Some(episode)) => Ok((Some(season), Some(episode))),
            _ => Err(JkError::NotFound(
                "falta la temporada o el episodio de la serie".into(),
            )),
        },
    }
}

fn fetched_from_direct(media: direct::DirectMedia, referer: String) -> Fetched {
    let direct::DirectMedia {
        url,
        heights,
        audios,
        subtitles,
        ..
    } = media;
    let mut fetched_audios: Vec<FetchedAudio> = audios
        .into_iter()
        .map(|audio| {
            let audio_heights = if audio.heights.is_empty() {
                heights.clone()
            } else {
                audio.heights
            };
            FetchedAudio::single(audio.lang, audio.label, audio_heights, audio.url)
        })
        .collect();
    if fetched_audios.is_empty() {
        fetched_audios.push(FetchedAudio::single(
            "und".to_string(),
            "Original".to_string(),
            heights,
            url,
        ));
    }
    Fetched {
        audios: fetched_audios,
        subtitles,
        referer,
    }
}

async fn fetch_falcon(
    client: &JkClient,
    info: &ThugtvInfo,
    season: Option<u32>,
    episode: Option<u32>,
) -> Result<Fetched> {
    let imdb_id = info
        .imdb_id
        .as_deref()
        .filter(|id| !id.trim().is_empty())
        .ok_or_else(|| JkError::NotFound("este título no tiene IMDb para Falcon".into()))?;
    let media = falcon::fetch_media(client, imdb_id, season, episode).await?;
    let master = falcon::fetch_master(client, &media).await?;
    let heights = master.heights;
    let hls = media.hls.clone();
    let audios: Vec<FetchedAudio> = master
        .audios
        .into_iter()
        .map(|audio| FetchedAudio::single(audio.lang, audio.label, heights.clone(), hls.clone()))
        .collect();
    Ok(Fetched {
        audios,
        subtitles: media.subtitles,
        referer: falcon::embed_url(imdb_id),
    })
}

async fn fetch_citadel(
    client: &JkClient,
    info: &ThugtvInfo,
    season: Option<u32>,
    episode: Option<u32>,
) -> Result<Fetched> {
    let media = direct::fetch_stream(
        client,
        info.media_type,
        info.tmdb_id,
        info.imdb_id.as_deref(),
        season,
        episode,
    )
    .await?;
    Ok(fetched_from_direct(
        media,
        canonical_url(info.media_type, info.tmdb_id),
    ))
}

async fn fetch_direct_provider(
    client: &JkClient,
    info: &ThugtvInfo,
    season: Option<u32>,
    episode: Option<u32>,
    provider: DirectProvider,
) -> Result<Fetched> {
    let media = direct::fetch_direct(
        client,
        provider,
        info.media_type,
        info.tmdb_id,
        season,
        episode,
    )
    .await?;
    Ok(fetched_from_direct(
        media,
        canonical_url(info.media_type, info.tmdb_id),
    ))
}

async fn fetch_poka(
    client: &JkClient,
    info: &ThugtvInfo,
    season: Option<u32>,
    episode: Option<u32>,
) -> Result<Fetched> {
    let tracks = poka::fetch(client, info.media_type, info.tmdb_id, season, episode).await?;
    if tracks.is_empty() {
        return Err(JkError::NotFound(
            "Poka no tiene copias para este título".into(),
        ));
    }
    let mut audios: Vec<FetchedAudio> = Vec::new();
    for track in tracks {
        if let Some(audio) = audios
            .iter_mut()
            .find(|audio| audio.lang == track.lang && audio.label == track.label)
        {
            audio.heights.push(track.height);
            audio.urls.push((Some(track.height), track.url));
        } else {
            audios.push(FetchedAudio {
                lang: track.lang,
                label: track.label,
                heights: vec![track.height],
                urls: vec![(Some(track.height), track.url)],
            });
        }
    }
    for audio in &mut audios {
        audio.heights.sort_unstable_by(|a, b| b.cmp(a));
        audio.heights.dedup();
    }
    Ok(Fetched {
        audios,
        subtitles: Vec::new(),
        referer: canonical_url(info.media_type, info.tmdb_id),
    })
}

async fn fetch_server(
    client: &JkClient,
    info: &ThugtvInfo,
    season: Option<u32>,
    episode: Option<u32>,
    server: Server,
) -> Result<Fetched> {
    let (season, episode) = episode_context(info, season, episode)?;
    match server {
        Server::Falcon => fetch_falcon(client, info, season, episode).await,
        Server::Citadel => fetch_citadel(client, info, season, episode).await,
        Server::Prime => {
            fetch_direct_provider(client, info, season, episode, DirectProvider::Prime).await
        }
        Server::Poka => fetch_poka(client, info, season, episode).await,
        Server::Knight => {
            fetch_direct_provider(client, info, season, episode, DirectProvider::Knight).await
        }
        Server::Velvet => {
            fetch_direct_provider(client, info, season, episode, DirectProvider::Velvet).await
        }
    }
}

fn error_detail(error: JkError) -> String {
    match error {
        JkError::Unavailable(message)
        | JkError::NotFound(message)
        | JkError::SiteChanged(message)
        | JkError::Unsupported(message) => message,
    }
}

/// Fetch the audio and subtitle options of one server for a title or episode.
pub async fn options(
    client: &JkClient,
    info: &ThugtvInfo,
    season: Option<u32>,
    episode: Option<u32>,
    server: Server,
) -> Result<ServerOptions> {
    match fetch_server(client, info, season, episode, server).await {
        Ok(fetched) => Ok(ServerOptions {
            server,
            audios: fetched.audios.iter().map(FetchedAudio::option).collect(),
            subtitles: fetched
                .subtitles
                .iter()
                .map(|track| SubtitleOption {
                    lang: track.lang.clone(),
                    label: track.label.clone(),
                })
                .collect(),
            error: None,
        }),
        Err(error @ JkError::Unavailable(_)) => Err(error),
        Err(error) => Ok(ServerOptions {
            server,
            audios: Vec::new(),
            subtitles: Vec::new(),
            error: Some(error_detail(error)),
        }),
    }
}

fn pick_audio<'a>(audios: &'a [FetchedAudio], requested: Option<&str>) -> Option<&'a FetchedAudio> {
    if let Some(wanted) = requested.map(str::trim).filter(|value| !value.is_empty())
        && let Some(found) = audios.iter().find(|audio| {
            audio.label.eq_ignore_ascii_case(wanted) || audio.lang.eq_ignore_ascii_case(wanted)
        })
    {
        return Some(found);
    }
    audios.first()
}

fn pick_subtitle<'a>(
    subtitles: &'a [SubtitleTrack],
    choice: &SubtitleOption,
) -> Option<&'a SubtitleTrack> {
    subtitles
        .iter()
        .find(|track| {
            track.lang.eq_ignore_ascii_case(&choice.lang)
                && track.label.eq_ignore_ascii_case(&choice.label)
        })
        .or_else(|| {
            subtitles
                .iter()
                .find(|track| track.label.eq_ignore_ascii_case(&choice.label))
        })
        .or_else(|| {
            subtitles
                .iter()
                .find(|track| track.lang.eq_ignore_ascii_case(&choice.lang))
        })
}

fn build_plan(
    server: Server,
    fetched: Fetched,
    audio: Option<&str>,
    subtitle: Option<&SubtitleOption>,
    height: u32,
) -> Result<DownloadPlan> {
    let (stream_url, audio_lang) = {
        let selected = pick_audio(&fetched.audios, audio)
            .ok_or_else(|| JkError::NotFound("el servidor no ofrece pistas de audio".into()))?;
        let url = selected
            .url_for(height)
            .ok_or_else(|| {
                JkError::NotFound("el servidor no ofrece URL para la calidad elegida".into())
            })?
            .to_string();
        (url, selected.lang.clone())
    };
    let subtitle_track = match subtitle {
        Some(choice) => Some(
            pick_subtitle(&fetched.subtitles, choice)
                .cloned()
                .ok_or_else(|| {
                    JkError::NotFound(format!(
                        "el subtítulo «{}» ya no está disponible",
                        choice.label
                    ))
                })?,
        ),
        None => None,
    };
    Ok(DownloadPlan {
        stream_url,
        referer: fetched.referer,
        format: format_selector(server, height, Some(&audio_lang)),
        subtitle: subtitle_track,
    })
}

/// Resolve a fresh stream URL and yt-dlp selector for the chosen server, audio,
/// subtitle and height.
#[allow(clippy::too_many_arguments)]
pub async fn resolve(
    client: &JkClient,
    info: &ThugtvInfo,
    season: Option<u32>,
    episode: Option<u32>,
    server: Server,
    audio: Option<&str>,
    subtitle: Option<&SubtitleOption>,
    height: u32,
) -> Result<DownloadPlan> {
    let fetched = fetch_server(client, info, season, episode, server).await?;
    build_plan(server, fetched, audio, subtitle, height)
}
