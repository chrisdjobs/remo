//! Small HLS helpers shared by the ThugTV servers.

use super::language_code;

/// One audio rendition from a master playlist's primary audio group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HlsAudio {
    pub lang: String,
    pub name: String,
    /// Rendition playlist URI advertised by `EXT-X-MEDIA` (may be relative).
    pub uri: Option<String>,
}

/// One subtitle rendition from a master playlist's primary subtitle group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HlsSubtitle {
    pub lang: String,
    pub name: String,
    /// Rendition playlist URI advertised by `EXT-X-MEDIA` (may be relative).
    pub uri: Option<String>,
}

/// Heights, audio and subtitle tracks advertised by a master playlist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MasterPlaylist {
    /// Distinct heights, highest first.
    pub heights: Vec<u32>,
    pub audios: Vec<HlsAudio>,
    pub subtitles: Vec<HlsSubtitle>,
}

pub(crate) fn parse_attributes(input: &str) -> Vec<(String, String)> {
    let mut attributes = Vec::new();
    let mut rest = input.trim();
    while !rest.is_empty() {
        rest = rest.trim_start_matches(|c: char| c == ',' || c.is_whitespace());
        if rest.is_empty() {
            break;
        }
        let Some(eq) = rest.find('=') else {
            break;
        };
        let key = rest[..eq].trim().to_string();
        if key.is_empty() {
            break;
        }
        rest = rest[eq + 1..].trim_start();
        let value;
        if let Some(after_quote) = rest.strip_prefix('"') {
            let mut escaped = false;
            let mut end = None;
            for (i, ch) in after_quote.char_indices() {
                if escaped {
                    escaped = false;
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == '"' {
                    end = Some(i);
                    break;
                }
            }
            if let Some(end) = end {
                value = after_quote[..end].replace("\\\"", "\"");
                rest = &after_quote[end + 1..];
            } else {
                value = after_quote.to_string();
                rest = "";
            }
        } else {
            let end = rest.find(',').unwrap_or(rest.len());
            value = rest[..end].trim().to_string();
            rest = &rest[end..];
        }
        attributes.push((key, value));
    }
    attributes
}

pub(crate) fn attr_value<'a>(attributes: &'a [(String, String)], key: &str) -> Option<&'a str> {
    attributes
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(key))
        .map(|(_, value)| value.as_str())
}

/// Parse a master playlist. Returns `None` if it is not an `#EXTM3U` document.
pub fn parse_master(m3u8: &str) -> Option<MasterPlaylist> {
    let first = m3u8.lines().map(str::trim).find(|line| !line.is_empty())?;
    if !first.starts_with("#EXTM3U") {
        return None;
    }

    let mut heights = Vec::new();
    let mut audios: Vec<HlsAudio> = Vec::new();
    let mut subtitles: Vec<HlsSubtitle> = Vec::new();
    let mut primary_group: Option<String> = None;
    let mut subtitle_group: Option<String> = None;

    for line in m3u8.lines().map(str::trim) {
        if let Some(rest) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            let attributes = parse_attributes(rest);
            if let Some(resolution) = attr_value(&attributes, "RESOLUTION")
                && let Some((_, height)) = resolution
                    .split_once('x')
                    .or_else(|| resolution.split_once('X'))
                && let Ok(height) = height.trim().parse::<u32>()
                && height > 0
            {
                heights.push(height);
            }
        } else if let Some(rest) = line.strip_prefix("#EXT-X-MEDIA:") {
            let attributes = parse_attributes(rest);
            let kind = attr_value(&attributes, "TYPE").unwrap_or("");
            let is_audio = kind.eq_ignore_ascii_case("AUDIO");
            let is_subtitles = kind.eq_ignore_ascii_case("SUBTITLES");
            if !is_audio && !is_subtitles {
                continue;
            }
            let group = attr_value(&attributes, "GROUP-ID").unwrap_or("");
            let primary = if is_audio {
                &mut primary_group
            } else {
                &mut subtitle_group
            };
            if primary.is_none() {
                *primary = Some(group.to_string());
            }
            if primary.as_deref() != Some(group) {
                continue;
            }
            let raw_lang = attr_value(&attributes, "LANGUAGE").unwrap_or("");
            let name = attr_value(&attributes, "NAME")
                .unwrap_or("")
                .trim()
                .to_string();
            let lang = language_code(raw_lang)
                .or_else(|| language_code(&name))
                .unwrap_or_else(|| raw_lang.trim().to_ascii_lowercase());
            let uri = attr_value(&attributes, "URI")
                .map(str::trim)
                .filter(|uri| !uri.is_empty())
                .map(str::to_string);
            if is_audio {
                audios.push(HlsAudio { lang, name, uri });
            } else {
                subtitles.push(HlsSubtitle { lang, name, uri });
            }
        }
    }

    heights.sort_unstable();
    heights.dedup();
    heights.reverse();
    Some(MasterPlaylist {
        heights,
        audios,
        subtitles,
    })
}

/// Resolve a possibly relative HLS URI against a base URL.
pub fn resolve_uri(base: &str, uri: &str) -> Option<String> {
    let uri = uri.trim();
    if uri.is_empty() {
        return None;
    }
    if let Ok(url) = url::Url::parse(uri) {
        return Some(url.to_string());
    }
    url::Url::parse(base)
        .ok()?
        .join(uri)
        .ok()
        .map(|url| url.to_string())
}

/// Resolve the segment URIs of an HLS media playlist, such as a WebVTT subtitle
/// playlist. Returns `None` when the text is not an `#EXTM3U` playlist.
pub fn parse_segments(m3u8: &str, base: &str) -> Option<Vec<String>> {
    let first = m3u8.lines().map(str::trim).find(|line| !line.is_empty())?;
    if !first.starts_with("#EXTM3U") {
        return None;
    }
    let segments = m3u8
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|uri| resolve_uri(base, uri))
        .collect();
    Some(segments)
}

/// Sum the durations announced by `#EXTINF` lines in a media playlist.
pub fn parse_duration(m3u8: &str) -> Option<f64> {
    let mut total = 0.0;
    let mut found = false;
    for line in m3u8.lines().map(str::trim) {
        let Some(rest) = line.strip_prefix("#EXTINF:") else {
            continue;
        };
        let Some(value) = rest
            .split(',')
            .next()
            .and_then(|value| value.trim().parse::<f64>().ok())
            .filter(|value| value.is_finite() && *value >= 0.0)
        else {
            continue;
        };
        total += value;
        found = true;
    }
    found.then_some(total)
}
