//! Movie and series details, seasons and episodes from ThugTV's TMDB API.

use serde::{Deserialize, Serialize};

use super::{
    BACKDROP_SIZE, POSTER_SIZE, STILL_SIZE, get_api, non_empty, rating_of, tmdb_image, year_of,
};
use crate::jkanime::{JkClient, JkError, Result, Site};

/// Canonical media type used by TMDB and ThugTV.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaType {
    Movie,
    Tv,
}

impl MediaType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Movie => "movie",
            Self::Tv => "tv",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Movie => "Película",
            Self::Tv => "Serie",
        }
    }

    pub fn from_api(value: &str) -> Option<Self> {
        match value.trim() {
            "movie" => Some(Self::Movie),
            "tv" => Some(Self::Tv),
            _ => None,
        }
    }
}

/// A season listed in the series details (specials are excluded).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThugtvSeason {
    pub season_number: u32,
    pub name: String,
    pub episode_count: u32,
    pub air_date: Option<String>,
}

/// One episode of a season.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThugtvEpisode {
    pub episode_number: u32,
    pub title: String,
    pub overview: String,
    pub air_date: Option<String>,
    pub runtime: Option<u32>,
    pub image: Option<String>,
    pub rating: Option<f64>,
}

/// Details of a movie or a series.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThugtvInfo {
    pub tmdb_id: u64,
    pub media_type: MediaType,
    pub title: String,
    pub year: Option<u32>,
    pub synopsis: String,
    pub poster: Option<String>,
    pub backdrop: Option<String>,
    pub rating: Option<f64>,
    /// Runtime in minutes (average episode runtime for series).
    pub duration: Option<u32>,
    pub genres: Vec<String>,
    pub original_language: Option<String>,
    pub imdb_id: Option<String>,
    pub seasons: Vec<ThugtvSeason>,
}

/// Media type and TMDB id parsed from a canonical ThugTV URL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThugtvRef {
    pub media_type: MediaType,
    pub tmdb_id: u64,
}

/// Canonical public URL for a movie or series.
pub fn canonical_url(media_type: MediaType, tmdb_id: u64) -> String {
    format!(
        "{}/{}/{}",
        Site::Thugtv.base_url(),
        media_type.as_str(),
        tmdb_id
    )
}

/// Parse `https://thugtv.cc/movie/<id>` or `/tv/<id>` (also on `thugtv.st`).
pub fn parse_url(url: &str) -> Option<ThugtvRef> {
    let parsed = url::Url::parse(url.trim()).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host);
    if !matches!(host, "thugtv.cc" | "thugtv.st") {
        return None;
    }
    let segments: Vec<&str> = parsed
        .path_segments()?
        .filter(|segment| !segment.is_empty())
        .collect();
    if segments.len() != 2 {
        return None;
    }
    let media_type = MediaType::from_api(segments[0])?;
    let tmdb_id = segments[1].parse::<u64>().ok().filter(|id| *id > 0)?;
    Some(ThugtvRef {
        media_type,
        tmdb_id,
    })
}

#[derive(Deserialize)]
struct ApiGenre {
    name: Option<String>,
}

#[derive(Deserialize)]
struct ApiExternalIds {
    imdb_id: Option<String>,
}

#[derive(Deserialize)]
struct ApiMovie {
    id: u64,
    title: Option<String>,
    overview: Option<String>,
    release_date: Option<String>,
    runtime: Option<u32>,
    genres: Option<Vec<ApiGenre>>,
    poster_path: Option<String>,
    backdrop_path: Option<String>,
    vote_average: Option<f64>,
    original_language: Option<String>,
    imdb_id: Option<String>,
    external_ids: Option<ApiExternalIds>,
}

#[derive(Deserialize)]
struct ApiSeason {
    season_number: Option<u32>,
    name: Option<String>,
    episode_count: Option<u32>,
    air_date: Option<String>,
}

#[derive(Deserialize)]
struct ApiTv {
    id: u64,
    name: Option<String>,
    overview: Option<String>,
    first_air_date: Option<String>,
    #[serde(default)]
    episode_run_time: Vec<u32>,
    genres: Option<Vec<ApiGenre>>,
    poster_path: Option<String>,
    backdrop_path: Option<String>,
    vote_average: Option<f64>,
    original_language: Option<String>,
    imdb_id: Option<String>,
    external_ids: Option<ApiExternalIds>,
    seasons: Option<Vec<ApiSeason>>,
}

#[derive(Deserialize)]
struct ApiSeasonDetail {
    episodes: Vec<ApiEpisode>,
}

#[derive(Deserialize)]
struct ApiEpisode {
    episode_number: Option<u32>,
    name: Option<String>,
    overview: Option<String>,
    air_date: Option<String>,
    runtime: Option<u32>,
    still_path: Option<String>,
    vote_average: Option<f64>,
}

fn genre_names(genres: Option<Vec<ApiGenre>>) -> Vec<String> {
    genres
        .unwrap_or_default()
        .into_iter()
        .filter_map(|genre| non_empty(genre.name))
        .collect()
}

fn imdb_id(direct: Option<String>, external: Option<ApiExternalIds>) -> Option<String> {
    non_empty(direct).or_else(|| external.and_then(|ext| non_empty(ext.imdb_id)))
}

