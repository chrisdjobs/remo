//! Search through ThugTV's TMDB proxy.

use serde::Deserialize;

use super::detail::{MediaType, canonical_url};
use super::{
    POSTER_SIZE, api_path, get_api, non_empty, rating_label, rating_of, tmdb_image, year_of,
};
use crate::jkanime::search::SearchResult;
use crate::jkanime::{JkClient, JkError, Result, Site};

#[derive(Deserialize)]
struct ApiSearchItem {
    id: Option<u64>,
    media_type: Option<String>,
    title: Option<String>,
    name: Option<String>,
    poster_path: Option<String>,
    release_date: Option<String>,
    first_air_date: Option<String>,
    vote_average: Option<f64>,
}

fn query_string(query: &str, page: u32) -> String {
    let page = page.max(1).to_string();
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("q", query.trim())
        .append_pair("page", &page)
        .finish();
    format!("?{query}")
}

pub fn search_url(query: &str, page: u32) -> String {
    format!(
        "{}{}",
        api_path(Site::Thugtv.base_url(), "/tmdb/search"),
        query_string(query, page)
    )
}

fn result_from_item(item: ApiSearchItem) -> Option<SearchResult> {
    let media_type = MediaType::from_api(item.media_type.as_deref()?)?;
    let tmdb_id = item.id.filter(|id| *id > 0)?;
    let raw_title = match media_type {
        MediaType::Movie => item.title,
        MediaType::Tv => item.name,
    };
    let title = non_empty(raw_title)?;
    let date = match media_type {
        MediaType::Movie => item.release_date,
        MediaType::Tv => item.first_air_date,
    };
    let year = year_of(date.as_deref());
    let rating = rating_of(item.vote_average);
    let status = match (year, rating) {
        (Some(year), Some(rating)) => Some(format!("{year} · {}", rating_label(rating))),
        (Some(year), None) => Some(year.to_string()),
        (None, Some(rating)) => Some(rating_label(rating)),
        (None, None) => None,
    };
    Some(SearchResult {
        source: Site::Thugtv,
        title,
        url: canonical_url(media_type, tmdb_id),
        image: tmdb_image(item.poster_path.as_deref(), POSTER_SIZE),
        kind: Some(media_type.label().to_string()),
        status,
    })
}

/// Parse TMDB search results, keeping only movies and series.
pub fn parse_search(json: &str) -> Result<Vec<SearchResult>> {
    let items: Vec<ApiSearchItem> = serde_json::from_str(json)
        .map_err(|e| JkError::SiteChanged(format!("respuesta de búsqueda inválida: {e}")))?;
    Ok(items.into_iter().filter_map(result_from_item).collect())
}

/// Search movies and series. An empty query returns no results without a request.
pub async fn search(client: &JkClient, query: &str, page: u32) -> Result<Vec<SearchResult>> {
    if query.trim().is_empty() {
        return Ok(Vec::new());
    }
    let path = format!("/tmdb/search{}", query_string(query, page));
    let body = get_api(client, &path).await?;
    parse_search(&body)
}
