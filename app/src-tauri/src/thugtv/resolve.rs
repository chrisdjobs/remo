//! Server options and download plans for ThugTV.
//!
//! Each server is resolved separately: `options` returns the selectable audio and
//! subtitle tracks (provider failures become `ServerOptions::error`, while transport
//! and 5xx errors stay `JkError::Unavailable`), and `resolve` returns fresh stream
//! URLs and yt-dlp format selectors for the chosen audios, subtitles and height.

use std::collections::{HashMap, HashSet};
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

/// One audio track ready to download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedAudio {
    pub lang: String,
    pub label: String,
    pub stream_url: String,
    /// yt-dlp `-f` format selector for this track.
    pub format: String,
}

/// Video-only stream ready to download when audio lives in separate playlists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedVideo {
    pub stream_url: String,
    /// yt-dlp `-f` format selector for a video-only stream.
    pub format: String,
}

/// Everything needed to download the chosen copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadPlan {
    /// HTTP referer to send with the stream; empty when none is needed.
    pub referer: String,
    /// Audio track that carries the video (or the first chosen audio).
    pub primary: PlannedAudio,
    /// Additional audio tracks downloaded audio-only and merged into the same MP4.
    pub extra_audios: Vec<PlannedAudio>,
    /// Subtitle tracks to fetch before the video.
    pub subtitles: Vec<SubtitleTrack>,
    /// When set, `primary` and `extra_audios` are audio-only rendition playlists
    /// downloaded separately and merged with this video-only stream.
    pub video: Option<PlannedVideo>,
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
    /// Video-only master URL when audio tracks live in separate playlists.
    video_url: Option<String>,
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

/// yt-dlp format selector for an audio-only extra track.
pub fn audio_format_selector(server: Server, audio_lang: Option<&str>) -> String {
    match server {
        Server::Falcon => match audio_lang.map(str::trim).filter(|lang| !lang.is_empty()) {
            Some(lang) => format!("ba[language={lang}]"),
            None => "ba/b".to_string(),
        },
        _ => "ba/b".to_string(),
    }
}

/// yt-dlp format selector for a video-only stream with a maximum height.
pub fn video_format_selector(height: u32) -> String {
    format!("bv*[height<={height}]/bv*")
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
    args.push(plan.primary.format.clone().into());
    args.push("-o".into());
    args.push(template.as_os_str().to_owned());
    args.push(plan.primary.stream_url.trim().into());
    args
}

fn safe_lang(lang: &str) -> String {
    let lang: String = lang
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .collect();
    if lang.is_empty() {
        "und".to_string()
    } else {
        lang
    }
}

/// One audio track to mux into the final MP4.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MuxInput {
    pub path: PathBuf,
    pub lang: String,
    pub label: String,
}

