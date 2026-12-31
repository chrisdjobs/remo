//! Offline tests for the ThugTV API parser against saved TMDB fixtures.

use std::path::Path;

use remo_lib::jkanime::{JkError, Site};
use remo_lib::thugtv::detail::{
    MediaType, ThugtvRef, canonical_url, parse_movie, parse_season, parse_tv, parse_url,
};
use remo_lib::thugtv::search::{parse_search, search_url};

fn fixture(name: &str) -> String {
    std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name),
    )
    .unwrap_or_else(|e| panic!("fixture {name}: {e}"))
}

// ---------------------------------------------------------------- site / URLs

#[test]
fn site_from_url() {
    assert_eq!(
        Site::from_url("https://thugtv.cc/movie/940009"),
        Some(Site::Thugtv)
    );
    assert_eq!(Site::from_url("https://www.thugtv.cc/"), Some(Site::Thugtv));
    assert_eq!(
        Site::from_url("https://thugtv.st/tv/1399"),
        Some(Site::Thugtv)
    );
    assert_eq!(Site::Thugtv.base_url(), "https://thugtv.cc");
    assert_eq!(serde_json::to_string(&Site::Thugtv).unwrap(), "\"thugtv\"");
    assert_eq!(Site::from_url("https://example.com/"), None);
}

#[test]
fn search_url_encodes_query_and_page() {
    assert_eq!(
        search_url("Ray Gunn", 1),
        "https://thugtv.cc/api/v-dsbetnwz/tmdb/search?q=Ray+Gunn&page=1"
    );
    assert_eq!(
        search_url("Ray Gunn", 2),
        "https://thugtv.cc/api/v-dsbetnwz/tmdb/search?q=Ray+Gunn&page=2"
    );
}

#[test]
fn parse_canonical_urls() {
    assert_eq!(
        parse_url("https://thugtv.cc/movie/940009"),
        Some(ThugtvRef {
            media_type: MediaType::Movie,
            tmdb_id: 940009,
        })
    );
    assert_eq!(
        parse_url("https://thugtv.st/tv/1399/?x=1#frag"),
        Some(ThugtvRef {
            media_type: MediaType::Tv,
            tmdb_id: 1399,
        })
    );
    assert_eq!(
        canonical_url(MediaType::Tv, 1399),
        "https://thugtv.cc/tv/1399"
    );
    assert_eq!(
        canonical_url(MediaType::Movie, 940009),
        "https://thugtv.cc/movie/940009"
    );
    assert!(parse_url("https://example.com/movie/940009").is_none());
    assert!(parse_url("https://thugtv.cc/movie/abc").is_none());
    assert!(parse_url("https://thugtv.cc/person/123").is_none());
    assert!(parse_url("https://thugtv.cc/movie/940009/extra").is_none());
    assert!(parse_url("not a url").is_none());
}

// ---------------------------------------------------------------- search

#[test]
fn search_parses_movies_and_series() {
    let results = parse_search(&fixture("thugtv-search.json")).unwrap();
    assert_eq!(results.len(), 2);

    let movie = &results[0];
    assert_eq!(movie.source, Site::Thugtv);
    assert_eq!(movie.title, "Ray Gunn");
    assert_eq!(movie.url, "https://thugtv.cc/movie/940009");
    assert_eq!(
        movie.image.as_deref(),
        Some("https://image.tmdb.org/t/p/w500/rpP29aOKpHy1FhX8OZQdUICEs2j.jpg")
    );
    assert_eq!(movie.kind.as_deref(), Some("Película"));
    assert_eq!(movie.status.as_deref(), Some("2026 · 7.8"));

    let series = &results[1];
    assert_eq!(series.source, Site::Thugtv);
    assert_eq!(series.title, "Game of Thrones");
    assert_eq!(series.url, "https://thugtv.cc/tv/1399");
    assert_eq!(
        series.image.as_deref(),
        Some("https://image.tmdb.org/t/p/w500/1XS1oqL89opfnbLl8WnZY1O1uJx.jpg")
    );
    assert_eq!(series.kind.as_deref(), Some("Serie"));
    assert_eq!(series.status.as_deref(), Some("2011 · 8.5"));
}