fn synopsis(overview: Option<String>) -> String {
    overview.unwrap_or_default().trim().to_string()
}

fn invalid_detail(kind: &str, error: serde_json::Error) -> JkError {
    JkError::SiteChanged(format!("respuesta de {kind} inválida: {error}"))
}

/// Parse a TMDB movie response.
pub fn parse_movie(json: &str) -> Result<ThugtvInfo> {
    let movie: ApiMovie = serde_json::from_str(json).map_err(|e| invalid_detail("película", e))?;
    let title = non_empty(movie.title)
        .ok_or_else(|| JkError::SiteChanged("la ficha de la película no tiene título".into()))?;
    Ok(ThugtvInfo {
        tmdb_id: movie.id,
        media_type: MediaType::Movie,
        title,
        year: year_of(movie.release_date.as_deref()),
        synopsis: synopsis(movie.overview),
        poster: tmdb_image(movie.poster_path.as_deref(), POSTER_SIZE),
        backdrop: tmdb_image(movie.backdrop_path.as_deref(), BACKDROP_SIZE),
        rating: rating_of(movie.vote_average),
        duration: movie.runtime.filter(|minutes| *minutes > 0),
        genres: genre_names(movie.genres),
        original_language: non_empty(movie.original_language),
        imdb_id: imdb_id(movie.imdb_id, movie.external_ids),
        seasons: Vec::new(),
    })
}

/// Parse a TMDB series response, excluding specials (season 0).
pub fn parse_tv(json: &str) -> Result<ThugtvInfo> {
    let tv: ApiTv = serde_json::from_str(json).map_err(|e| invalid_detail("serie", e))?;
    let title = non_empty(tv.name)
        .ok_or_else(|| JkError::SiteChanged("la ficha de la serie no tiene título".into()))?;
    let mut seasons: Vec<ThugtvSeason> = tv
        .seasons
        .unwrap_or_default()
        .into_iter()
        .filter_map(|season| {
            let number = season.season_number?;
            if number == 0 {
                return None;
            }
            Some(ThugtvSeason {
                season_number: number,
                name: non_empty(season.name).unwrap_or_else(|| format!("Temporada {number}")),
                episode_count: season.episode_count.unwrap_or(0),
                air_date: non_empty(season.air_date),
            })
        })
        .collect();
    seasons.sort_by_key(|season| season.season_number);
    Ok(ThugtvInfo {
        tmdb_id: tv.id,
        media_type: MediaType::Tv,
        title,
        year: year_of(tv.first_air_date.as_deref()),
        synopsis: synopsis(tv.overview),
        poster: tmdb_image(tv.poster_path.as_deref(), POSTER_SIZE),
        backdrop: tmdb_image(tv.backdrop_path.as_deref(), BACKDROP_SIZE),
        rating: rating_of(tv.vote_average),
        duration: tv.episode_run_time.into_iter().find(|minutes| *minutes > 0),
        genres: genre_names(tv.genres),
        original_language: non_empty(tv.original_language),
        imdb_id: imdb_id(tv.imdb_id, tv.external_ids),
        seasons,
    })
}

/// Parse a TMDB season response into its episodes.
pub fn parse_season(json: &str) -> Result<Vec<ThugtvEpisode>> {
    let season: ApiSeasonDetail =
        serde_json::from_str(json).map_err(|e| invalid_detail("temporada", e))?;
    let mut episodes: Vec<ThugtvEpisode> = season
        .episodes
        .into_iter()
        .filter_map(|episode| {
            let number = episode.episode_number?;
            Some(ThugtvEpisode {
                episode_number: number,
                title: non_empty(episode.name).unwrap_or_else(|| format!("Episodio {number}")),
                overview: synopsis(episode.overview),
                air_date: non_empty(episode.air_date),
                runtime: episode.runtime.filter(|minutes| *minutes > 0),
                image: tmdb_image(episode.still_path.as_deref(), STILL_SIZE),
                rating: rating_of(episode.vote_average),
            })
        })
        .collect();
    episodes.sort_by_key(|episode| episode.episode_number);
    Ok(episodes)
}

fn parse_ref(url: &str) -> Result<ThugtvRef> {
    parse_url(url).ok_or_else(|| JkError::NotFound(format!("no es una URL de ThugTV: {url}")))
}

/// Fetch movie or series details from its canonical URL.
pub async fn fetch_info(client: &JkClient, url: &str) -> Result<ThugtvInfo> {
    let reference = parse_ref(url)?;
    let path = format!(
        "/tmdb/{}/{}",
        reference.media_type.as_str(),
        reference.tmdb_id
    );
    let body = get_api(client, &path).await?;
    match reference.media_type {
        MediaType::Movie => parse_movie(&body),
        MediaType::Tv => parse_tv(&body),
    }
}

/// Fetch the episodes of one season of a series.
pub async fn fetch_season(client: &JkClient, url: &str, season: u32) -> Result<Vec<ThugtvEpisode>> {
    let reference = parse_ref(url)?;
    if reference.media_type != MediaType::Tv {
        return Err(JkError::NotFound(format!(
            "la URL no es de una serie de ThugTV: {url}"
        )));
    }
    let body = get_api(
        client,
        &format!("/tmdb/tv/{}/season/{season}", reference.tmdb_id),
    )
    .await?;
    parse_season(&body)
}
