//! Offline tests for the ThugTV API parser against saved TMDB fixtures.

use std::path::Path;

use remo_lib::jkanime::{JkError, Site};
use remo_lib::thugtv::detail::{
    MediaType, ThugtvRef, canonical_url, parse_movie, parse_season, parse_tv, parse_url,
};
use remo_lib::thugtv::search::{parse_search, search_url};
use remo_lib::thugtv::{falcon, hls, language_code, poka};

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

// ---------------------------------------------------------------- language codes

#[test]
fn language_codes_from_names_labels_and_tags() {
    assert_eq!(language_code("en").as_deref(), Some("en"));
    assert_eq!(language_code("ENG").as_deref(), Some("en"));
    assert_eq!(language_code("English").as_deref(), Some("en"));
    assert_eq!(language_code("Eng.Original").as_deref(), Some("en"));
    assert_eq!(language_code("Рус. Дублированный").as_deref(), Some("ru"));
    assert_eq!(language_code("Укр. Дубльований").as_deref(), Some("uk"));
    assert_eq!(
        language_code("НеЗупиняйПродакшн (укр)").as_deref(),
        Some("uk")
    );
    assert_eq!(language_code("Español").as_deref(), Some("es"));
    assert_eq!(language_code("Audio en español").as_deref(), Some("es"));
    assert_eq!(language_code("Tamil").as_deref(), Some("ta"));
    assert_eq!(language_code("rus0").as_deref(), Some("ru"));
    assert_eq!(language_code("  "), None);
    assert_eq!(language_code("AlexFilm"), None);
}

// ---------------------------------------------------------------- falcon

#[test]
fn falcon_movie_embed_parses_hls_audio_and_subtitles() {
    let media = falcon::parse_movie(&fixture("thugtv-insertunit-movie.html")).unwrap();
    assert_eq!(
        media.hls,
        "https://hye1eaipby4w.interkh.com/12_21_26/12/21/18/BQBE4MSX/3R7VQF43.mp4/master.m3u8?fckz2=a70b2c8a18d801a&ha=9072e9cf02ace7d&hc=5e307e5b0928b11&hi=2b46154f7ccf5d5&ht=bb4b9b889cd92da&hu=752f96fcfb64cca&hui=47e095a19edcfb3&t=1799548871"
    );
    assert_eq!(
        media.audio_names,
        ["Рус. Дублированный", "Укр. Дубльований", "Eng.Original"]
    );
    let labels: Vec<&str> = media
        .subtitles
        .iter()
        .map(|sub| sub.label.as_str())
        .collect();
    assert_eq!(
        labels,
        [
            "Укр. повні",
            "Укр. форсовані",
            "Eng. SDH",
            "Eng. full",
            "Рус. полные",
            "Рус. форсированные"
        ]
    );
    let langs: Vec<&str> = media
        .subtitles
        .iter()
        .map(|sub| sub.lang.as_str())
        .collect();
    assert_eq!(langs, ["uk", "uk", "en", "en", "ru", "ru"]);
    assert!(
        media
            .subtitles
            .iter()
            .all(|sub| sub.url.starts_with("https://hye1eaipby4w.interkh.com/"))
    );
    assert!(
        media
            .subtitles
            .iter()
            .any(|sub| sub.url.contains("4b3fafd0e1.vtt"))
    );
}

#[test]
fn falcon_series_embed_selects_episode() {
    let html = fixture("thugtv-insertunit-tv.html");

    let first = falcon::parse_embed(&html, Some(8), Some(1)).unwrap();
    assert!(first.hls.starts_with(
        "https://hye1eaipby4w.interkh.com/08_03_26/08/03/23/F3N7MJ44/U7LGNWIG.mp4/master.m3u8?"
    ));
    assert_eq!(first.audio_names.len(), 11);
    assert_eq!(first.audio_names[0], "Кравец-Рекордз");
    assert_eq!(first.audio_names[9], "НеЗупиняйПродакшн (укр)");
    assert_eq!(first.audio_names[10], "Eng.Original");
    assert_eq!(first.subtitles.len(), 4);
    assert_eq!(first.subtitles[0].label, "Укр. повні gen.");
    assert_eq!(first.subtitles[2].label, "Eng. SDH");

    let second = falcon::parse_episode(&html, 4, 2).unwrap();
    assert!(second.hls.starts_with(
        "https://hye1eaipby4w.interkh.com/08_21_26/08/21/03/FMENEM6H/ZHSC5YVP.mp4/master.m3u8?"
    ));
    assert_eq!(second.audio_names.len(), 6);
    assert_eq!(second.subtitles.len(), 3);
    assert_eq!(second.subtitles[0].label, "Рус. полные gen.");

    let first_episode = falcon::parse_episode(&html, 1, 1).unwrap();
    assert_eq!(first_episode.audio_names.len(), 7);
    assert_eq!(first_episode.audio_names[5], "ТЕТ (укр)");
    assert!(matches!(
        falcon::parse_episode(&html, 9, 1),
        Err(JkError::NotFound(_))
    ));
    assert!(matches!(
        falcon::parse_episode(&html, 8, 2),
        Err(JkError::NotFound(_))
    ));
}