#[test]
fn search_discards_non_movie_and_tv_items() {
    let json = r#"[
        {"media_type":"person","id":1,"name":"Someone"},
        {"media_type":"collection","id":2,"name":"Saga"},
        {"media_type":"movie","id":0,"title":"No id"},
        {"media_type":"movie","id":3,"title":"  "},
        {"media_type":"movie","id":4,"title":"Unrated","poster_path":null,"release_date":"2020-01-01","vote_average":0},
        {"media_type":"tv","id":5,"name":"A Series","first_air_date":"","vote_average":8.0}
    ]"#;
    let results = parse_search(json).unwrap();
    assert_eq!(results.len(), 2);
    assert_eq!(results[0].title, "Unrated");
    assert_eq!(results[0].image, None);
    assert_eq!(results[0].status.as_deref(), Some("2020"));
    assert_eq!(results[1].title, "A Series");
    assert_eq!(results[1].kind.as_deref(), Some("Serie"));
    assert_eq!(results[1].status.as_deref(), Some("8"));
}

#[test]
fn search_handles_empty_and_invalid_json() {
    assert!(parse_search("[]").unwrap().is_empty());
    assert!(matches!(
        parse_search("not json"),
        Err(JkError::SiteChanged(_))
    ));
    assert!(matches!(
        parse_search("<html></html>"),
        Err(JkError::SiteChanged(_))
    ));
}

// ---------------------------------------------------------------- movie detail

#[test]
fn movie_detail_fields() {
    let info = parse_movie(&fixture("thugtv-movie.json")).unwrap();
    assert_eq!(info.tmdb_id, 940009);
    assert_eq!(info.media_type, MediaType::Movie);
    assert_eq!(info.title, "Ray Gunn");
    assert_eq!(info.year, Some(2026));
    assert!(info.synopsis.starts_with("In Metropia"));
    assert_eq!(
        info.poster.as_deref(),
        Some("https://image.tmdb.org/t/p/w500/rpP29aOKpHy1FhX8OZQdUICEs2j.jpg")
    );
    assert_eq!(
        info.backdrop.as_deref(),
        Some("https://image.tmdb.org/t/p/w780/16Ofd22lSAlOxnKPffIuJiUrBm.jpg")
    );
    assert_eq!(info.rating, Some(7.858));
    assert_eq!(info.duration, Some(120));
    assert_eq!(
        info.genres,
        ["Animation", "Science Fiction", "Crime", "Mystery"]
    );
    assert_eq!(info.original_language.as_deref(), Some("en"));
    assert_eq!(info.imdb_id.as_deref(), Some("tt18270542"));
    assert!(info.seasons.is_empty());
}

