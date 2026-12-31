//! ThugTV: movies and series backed by TMDB JSON returned by the site's API.
//!
//! The `parse_*` helpers are pure so they can be tested against saved fixtures
//! without network access. The async helpers perform the API requests.

pub mod detail;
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