/// Map a language code or label to the ISO 639-2/T tag stored in MP4 audio tracks.
pub fn audio_language_tag(lang: &str) -> String {
    const TAGS: &[(&str, &str)] = &[
        ("en", "eng"),
        ("eng", "eng"),
        ("es", "spa"),
        ("spa", "spa"),
        ("ru", "rus"),
        ("rus", "rus"),
        ("uk", "ukr"),
        ("ukr", "ukr"),
        ("fr", "fra"),
        ("fra", "fra"),
        ("fre", "fra"),
        ("de", "deu"),
        ("deu", "deu"),
        ("ger", "deu"),
        ("it", "ita"),
        ("ita", "ita"),
        ("pt", "por"),
        ("por", "por"),
        ("ja", "jpn"),
        ("jpn", "jpn"),
        ("ko", "kor"),
        ("kor", "kor"),
        ("zh", "zho"),
        ("zho", "zho"),
        ("chi", "zho"),
        ("ar", "ara"),
        ("ara", "ara"),
        ("tr", "tur"),
        ("tur", "tur"),
        ("hi", "hin"),
        ("hin", "hin"),
        ("ta", "tam"),
        ("tam", "tam"),
        ("te", "tel"),
        ("tel", "tel"),
        ("kn", "kan"),
        ("kan", "kan"),
        ("ml", "mal"),
        ("mal", "mal"),
        ("bn", "ben"),
        ("ben", "ben"),
        ("mr", "mar"),
        ("mar", "mar"),
        ("pa", "pan"),
        ("pan", "pan"),
        ("gu", "guj"),
        ("guj", "guj"),
        ("ur", "urd"),
        ("urd", "urd"),
        ("nl", "nld"),
        ("nld", "nld"),
        ("dut", "nld"),
        ("pl", "pol"),
        ("pol", "pol"),
        ("fil", "fil"),
        ("tl", "tgl"),
        ("tgl", "tgl"),
        ("id", "ind"),
        ("ind", "ind"),
        ("ms", "msa"),
        ("msa", "msa"),
        ("may", "msa"),
        ("th", "tha"),
        ("tha", "tha"),
        ("vi", "vie"),
        ("vie", "vie"),
        ("sv", "swe"),
        ("swe", "swe"),
        ("no", "nor"),
        ("nor", "nor"),
        ("da", "dan"),
        ("dan", "dan"),
        ("fi", "fin"),
        ("fin", "fin"),
        ("cs", "ces"),
        ("ces", "ces"),
        ("cze", "ces"),
        ("sk", "slk"),
        ("slk", "slk"),
        ("hu", "hun"),
        ("hun", "hun"),
        ("ro", "ron"),
        ("ron", "ron"),
        ("rum", "ron"),
        ("el", "ell"),
        ("ell", "ell"),
        ("gre", "ell"),
        ("he", "heb"),
        ("heb", "heb"),
        ("fa", "fas"),
        ("fas", "fas"),
        ("sw", "swa"),
        ("swa", "swa"),
        ("ha", "hau"),
        ("hau", "hau"),
        ("ca", "cat"),
        ("cat", "cat"),
        ("eu", "eus"),
        ("eus", "eus"),
        ("gl", "glg"),
        ("glg", "glg"),
        ("sr", "srp"),
        ("srp", "srp"),
        ("hr", "hrv"),
        ("hrv", "hrv"),
        ("bs", "bos"),
        ("bos", "bos"),
        ("bg", "bul"),
        ("bul", "bul"),
        ("mk", "mkd"),
        ("mkd", "mkd"),
        ("sq", "sqi"),
        ("sqi", "sqi"),
        ("sl", "slv"),
        ("slv", "slv"),
        ("lt", "lit"),
        ("lit", "lit"),
        ("lv", "lav"),
        ("lav", "lav"),
        ("et", "est"),
        ("est", "est"),
        ("is", "isl"),
        ("isl", "isl"),
        ("ga", "gle"),
        ("gle", "gle"),
        ("cy", "cym"),
        ("cym", "cym"),
        ("af", "afr"),
        ("afr", "afr"),
        ("am", "amh"),
        ("amh", "amh"),
        ("ne", "nep"),
        ("nep", "nep"),
        ("si", "sin"),
        ("sin", "sin"),
        ("my", "mya"),
        ("mya", "mya"),
        ("km", "khm"),
        ("khm", "khm"),
        ("lo", "lao"),
        ("lao", "lao"),
        ("ka", "kat"),
        ("kat", "kat"),
        ("hy", "hye"),
        ("hye", "hye"),
        ("az", "aze"),
        ("aze", "aze"),
        ("kk", "kaz"),
        ("kaz", "kaz"),
        ("uz", "uzb"),
        ("uzb", "uzb"),
        ("mn", "mon"),
        ("mon", "mon"),
    ];
    let normalized = super::language_code(lang).unwrap_or_else(|| lang.trim().to_lowercase());
    TAGS.iter()
        .find(|(alias, _)| *alias == normalized)
        .map(|(_, tag)| (*tag).to_string())
        .unwrap_or_else(|| "und".to_string())
}