#[test]
fn falcon_embed_errors_when_source_changed() {
    assert!(matches!(
        falcon::parse_movie("<html><body>nothing</body></html>"),
        Err(JkError::SiteChanged(_))
    ));
    assert!(matches!(
        falcon::parse_movie("makePlayer({ source: { audio: {} } })"),
        Err(JkError::NotFound(_))
    ));
    assert!(matches!(
        falcon::parse_episode("makePlayer({ playlist: {} })", 1, 1),
        Err(JkError::SiteChanged(_))
    ));
    let blocked = r#"makePlayer({ playlist: { seasons: [{"season":1,"blocked":true,"episodes":[{"episode":"1","hls":"https://x/master.m3u8"}]}] } })"#;
    assert!(matches!(
        falcon::parse_episode(blocked, 1, 1),
        Err(JkError::NotFound(_))
    ));
    let missing_copy = r#"makePlayer({ playlist: { seasons: [{"season":1,"episodes":[{"episode":"1","hls":""}]}] } })"#;
    assert!(matches!(
        falcon::parse_episode(missing_copy, 1, 1),
        Err(JkError::NotFound(_))
    ));
    assert_eq!(
        falcon::embed_url(" tt18270542 "),
        "https://api.insertunit.ws/embed/imdb/tt18270542"
    );
}

#[test]
fn falcon_master_matches_audio_names_in_order() {
    let movie = falcon::parse_movie(&fixture("thugtv-insertunit-movie.html")).unwrap();
    let master =
        falcon::parse_master(&fixture("thugtv-falcon-master.m3u8"), &movie.audio_names).unwrap();
    assert_eq!(master.heights, [720, 360]);
    assert_eq!(master.audios.len(), 3);
    assert_eq!(master.audios[0].lang, "ru");
    assert_eq!(master.audios[0].label, "Рус. Дублированный");
    assert_eq!(master.audios[1].lang, "uk");
    assert_eq!(master.audios[1].label, "Укр. Дубльований");
    assert_eq!(master.audios[2].lang, "en");
    assert_eq!(master.audios[2].label, "Eng.Original");
}

#[test]
fn falcon_master_uses_playlist_names_and_rejects_invalid_input() {
    let m3u8 = fixture("thugtv-falcon-master.m3u8");
    let master = falcon::parse_master(&m3u8, &[]).unwrap();
    assert_eq!(master.audios.len(), 3);
    assert_eq!(master.audios[0].label, "rus0");
    assert!(matches!(
        falcon::parse_master("<html>not a playlist</html>", &[]),
        Err(JkError::SiteChanged(_))
    ));
    assert!(matches!(
        falcon::parse_master("#EXTM3U\n#EXTINF:10,\nhttps://x/seg.ts\n", &[]),
        Err(JkError::SiteChanged(_))
    ));
}

// ---------------------------------------------------------------- hls helpers

#[test]
fn hls_duration_sums_extinf_values() {
    let playlist = "#EXTM3U\n#EXT-X-TARGETDURATION:12\n#EXTINF:10.5,\nseg1.ts\n#EXTINF:9.25,title\nseg2.ts\n#EXTINF:0,\nseg3.ts\n";
    let duration = hls::parse_duration(playlist).unwrap();
    assert!((duration - 19.75).abs() < 1e-9);
    assert_eq!(hls::parse_duration("#EXTINF:not-a-number,\nseg.ts"), None);
    assert_eq!(hls::parse_duration("#EXTM3U\n#EXT-X-ENDLIST\n"), None);
}

// ---------------------------------------------------------------- poka

#[test]
fn poka_decrypts_and_filters_allowed_hosts() {
    let tracks = poka::parse_response(&fixture("thugtv-vidrock-movie.json")).unwrap();
    assert_eq!(tracks.len(), 4);
    assert_eq!(tracks[0].lang, "en");
    assert_eq!(tracks[0].label, "English");
    assert_eq!(tracks[0].height, 720);
    assert!(tracks[0].url.starts_with(
        "https://img1.fcxmb.com/hls_mps/17f30b962bf3f2d873e83c3d6b6154a299ed365b/720/index_266.m3u8?"
    ));
    assert_eq!(tracks[1].lang, "hi");
    assert_eq!(tracks[1].height, 720);
    assert_eq!(tracks[2].lang, "ta");
    assert_eq!(tracks[2].height, 720);
    assert_eq!(tracks[3].lang, "te");
    assert_eq!(tracks[3].label, "Telugu");
    assert_eq!(tracks[3].height, 480);
    assert!(
        tracks
            .iter()
            .all(|track| track.url.starts_with("https://img1.fcxmb.com/"))
    );
}

#[test]
fn poka_decrypt_and_url_helpers() {
    assert_eq!(
        poka::api_url(MediaType::Movie, 940009, None, None),
        "https://vidrock.net/api/movie/940009"
    );
    assert_eq!(
        poka::api_url(MediaType::Tv, 1399, Some(1), Some(2)),
        "https://vidrock.net/api/tv/1399/1/2"
    );
    assert_eq!(
        poka::api_url(MediaType::Tv, 1399, None, None),
        "https://vidrock.net/api/tv/1399"
    );
    assert_eq!(poka::decrypt_url(""), None);
    assert_eq!(poka::decrypt_url("not-base64!"), None);
    assert_eq!(poka::decrypt_url("AAAA"), None);
    assert_eq!(
        poka::infer_height("https://img1.fcxmb.com/hls/abc/720/index_266.m3u8?x=1"),
        Some(720)
    );
    assert_eq!(
        poka::infer_height("https://img1.fcxmb.com/hls/abc/480p/index.m3u8"),
        Some(480)
    );
    assert_eq!(
        poka::infer_height("https://img1.fcxmb.com/hls/abc/index.m3u8"),
        None
    );
    assert!(matches!(
        poka::parse_response("not json"),
        Err(JkError::SiteChanged(_))
    ));
    assert!(poka::parse_response("{}").unwrap().is_empty());
}
