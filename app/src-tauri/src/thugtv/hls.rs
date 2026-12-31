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

/// Heights and audio tracks advertised by a master playlist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MasterPlaylist {
    /// Distinct heights, highest first.
    pub heights: Vec<u32>,
    pub audios: Vec<HlsAudio>,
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
    let mut primary_group: Option<String> = None;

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
            if !attr_value(&attributes, "TYPE")
                .is_some_and(|kind| kind.eq_ignore_ascii_case("AUDIO"))
            {
                continue;
            }
            let group = attr_value(&attributes, "GROUP-ID").unwrap_or("");
            if primary_group.is_none() {
                primary_group = Some(group.to_string());
            }
            if primary_group.as_deref() != Some(group) {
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
            audios.push(HlsAudio { lang, name, uri });
        }
    }

    heights.sort_unstable();
    heights.dedup();
    heights.reverse();
    Some(MasterPlaylist { heights, audios })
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
