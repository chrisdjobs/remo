//! ThugTV: movies and series backed by TMDB JSON returned by the site's API.
//!
//! The `parse_*` helpers are pure so they can be tested against saved fixtures
//! without network access. The async helpers perform the API requests.

pub mod detail;
pub mod direct;
pub mod falcon;
pub mod hls;
pub mod poka;
pub mod resolve;
pub mod search;

use crate::jkanime::{JkClient, JkError, Result};

/// Public API secret used by the site's frontend.
pub const API_SECRET: &str = "v-dsbetnwz";
/// Main origin and fallback origin for API requests.
pub const API_ORIGINS: [&str; 2] = ["https://thugtv.cc", "https://thugtv.st"];

const TMDB_IMAGE_BASE: &str = "https://image.tmdb.org/t/p/";
pub(crate) const POSTER_SIZE: &str = "w500";
pub(crate) const BACKDROP_SIZE: &str = "w780";
pub(crate) const STILL_SIZE: &str = "w300";

/// Build an API URL for one of the ThugTV origins.
pub(crate) fn api_path(origin: &str, path: &str) -> String {
    format!("{origin}/api/{API_SECRET}{path}")
}

/// GET a JSON API path, falling back to the secondary origin.
pub(crate) async fn get_api(client: &JkClient, path: &str) -> Result<String> {
    let mut last = None;
    for origin in API_ORIGINS {
        match client.get_text(&api_path(origin, path), None).await {
            Ok(body) => return Ok(body),
            Err(error) => last = Some(error),
        }
    }
    Err(last.unwrap_or_else(|| JkError::Unavailable("ThugTV no responde".into())))
}

/// Full TMDB image URL for a path such as `/poster.jpg`.
pub(crate) fn tmdb_image(path: Option<&str>, size: &str) -> Option<String> {
    let path = path?.trim();
    if path.is_empty() {
        return None;
    }
    if path.starts_with("http://") || path.starts_with("https://") {
        return Some(path.to_string());
    }
    let path = if path.starts_with('/') {
        path.to_string()
    } else {
        format!("/{path}")
    };
    Some(format!("{TMDB_IMAGE_BASE}{size}{path}"))
}

/// Trimmed non-empty string.
pub(crate) fn non_empty(value: Option<String>) -> Option<String> {
    value
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// TMDB returns 0 for unrated titles; treat that as missing.
pub(crate) fn rating_of(value: Option<f64>) -> Option<f64> {
    value.filter(|rating| rating.is_finite() && *rating > 0.0)
}

/// One-decimal rating label, without a trailing `.0`.
pub(crate) fn rating_label(value: f64) -> String {
    let text = format!("{value:.1}");
    text.strip_suffix(".0").unwrap_or(&text).to_string()
}

/// Year from a TMDB date (`2026-12-02` → `2026`).
pub(crate) fn year_of(date: Option<&str>) -> Option<u32> {
    let date = date?.trim();
    let year = date.get(..4)?;
    year.parse::<u32>().ok()
}

/// One subtitle track advertised by a ThugTV server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitleTrack {
    pub lang: String,
    pub label: String,
    pub url: String,
}

/// Map a language name, label or code to a short ISO 639-1 code.
///
/// The site mixes abbreviations (`Рус.`, `Eng.`), native names (`Español`,
/// `Українська`) and tags (`en`, `eng`). Matching is done per token so a label
/// such as `Eng. SDH - 3` still resolves to `en`.
pub fn language_code(value: &str) -> Option<String> {
    let lower = value.trim().to_lowercase();
    if lower.is_empty() {
        return None;
    }
    let tokens: Vec<String> = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .map(str::to_string)
        .collect();

    // Prefer full language names over short codes ("Audio en español" → es).
    for token in &tokens {
        if let Some(code) = language_name(token) {
            return Some(code.to_string());
        }
    }
    for token in &tokens {
        let candidate = token.trim_end_matches(|c: char| c.is_ascii_digit());
        if let Some(code) = language_name(candidate).or_else(|| language_code_tag(candidate)) {
            return Some(code.to_string());
        }
    }
    None
}