fn single_stream_download_args(
    format: &str,
    stream_url: &str,
    referer: &str,
    template: &Path,
    progress_template: &str,
) -> Vec<OsString> {
    let mut args: Vec<OsString> = ["--newline", "--no-colors", "--concurrent-fragments", "4"]
        .into_iter()
        .map(OsString::from)
        .collect();
    let referer = referer.trim();
    if !referer.is_empty() {
        args.push("--referer".into());
        args.push(referer.into());
    }
    args.extend(
        ["--progress-template", progress_template, "-f", format, "-o"]
            .into_iter()
            .map(OsString::from),
    );
    args.push(template.as_os_str().to_owned());
    args.push(stream_url.trim().into());
    args
}

/// yt-dlp arguments to download an extra audio track (audio only).
pub fn audio_only_download_args(
    audio: &PlannedAudio,
    referer: &str,
    template: &Path,
    progress_template: &str,
) -> Vec<OsString> {
    single_stream_download_args(
        &audio.format,
        &audio.stream_url,
        referer,
        template,
        progress_template,
    )
}

/// yt-dlp arguments to download the video-only stream of a separated plan.
pub fn video_only_download_args(
    video: &PlannedVideo,
    referer: &str,
    template: &Path,
    progress_template: &str,
) -> Vec<OsString> {
    single_stream_download_args(
        &video.format,
        &video.stream_url,
        referer,
        template,
        progress_template,
    )
}

fn push_audio_metadata(args: &mut Vec<OsString>, index: usize, lang: &str, label: &str) {
    args.push(format!("-metadata:s:a:{index}").into());
    args.push(format!("language={}", audio_language_tag(lang)).into());
    let label = label.trim();
    if !label.is_empty() {
        args.push(format!("-metadata:s:a:{index}").into());
        args.push(format!("title={label}").into());
    }
}

/// ffmpeg arguments to merge the video from the primary file with every audio track.
pub fn merge_audio_args(inputs: &[MuxInput], output: &Path) -> Vec<OsString> {
    let mut args: Vec<OsString> = ["-y", "-nostdin", "-hide_banner", "-loglevel", "error"]
        .into_iter()
        .map(OsString::from)
        .collect();
    for input in inputs {
        args.push("-i".into());
        args.push(input.path.as_os_str().to_owned());
    }
    args.push("-map".into());
    args.push("0:v:0".into());
    for index in 0..inputs.len() {
        args.push("-map".into());
        args.push(format!("{index}:a:0").into());
    }
    args.push("-c".into());
    args.push("copy".into());
    for (index, input) in inputs.iter().enumerate() {
        push_audio_metadata(&mut args, index, &input.lang, &input.label);
    }
    args.push("-f".into());
    args.push("mp4".into());
    args.push(output.as_os_str().to_owned());
    args
}

/// ffmpeg arguments to merge a video-only input with separately downloaded audio
/// tracks.
pub fn merge_video_audio_args(video: &Path, audios: &[MuxInput], output: &Path) -> Vec<OsString> {
    let mut args: Vec<OsString> = ["-y", "-nostdin", "-hide_banner", "-loglevel", "error"]
        .into_iter()
        .map(OsString::from)
        .collect();
    args.push("-i".into());
    args.push(video.as_os_str().to_owned());
    for audio in audios {
        args.push("-i".into());
        args.push(audio.path.as_os_str().to_owned());
    }
    args.push("-map".into());
    args.push("0:v:0".into());
    for index in 0..audios.len() {
        args.push("-map".into());
        args.push(format!("{}:a:0", index + 1).into());
    }
    args.push("-c".into());
    args.push("copy".into());
    for (index, audio) in audios.iter().enumerate() {
        push_audio_metadata(&mut args, index, &audio.lang, &audio.label);
    }
    args.push("-f".into());
    args.push("mp4".into());
    args.push(output.as_os_str().to_owned());
    args
}

/// Path of the selected subtitle next to the video (`…es.srt`).
pub fn subtitle_path(output: &Path, lang: &str) -> PathBuf {
    output.with_extension(format!("{}.srt", safe_lang(lang)))
}