#[test]
fn movie_detail_optional_fields() {
    let info = parse_movie(r#"{"id":42,"title":"Solo"}"#).unwrap();
    assert_eq!(info.tmdb_id, 42);
    assert_eq!(info.title, "Solo");
    assert_eq!(info.year, None);
    assert_eq!(info.synopsis, "");
    assert_eq!(info.poster, None);
    assert_eq!(info.backdrop, None);
    assert_eq!(info.rating, None);
    assert_eq!(info.duration, None);
    assert!(info.genres.is_empty());
    assert_eq!(info.original_language, None);
    assert_eq!(info.imdb_id, None);
    assert!(matches!(
        parse_movie(r#"{"id":42}"#),
        Err(JkError::SiteChanged(_))
    ));
    assert!(matches!(
        parse_movie("not json"),
        Err(JkError::SiteChanged(_))
    ));
}

// ---------------------------------------------------------------- series detail

#[test]
fn tv_detail_fields_and_seasons() {
    let info = parse_tv(&fixture("thugtv-tv.json")).unwrap();
    assert_eq!(info.tmdb_id, 1399);
    assert_eq!(info.media_type, MediaType::Tv);
    assert_eq!(info.title, "Game of Thrones");
    assert_eq!(info.year, Some(2011));
    assert!(info.synopsis.starts_with("Seven noble families"));
    assert_eq!(
        info.poster.as_deref(),
        Some("https://image.tmdb.org/t/p/w500/1XS1oqL89opfnbLl8WnZY1O1uJx.jpg")
    );
    assert_eq!(
        info.backdrop.as_deref(),
        Some("https://image.tmdb.org/t/p/w780/zZqpAXxVSBtxV9qPBcscfXBcL2w.jpg")
    );
    assert_eq!(info.rating, Some(8.477));
    assert_eq!(info.duration, None);
    assert_eq!(
        info.genres,
        ["Sci-Fi & Fantasy", "Drama", "Action & Adventure"]
    );
    assert_eq!(info.original_language.as_deref(), Some("en"));
    assert_eq!(info.imdb_id.as_deref(), Some("tt0944947"));

    // Specials (season 0) are excluded; the rest stay ordered by season number.
    assert_eq!(info.seasons.len(), 8);
    assert_eq!(info.seasons[0].season_number, 1);
    assert_eq!(info.seasons[0].name, "Season 1");
    assert_eq!(info.seasons[0].episode_count, 10);
    assert_eq!(info.seasons[0].air_date.as_deref(), Some("2011-04-17"));
    assert_eq!(info.seasons[7].season_number, 8);
    assert!(info.seasons.iter().all(|s| s.season_number != 0));
    assert!(matches!(
        parse_tv(r#"{"id":1,"name":"No seasons"}"#),
        Ok(info) if info.seasons.is_empty()
    ));
}

#[test]
fn tv_detail_sorts_seasons_and_falls_back_to_season_name() {
    let json = r#"{
        "id": 7,
        "name": "Serie",
        "seasons": [
            {"season_number": 0, "name": "Especiales", "episode_count": 2},
            {"season_number": 2, "episode_count": 3},
            {"season_number": 1, "name": "Temporada 1", "episode_count": 4}
        ]
    }"#;
    let info = parse_tv(json).unwrap();
    assert_eq!(info.seasons.len(), 2);
    assert_eq!(info.seasons[0].season_number, 1);
    assert_eq!(info.seasons[0].name, "Temporada 1");
    assert_eq!(info.seasons[1].season_number, 2);
    assert_eq!(info.seasons[1].name, "Temporada 2");
    assert_eq!(info.seasons[1].episode_count, 3);
    assert!(matches!(
        parse_tv(r#"{"id":7}"#),
        Err(JkError::SiteChanged(_))
    ));
}

// ---------------------------------------------------------------- season episodes

#[test]
fn season_parses_episodes() {
    let episodes = parse_season(&fixture("thugtv-season1.json")).unwrap();
    assert_eq!(episodes.len(), 10);
    let first = &episodes[0];
    assert_eq!(first.episode_number, 1);
    assert_eq!(first.title, "Winter Is Coming");
    assert!(first.overview.starts_with("Jon Arryn"));
    assert_eq!(first.air_date.as_deref(), Some("2011-04-17"));
    assert_eq!(first.runtime, Some(62));
    assert_eq!(
        first.image.as_deref(),
        Some("https://image.tmdb.org/t/p/w300/9hGF3WUkBf7cSjMg0cdMDHJkByd.jpg")
    );
    assert_eq!(first.rating, Some(8.183));
    assert_eq!(
        episodes
            .iter()
            .map(|e| e.episode_number)
            .collect::<Vec<_>>(),
        (1..=10).collect::<Vec<_>>()
    );
}

#[test]
fn season_optional_fields_and_errors() {
    let episodes = parse_season(
        r#"{"episodes":[
            {"episode_number":2,"name":"Dos","still_path":null,"vote_average":0},
            {"episode_number":1}
        ]}"#,
    )
    .unwrap();
    assert_eq!(episodes.len(), 2);
    assert_eq!(episodes[0].episode_number, 1);
    assert_eq!(episodes[0].title, "Episodio 1");
    assert_eq!(episodes[0].overview, "");
    assert_eq!(episodes[0].image, None);
    assert_eq!(episodes[1].title, "Dos");
    assert_eq!(episodes[1].rating, None);
    assert!(matches!(
        parse_season(r#"{"episodes":[]}"#),
        Ok(episodes) if episodes.is_empty()
    ));
    assert!(matches!(parse_season("{}"), Err(JkError::SiteChanged(_))));
    assert!(matches!(
        parse_season("not json"),
        Err(JkError::SiteChanged(_))
    ));
}