fn language_code_tag(token: &str) -> Option<&'static str> {
    const CODES: &[(&str, &str)] = &[
        ("en", "en"),
        ("eng", "en"),
        ("es", "es"),
        ("spa", "es"),
        ("ru", "ru"),
        ("rus", "ru"),
        ("uk", "uk"),
        ("ukr", "uk"),
        ("fr", "fr"),
        ("fra", "fr"),
        ("fre", "fr"),
        ("de", "de"),
        ("deu", "de"),
        ("ger", "de"),
        ("it", "it"),
        ("ita", "it"),
        ("pt", "pt"),
        ("por", "pt"),
        ("ja", "ja"),
        ("jpn", "ja"),
        ("ko", "ko"),
        ("kor", "ko"),
        ("zh", "zh"),
        ("zho", "zh"),
        ("chi", "zh"),
        ("ar", "ar"),
        ("ara", "ar"),
        ("tr", "tr"),
        ("tur", "tr"),
        ("hi", "hi"),
        ("hin", "hi"),
        ("ta", "ta"),
        ("tam", "ta"),
        ("te", "te"),
        ("tel", "te"),
        ("kn", "kn"),
        ("kan", "kn"),
        ("ml", "ml"),
        ("mal", "ml"),
        ("bn", "bn"),
        ("ben", "bn"),
        ("mr", "mr"),
        ("mar", "mr"),
        ("pa", "pa"),
        ("pan", "pa"),
        ("gu", "gu"),
        ("guj", "gu"),
        ("ur", "ur"),
        ("urd", "ur"),
        ("nl", "nl"),
        ("pl", "pl"),
    ];
    CODES
        .iter()
        .find(|(tag, _)| *tag == token)
        .map(|(_, code)| *code)
}

fn language_name(token: &str) -> Option<&'static str> {
    const NAMES: &[(&str, &str)] = &[
        ("english", "en"),
        ("inglés", "en"),
        ("ingles", "en"),
        ("inglês", "en"),
        ("spanish", "es"),
        ("español", "es"),
        ("espanol", "es"),
        ("castellano", "es"),
        ("latino", "es"),
        ("russian", "ru"),
        ("русский", "ru"),
        ("рус", "ru"),
        ("ukrainian", "uk"),
        ("українська", "uk"),
        ("украинский", "uk"),
        ("укр", "uk"),
        ("french", "fr"),
        ("français", "fr"),
        ("francais", "fr"),
        ("francés", "fr"),
        ("frances", "fr"),
        ("german", "de"),
        ("deutsch", "de"),
        ("alemán", "de"),
        ("aleman", "de"),
        ("italian", "it"),
        ("italiano", "it"),
        ("portuguese", "pt"),
        ("português", "pt"),
        ("portugues", "pt"),
        ("portugués", "pt"),
        ("japanese", "ja"),
        ("日本語", "ja"),
        ("japonés", "ja"),
        ("japones", "ja"),
        ("korean", "ko"),
        ("한국어", "ko"),
        ("coreano", "ko"),
        ("chinese", "zh"),
        ("中文", "zh"),
        ("mandarin", "zh"),
        ("chino", "zh"),
        ("arabic", "ar"),
        ("العربية", "ar"),
        ("árabe", "ar"),
        ("arabe", "ar"),
        ("turkish", "tr"),
        ("türkçe", "tr"),
        ("turco", "tr"),
        ("hindi", "hi"),
        ("हिन्दी", "hi"),
        ("हिंदी", "hi"),
        ("tamil", "ta"),
        ("தமிழ்", "ta"),
        ("telugu", "te"),
        ("తెలుగు", "te"),
        ("kannada", "kn"),
        ("ಕನ್ನಡ", "kn"),
        ("malayalam", "ml"),
        ("മലയാളം", "ml"),
        ("bengali", "bn"),
        ("বাংলা", "bn"),
        ("marathi", "mr"),
        ("मराठी", "mr"),
        ("punjabi", "pa"),
        ("panjabi", "pa"),
        ("ਪੰਜਾਬੀ", "pa"),
        ("gujarati", "gu"),
        ("ગુજરાતી", "gu"),
        ("urdu", "ur"),
        ("اردو", "ur"),
        ("dutch", "nl"),
        ("nederlands", "nl"),
        ("polish", "pl"),
        ("polski", "pl"),
        ("swedish", "sv"),
        ("svenska", "sv"),
        ("norwegian", "no"),
        ("norsk", "no"),
        ("danish", "da"),
        ("dansk", "da"),
        ("finnish", "fi"),
        ("suomi", "fi"),
        ("czech", "cs"),
        ("čeština", "cs"),
        ("greek", "el"),
        ("ελληνικά", "el"),
        ("hebrew", "he"),
        ("עברית", "he"),
        ("indonesian", "id"),
        ("filipino", "fil"),
        ("tagalog", "fil"),
        ("vietnamese", "vi"),
        ("tiếng", "vi"),
        ("thai", "th"),
        ("ไทย", "th"),
        ("persian", "fa"),
        ("farsi", "fa"),
        ("فارسی", "fa"),
        ("romanian", "ro"),
        ("română", "ro"),
        ("hungarian", "hu"),
        ("magyar", "hu"),
        ("croatian", "hr"),
        ("serbian", "sr"),
        ("bulgarian", "bg"),
        ("slovak", "sk"),
        ("slovenian", "sl"),
        ("catalan", "ca"),
        ("basque", "eu"),
        ("galician", "gl"),
    ];
    NAMES
        .iter()
        .find(|(name, _)| *name == token)
        .map(|(_, code)| *code)
}