/// Paths for several subtitles, avoiding filename collisions (`…es.srt`,
/// `…es-2.srt`, …).
pub fn subtitle_paths(output: &Path, tracks: &[SubtitleTrack]) -> Vec<PathBuf> {
    let mut used: HashSet<String> = HashSet::new();
    let mut last_suffix: HashMap<String, u32> = HashMap::new();
    let mut paths = Vec::with_capacity(tracks.len());
    for track in tracks {
        let lang = safe_lang(&track.lang);
        let mut suffix = last_suffix.get(&lang).copied().unwrap_or(1);
        loop {
            let name = if suffix == 1 {
                format!("{lang}.srt")
            } else {
                format!("{lang}-{suffix}.srt")
            };
            let candidate = output.with_extension(name);
            let key = candidate.to_string_lossy().to_lowercase();
            if used.insert(key) {
                last_suffix.insert(lang, suffix);
                paths.push(candidate);
                break;
            }
            suffix += 1;
        }
    }
    paths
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
        video_url,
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
        video_url,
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
        video_url: None,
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
        video_url: None,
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

fn pick_audio<'a>(audios: &'a [FetchedAudio], wanted: &str) -> Option<&'a FetchedAudio> {
    let wanted = wanted.trim();
    if wanted.is_empty() {
        return None;
    }
    audios.iter().find(|audio| {
        audio.label.eq_ignore_ascii_case(wanted) || audio.lang.eq_ignore_ascii_case(wanted)
    })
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
    audios: &[String],
    subtitles: &[SubtitleOption],
    height: u32,
) -> Result<DownloadPlan> {
    let Fetched {
        audios: available_audios,
        subtitles: available_subtitles,
        referer,
        video_url,
    } = fetched;
    let separate_audio = video_url.is_some();
    let requested_audios: Vec<&str> = audios
        .iter()
        .map(String::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .collect();
    let mut selected: Vec<&FetchedAudio> = Vec::new();
    if requested_audios.is_empty() {
        let first = available_audios
            .first()
            .ok_or_else(|| JkError::NotFound("el servidor no ofrece pistas de audio".into()))?;
        selected.push(first);
    } else {
        for wanted in requested_audios {
            let audio = pick_audio(&available_audios, wanted).ok_or_else(|| {
                JkError::NotFound(format!("el audio «{wanted}» ya no está disponible"))
            })?;
            if !selected
                .iter()
                .any(|existing| existing.lang == audio.lang && existing.label == audio.label)
            {
                selected.push(audio);
            }
        }
    }

    let mut planned: Vec<PlannedAudio> = Vec::with_capacity(selected.len());
    for audio in selected {
        let stream_url = audio.url_for(height).ok_or_else(|| {
            JkError::NotFound("el servidor no ofrece URL para la calidad elegida".into())
        })?;
        planned.push(PlannedAudio {
            lang: audio.lang.clone(),
            label: audio.label.clone(),
            stream_url: stream_url.to_string(),
            format: String::new(),
        });
    }
    let mut primary = planned.remove(0);
    primary.format = if separate_audio {
        audio_format_selector(server, Some(&primary.lang))
    } else {
        format_selector(server, height, Some(&primary.lang))
    };
    let extra_audios = planned
        .into_iter()
        .map(|mut audio| {
            audio.format = audio_format_selector(server, Some(&audio.lang));
            audio
        })
        .collect();

    let mut tracks: Vec<SubtitleTrack> = Vec::new();
    for choice in subtitles {
        let track = pick_subtitle(&available_subtitles, choice)
            .cloned()
            .ok_or_else(|| {
                JkError::NotFound(format!(
                    "el subtítulo «{}» ya no está disponible",
                    choice.label
                ))
            })?;
        if !tracks
            .iter()
            .any(|existing| existing.lang == track.lang && existing.label == track.label)
        {
            tracks.push(track);
        }
    }

    let video = video_url.map(|stream_url| PlannedVideo {
        stream_url,
        format: video_format_selector(height),
    });
    Ok(DownloadPlan {
        referer,
        primary,
        extra_audios,
        subtitles: tracks,
        video,
    })
}

/// Resolve fresh stream URLs and yt-dlp selectors for the chosen server, audios,
/// subtitles and height.
#[allow(clippy::too_many_arguments)]
pub async fn resolve(
    client: &JkClient,
    info: &ThugtvInfo,
    season: Option<u32>,
    episode: Option<u32>,
    server: Server,
    audios: &[String],
    subtitles: &[SubtitleOption],
    height: u32,
) -> Result<DownloadPlan> {
    let fetched = fetch_server(client, info, season, episode, server).await?;
    build_plan(server, fetched, audios, subtitles, height)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn falcon_audio() -> FetchedAudio {
        FetchedAudio::single(
            "ru".into(),
            "Рус. Дублированный".into(),
            vec![1080, 720],
            "https://cdn.example/master.m3u8".into(),
        )
    }

    fn fetched() -> Fetched {
        Fetched {
            audios: vec![
                falcon_audio(),
                FetchedAudio::single(
                    "en".into(),
                    "Eng.Original".into(),
                    vec![1080, 720],
                    "https://cdn.example/master.m3u8".into(),
                ),
                FetchedAudio::single(
                    "uk".into(),
                    "Укр. Дубльований".into(),
                    vec![1080, 720],
                    "https://cdn.example/master.m3u8".into(),
                ),
            ],
            subtitles: vec![
                SubtitleTrack {
                    lang: "en".into(),
                    label: "Eng. SDH".into(),
                    url: "https://cdn.example/en-sdh.vtt".into(),
                },
                SubtitleTrack {
                    lang: "es".into(),
                    label: "Español".into(),
                    url: "https://cdn.example/es.vtt".into(),
                },
            ],
            referer: "https://embed.example/".into(),
            video_url: None,
        }
    }

    #[test]
    fn build_plan_selects_multiple_audios_and_subtitles() {
        let plan = build_plan(
            Server::Falcon,
            fetched(),
            &["Eng.Original".into(), "uk".into(), "Eng.Original".into()],
            &[
                SubtitleOption {
                    lang: "es".into(),
                    label: "Español".into(),
                },
                SubtitleOption {
                    lang: "en".into(),
                    label: "Eng. SDH".into(),
                },
                SubtitleOption {
                    lang: "es".into(),
                    label: "Español".into(),
                },
            ],
            1080,
        )
        .unwrap();

        assert_eq!(plan.referer, "https://embed.example/");
        assert_eq!(
            plan.primary,
            PlannedAudio {
                lang: "en".into(),
                label: "Eng.Original".into(),
                stream_url: "https://cdn.example/master.m3u8".into(),
                format: "bv*[height<=1080]+ba[language=en]".into(),
            }
        );
        assert_eq!(
            plan.extra_audios,
            vec![PlannedAudio {
                lang: "uk".into(),
                label: "Укр. Дубльований".into(),
                stream_url: "https://cdn.example/master.m3u8".into(),
                format: "ba[language=uk]".into(),
            }]
        );
        assert_eq!(
            plan.subtitles
                .iter()
                .map(|track| (track.lang.as_str(), track.label.as_str()))
                .collect::<Vec<_>>(),
            [("es", "Español"), ("en", "Eng. SDH")]
        );
    }

    #[test]
    fn build_plan_falls_back_to_first_audio_when_none_chosen() {
        let plan = build_plan(Server::Falcon, fetched(), &[], &[], 720).unwrap();
        assert_eq!(plan.primary.lang, "ru");
        assert_eq!(plan.primary.format, "bv*[height<=720]+ba[language=ru]");
        assert!(plan.extra_audios.is_empty());
        assert!(plan.subtitles.is_empty());

        let plan = build_plan(Server::Falcon, fetched(), &["  ".into()], &[], 720).unwrap();
        assert_eq!(plan.primary.lang, "ru");
    }

    #[test]
    fn build_plan_uses_per_audio_urls_and_audio_only_selectors() {
        let fetched = Fetched {
            audios: vec![
                FetchedAudio {
                    lang: "en".into(),
                    label: "English".into(),
                    heights: vec![720, 480],
                    urls: vec![
                        (Some(720), "https://cdn.example/en-720.m3u8".into()),
                        (Some(480), "https://cdn.example/en-480.m3u8".into()),
                    ],
                },
                FetchedAudio {
                    lang: "ta".into(),
                    label: "Tamil".into(),
                    heights: vec![480],
                    urls: vec![(Some(480), "https://cdn.example/ta-480.m3u8".into())],
                },
            ],
            subtitles: Vec::new(),
            referer: String::new(),
            video_url: None,
        };
        let plan = build_plan(
            Server::Poka,
            fetched,
            &["en".into(), "Tamil".into()],
            &[],
            720,
        )
        .unwrap();
        assert_eq!(plan.primary.stream_url, "https://cdn.example/en-720.m3u8");
        assert_eq!(plan.primary.format, "bv*[height<=720]+ba/b[height<=720]/b");
        assert_eq!(plan.extra_audios.len(), 1);
        assert_eq!(
            plan.extra_audios[0].stream_url,
            "https://cdn.example/ta-480.m3u8"
        );
        assert_eq!(plan.extra_audios[0].format, "ba/b");
    }

    #[test]
    fn build_plan_keeps_separate_velvet_audio_renditions() {
        let fetched = Fetched {
            audios: vec![
                FetchedAudio::single(
                    "en".into(),
                    "English".into(),
                    vec![1080, 720],
                    "https://cdn.example/audio_english.m3u8".into(),
                ),
                FetchedAudio::single(
                    "es".into(),
                    "Spanish".into(),
                    vec![1080, 720],
                    "https://cdn.example/audio_spanish.m3u8".into(),
                ),
            ],
            subtitles: vec![SubtitleTrack {
                lang: "es".into(),
                label: "Spanish".into(),
                url: "https://cdn.example/subtitles_es.m3u8".into(),
            }],
            referer: String::new(),
            video_url: Some("https://cdn.example/master.m3u8".into()),
        };
        let plan = build_plan(
            Server::Velvet,
            fetched,
            &["English".into(), "Spanish".into()],
            &[SubtitleOption {
                lang: "es".into(),
                label: "Spanish".into(),
            }],
            720,
        )
        .unwrap();
        assert_eq!(
            plan.video,
            Some(PlannedVideo {
                stream_url: "https://cdn.example/master.m3u8".into(),
                format: "bv*[height<=720]/bv*".into(),
            })
        );
        assert_eq!(
            plan.primary,
            PlannedAudio {
                lang: "en".into(),
                label: "English".into(),
                stream_url: "https://cdn.example/audio_english.m3u8".into(),
                format: "ba/b".into(),
            }
        );
        assert_eq!(
            plan.extra_audios,
            vec![PlannedAudio {
                lang: "es".into(),
                label: "Spanish".into(),
                stream_url: "https://cdn.example/audio_spanish.m3u8".into(),
                format: "ba/b".into(),
            }]
        );
        assert_eq!(
            plan.subtitles,
            vec![SubtitleTrack {
                lang: "es".into(),
                label: "Spanish".into(),
                url: "https://cdn.example/subtitles_es.m3u8".into(),
            }]
        );
    }

    #[test]
    fn build_plan_rejects_unknown_audios_and_subtitles() {
        let error =
            build_plan(Server::Falcon, fetched(), &["Deutsch".into()], &[], 1080).unwrap_err();
        assert!(
            matches!(error, JkError::NotFound(ref message) if message.contains("Deutsch")),
            "unexpected error: {error:?}"
        );

        let error = build_plan(
            Server::Falcon,
            fetched(),
            &["en".into()],
            &[SubtitleOption {
                lang: "fr".into(),
                label: "Français".into(),
            }],
            1080,
        )
        .unwrap_err();
        assert!(
            matches!(error, JkError::NotFound(ref message) if message.contains("Français")),
            "unexpected error: {error:?}"
        );
    }
}
