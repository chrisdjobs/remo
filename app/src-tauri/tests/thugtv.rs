//! Offline tests for the ThugTV API parser against saved TMDB fixtures.

use std::path::Path;

use remo_lib::jkanime::{JkClient, JkError, Site};
use remo_lib::thugtv::detail::{
    MediaType, ThugtvInfo, ThugtvRef, canonical_url, parse_movie, parse_season, parse_tv, parse_url,
};
use remo_lib::thugtv::resolve::{
    self, AudioOption, DownloadPlan, PlannedAudio, Server, ServerOptions, SubtitleOption,
};
use remo_lib::thugtv::search::{parse_search, search_url};
use remo_lib::thugtv::{SubtitleTrack, direct, falcon, hls, language_code, poka};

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

// ---------------------------------------------------------------- direct servers

#[test]
fn direct_request_paths() {
    assert_eq!(
        direct::stream_path(MediaType::Movie, 940009, None, None),
        "/stream/movie/940009"
    );
    assert_eq!(
        direct::stream_path(MediaType::Tv, 1399, Some(1), Some(2)),
        "/stream/tv/1399/1/2"
    );
    assert_eq!(
        direct::stream_request_path(MediaType::Movie, 940009, Some(" tt18270542 "), None, None),
        "/stream/movie/940009?imdb=tt18270542"
    );
    assert_eq!(
        direct::stream_request_path(MediaType::Tv, 1399, None, Some(1), Some(1)),
        "/stream/tv/1399/1/1"
    );
    assert_eq!(
        direct::direct_path(
            direct::DirectProvider::Prime,
            MediaType::Movie,
            940009,
            None,
            None
        ),
        "/stream/direct/prime/movie/940009"
    );
    assert_eq!(
        direct::direct_path(
            direct::DirectProvider::Prime,
            MediaType::Tv,
            1399,
            Some(1),
            Some(2)
        ),
        "/stream/direct/prime/tv/1399/1/2"
    );
    assert_eq!(
        direct::direct_path(
            direct::DirectProvider::Knight,
            MediaType::Movie,
            27205,
            None,
            None
        ),
        "/stream/direct/moviebox-edge/movie/27205"
    );
    assert_eq!(
        direct::direct_path(
            direct::DirectProvider::Velvet,
            MediaType::Movie,
            27205,
            None,
            None
        ),
        "/stream/direct/moviebox/movie/27205"
    );
    assert_eq!(
        direct::velvet_source_path(MediaType::Movie, 940009, None, None),
        "movie/940009"
    );
    assert_eq!(
        direct::velvet_source_path(MediaType::Tv, 1399, Some(1), Some(2)),
        "tv/1399/1/2"
    );
    assert_eq!(
        direct::velvet_source_urls(MediaType::Movie, 940009, None, None),
        [
            "https://knight.thugtvrelay.icu/vc/src/movie/940009",
            "https://media2.thugtv.st/api/stream/source/movie/940009",
            "https://media.thugtv.cc/api/stream/source/movie/940009",
        ]
    );
}

#[test]
fn velvet_source_response_parses_ready_and_missing() {
    let movie = direct::parse_direct(&fixture("thugtv-velvet-source-movie.json")).unwrap();
    assert_eq!(
        movie.url,
        "https://knight.thugtvrelay.icu/vc/zslvEbYrrXJb6Q3m5pwiV5/moviebox/movies/tmdb-940009-Ray_Gunn-2026/index.m3u8"
    );
    assert_eq!(movie.video_url, None);
    assert_eq!(movie.quality, None);
    assert!(movie.heights.is_empty());

    let tv = direct::parse_direct(&fixture("thugtv-velvet-source-tv.json")).unwrap();
    assert!(
        tv.url
            .ends_with("/moviebox/tvshows/tmdb-1399-tv/S01E01/index.m3u8")
    );
    assert!(matches!(
        direct::parse_direct(r#"{"status":"unavailable","error":"Not in Velvet catalogue"}"#),
        Err(JkError::NotFound(message)) if message == "Not in Velvet catalogue"
    ));
}

#[test]
fn citadel_stream_parses_movie_and_tv_sources() {
    let movie =
        direct::parse_stream(&fixture("thugtv-stream-movie.json"), MediaType::Movie).unwrap();
    assert!(movie.url.starts_with(
        "https://img1.fcxmb.com/hls_mps/17f30b962bf3f2d873e83c3d6b6154a299ed365b/720/index_266.m3u8?"
    ));
    assert_eq!(movie.quality.as_deref(), Some("720p"));
    assert_eq!(movie.heights, [720, 480]);
    assert_eq!(movie.variants.len(), 2);
    assert_eq!(movie.variants[0].label, "720p");
    assert_eq!(movie.variants[0].height, Some(720));
    assert_eq!(movie.variants[1].label, "480p");
    assert_eq!(movie.variants[1].height, Some(480));
    assert_eq!(
        movie
            .audios
            .iter()
            .map(|audio| (audio.lang.as_str(), audio.label.as_str()))
            .collect::<Vec<_>>(),
        [
            ("en", "English"),
            ("hi", "Hindi"),
            ("ta", "Tamil"),
            ("te", "Telugu")
        ]
    );
    assert!(movie.audios.iter().all(|audio| audio.heights == [720, 480]));
    assert_eq!(movie.subtitles.len(), 1);
    assert_eq!(movie.subtitles[0].lang, "en");
    assert_eq!(movie.subtitles[0].label, "English");
    assert!(movie.subtitles[0].url.ends_with("/English.vtt"));

    let tv = direct::parse_stream(&fixture("thugtv-stream-tv.json"), MediaType::Tv).unwrap();
    assert!(tv.url.starts_with(
        "https://img1.hscow.com/hls_mps/7db09f7d75fb9f4e82e5c94a5c2cbf31eec22c56/720/index_287.m3u8?"
    ));
    assert_eq!(tv.heights, [720, 480]);
    assert_eq!(
        tv.audios
            .iter()
            .map(|audio| audio.lang.as_str())
            .collect::<Vec<_>>(),
        ["en", "hi", "ta", "te", "kn"]
    );
    assert_eq!(tv.subtitles.len(), 1);
    assert!(tv.subtitles[0].url.ends_with("/English_1.vtt"));
}

#[test]
fn citadel_stream_reports_pending_and_missing_copies() {
    assert!(matches!(
        direct::parse_stream(r#"{"sources":[],"pending":true}"#, MediaType::Movie),
        Err(JkError::NotFound(message)) if message.contains("cargando")
    ));
    assert!(matches!(
        direct::parse_stream(r#"{"sources":[],"pending":false}"#, MediaType::Movie),
        Err(JkError::NotFound(_))
    ));
    // A movie response has no TV castle source.
    assert!(matches!(
        direct::parse_stream(&fixture("thugtv-stream-movie.json"), MediaType::Tv),
        Err(JkError::NotFound(_))
    ));
    assert!(matches!(
        direct::parse_stream("{}", MediaType::Movie),
        Err(JkError::SiteChanged(_))
    ));
    assert!(matches!(
        direct::parse_stream("not json", MediaType::Movie),
        Err(JkError::SiteChanged(_))
    ));
    let embed_only =
        r#"{"sources":[{"id":"server-vidly","type":"embed","url":"https://x"}],"pending":false}"#;
    assert!(matches!(
        direct::parse_stream(embed_only, MediaType::Movie),
        Err(JkError::NotFound(_))
    ));
}

#[test]
fn direct_parse_prime_knight_and_velvet_sources() {
    let prime = direct::parse_direct(&fixture("thugtv-prime-movie.json")).unwrap();
    assert!(
        prime
            .url
            .starts_with("https://media2.thugtv.st/api/pv2/direct-media.m3u8?ticket=")
    );
    assert_eq!(prime.quality.as_deref(), Some("Auto"));
    assert!(prime.heights.is_empty());
    assert!(prime.variants.is_empty());
    assert_eq!(prime.audios.len(), 2);
    assert_eq!(prime.audios[0].lang, "en");
    assert_eq!(prime.audios[0].label, "English");
    assert_eq!(prime.audios[0].url, prime.url);
    assert_eq!(prime.audios[1].lang, "ta");
    assert_eq!(prime.audios[1].label, "Tamil");
    assert!(
        prime.audios[1]
            .url
            .starts_with("https://img1.hscow.com/hls/")
    );
    assert!(prime.audios[0].heights.is_empty());
    assert!(prime.subtitles.is_empty());

    let knight = direct::parse_direct(&fixture("thugtv-knight-movie.json")).unwrap();
    assert!(knight.url.starts_with("https://knight.thugtvrelay.icu/kv/"));
    assert_eq!(knight.quality.as_deref(), Some("1080p"));
    assert_eq!(knight.heights, [1080]);
    assert!(knight.variants.is_empty());
    assert!(knight.audios.is_empty());
    assert_eq!(knight.subtitles.len(), 16);
    assert_eq!(
        knight
            .subtitles
            .iter()
            .map(|sub| sub.lang.as_str())
            .collect::<Vec<_>>(),
        [
            "ar", "bn", "en", "es", "fil", "fr", "ha", "hi", "id", "ms", "pa", "pt", "ru", "sw",
            "ur", "zh"
        ]
    );
    assert_eq!(knight.subtitles[2].label, "English");
    assert_eq!(knight.subtitles[3].label, "Español");
    assert!(knight.subtitles.iter().all(|sub| {
        sub.url
            .starts_with("https://media2.thugtv.st/knight/direct-media.png?ticket=")
    }));

    let velvet = direct::parse_direct(&fixture("thugtv-moviebox-movie.json")).unwrap();
    assert!(
        velvet
            .url
            .starts_with("https://media2.thugtv.st/api/stream/direct-media.m3u8?ticket=")
    );
    assert_eq!(velvet.quality.as_deref(), Some("1080p"));
    assert_eq!(velvet.heights, [1080]);
    assert_eq!(velvet.audios.len(), 1);
    assert_eq!(velvet.audios[0].lang, "en");
    assert_eq!(velvet.audios[0].label, "Multi-Audio (Velvet)");
    assert_eq!(velvet.audios[0].url, velvet.url);
    assert_eq!(velvet.audios[0].heights, [1080]);
    assert!(velvet.subtitles.is_empty());
}

#[test]
fn direct_response_statuses_become_provider_messages() {
    for (status, message) in [
        ("unavailable", "No exact web-player title match"),
        (
            "delivery_unavailable",
            "Prime stream is not reachable right now",
        ),
        (
            "upstream_error",
            "Prime is busy right now; try again shortly",
        ),
    ] {
        let json = format!(r#"{{"status":"{status}","error":"{message}"}}"#);
        match direct::parse_direct(&json) {
            Err(JkError::NotFound(found)) => assert_eq!(found, message),
            other => panic!("expected NotFound for {status}, got {other:?}"),
        }
    }
    assert!(matches!(
        direct::parse_direct(r#"{"status":"unavailable"}"#),
        Err(JkError::NotFound(_))
    ));
    assert!(matches!(
        direct::parse_direct(r#"{"status":"ready"}"#),
        Err(JkError::SiteChanged(_))
    ));
    assert!(matches!(
        direct::parse_direct(r#"{"status":"ready","source":{}}"#),
        Err(JkError::SiteChanged(_))
    ));
    assert!(matches!(
        direct::parse_direct("{}"),
        Err(JkError::SiteChanged(_))
    ));
    assert!(matches!(
        direct::parse_direct("not json"),
        Err(JkError::SiteChanged(_))
    ));
}

#[test]
fn direct_http_404_unknown_provider_is_unsupported() {
    let unknown = r#"{"message":"Unknown direct provider","error":"Not Found","statusCode":404}"#;
    match direct::parse_direct_http(404, unknown) {
        Err(JkError::Unsupported(message)) => assert_eq!(message, "Unknown direct provider"),
        other => panic!("expected Unsupported, got {other:?}"),
    }
    assert!(matches!(
        direct::parse_direct_http(404, r#"{"message":"Missing","error":"Not Found"}"#),
        Err(JkError::NotFound(message)) if message == "Missing"
    ));
    assert!(matches!(
        direct::parse_direct_http(404, "<html>no</html>"),
        Err(JkError::NotFound(_))
    ));
    assert!(matches!(
        direct::parse_direct_http(500, "boom"),
        Err(JkError::Unavailable(_))
    ));
    let media = direct::parse_direct_http(200, &fixture("thugtv-prime-movie.json")).unwrap();
    assert_eq!(media.audios.len(), 2);
}

#[test]
fn direct_masters_enrich_heights_and_languages() {
    let master = fixture("thugtv-knight-master.m3u8");
    let mut knight = direct::parse_direct(&fixture("thugtv-knight-movie.json")).unwrap();
    assert_eq!(knight.heights, [1080]);
    assert!(knight.audios.is_empty());
    direct::apply_master(&mut knight, &master).unwrap();
    assert_eq!(knight.heights, [1080]);
    assert_eq!(knight.audios.len(), 1);
    assert_eq!(knight.audios[0].lang, "en");
    assert_eq!(knight.audios[0].label, "English");
    assert_eq!(knight.audios[0].url, knight.url);
    assert_eq!(knight.audios[0].heights, [1080]);

    let mut velvet = direct::parse_direct(&fixture("thugtv-moviebox-movie.json")).unwrap();
    assert_eq!(velvet.audios[0].label, "Multi-Audio (Velvet)");
    direct::apply_master(&mut velvet, &master).unwrap();
    assert_eq!(velvet.audios.len(), 1);
    assert_eq!(velvet.audios[0].label, "English");
    assert_eq!(velvet.audios[0].url, velvet.url);

    // A master without audio renditions keeps the declared audio tracks.
    let video_only = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1000,RESOLUTION=1280x720\n720.m3u8\n";
    let mut velvet = direct::parse_direct(&fixture("thugtv-moviebox-movie.json")).unwrap();
    direct::apply_master(&mut velvet, video_only).unwrap();
    assert_eq!(velvet.heights, [720]);
    assert_eq!(velvet.audios.len(), 1);
    assert_eq!(velvet.audios[0].label, "Multi-Audio (Velvet)");
    assert_eq!(velvet.audios[0].heights, [720]);

    assert!(matches!(
        direct::apply_master(&mut knight, "<html>not a playlist</html>"),
        Err(JkError::SiteChanged(_))
    ));
}

#[test]
fn velvet_master_keeps_audio_rendition_urls() {
    let mut movie = direct::parse_direct(&fixture("thugtv-velvet-source-movie.json")).unwrap();
    let movie_master = movie.url.clone();
    direct::apply_velvet_master(&mut movie, &fixture("thugtv-velvet-master-movie.m3u8")).unwrap();
    assert_eq!(movie.heights, [1080]);
    assert_eq!(movie.video_url.as_deref(), Some(movie_master.as_str()));
    assert_eq!(movie.audios.len(), 19);
    assert_eq!(movie.audios[0].lang, "en");
    assert_eq!(movie.audios[0].label, "English");
    assert!(
        movie.audios[0]
            .url
            .ends_with("/moviebox/movies/tmdb-940009-Ray_Gunn-2026/audio_english.m3u8")
    );
    assert_eq!(movie.audios[0].heights, [1080]);
    let spanish = movie
        .audios
        .iter()
        .find(|audio| audio.label == "Spanish")
        .unwrap();
    assert_eq!(spanish.lang, "es");
    assert!(spanish.url.ends_with("/audio_spanish.m3u8"));
    let filipino = movie
        .audios
        .iter()
        .find(|audio| audio.label == "Filipino (Tagalog)")
        .unwrap();
    assert_eq!(filipino.lang, "fil");
    assert!(filipino.url.ends_with("/audio_filipino.m3u8"));

    assert_eq!(movie.subtitles.len(), 40);
    assert_eq!(movie.subtitles[0].lang, "ar");
    assert_eq!(movie.subtitles[0].label, "Arabic");
    assert!(movie.subtitles[0].url.ends_with("/subtitles_ar.m3u8"));
    let movie_spanish = movie
        .subtitles
        .iter()
        .find(|subtitle| subtitle.label == "Spanish")
        .unwrap();
    assert_eq!(movie_spanish.lang, "es");
    assert!(movie_spanish.url.ends_with("/subtitles_es.m3u8"));
    let latin = movie
        .subtitles
        .iter()
        .find(|subtitle| subtitle.label == "Spanish (Latin America)")
        .unwrap();
    assert_eq!(latin.lang, "es");
    assert!(latin.url.ends_with("/subtitles_es_la.m3u8"));

    let mut tv = direct::parse_direct(&fixture("thugtv-velvet-source-tv.json")).unwrap();
    let tv_master = tv.url.clone();
    direct::apply_velvet_master(&mut tv, &fixture("thugtv-velvet-master-tv.m3u8")).unwrap();
    assert_eq!(tv.heights, [1080, 720, 480]);
    assert_eq!(tv.video_url.as_deref(), Some(tv_master.as_str()));
    assert_eq!(
        tv.audios
            .iter()
            .map(|audio| (audio.lang.as_str(), audio.label.as_str()))
            .collect::<Vec<_>>(),
        [
            ("es", "Spanish"),
            ("ru", "Russian"),
            ("en", "English"),
            ("hi", "Hindi"),
            ("es", "Spanish Latin"),
            ("pt", "Portuguese Brazil"),
        ]
    );
    assert!(
        tv.audios
            .iter()
            .all(|audio| audio.url.ends_with(".m3u8") && audio.url != tv_master)
    );
    assert_eq!(tv.subtitles.len(), 14);
    let tv_spanish = tv
        .subtitles
        .iter()
        .find(|subtitle| subtitle.label == "Spanish")
        .unwrap();
    assert_eq!(tv_spanish.lang, "es");
    assert!(tv_spanish.url.ends_with("/S01E01/subtitles_es.m3u8"));
    let tv_indonesian = tv
        .subtitles
        .iter()
        .find(|subtitle| subtitle.label == "Indonesian")
        .unwrap();
    assert_eq!(tv_indonesian.lang, "id");
}

#[test]
fn velvet_subtitle_playlist_resolves_to_vtt_segment() {
    let playlist = fixture("thugtv-velvet-subtitle-es.m3u8");
    let playlist_url = "https://knight.thugtvrelay.icu/vc/767-nSBzEgF9_t0_0AksuJm/moviebox/movies/tmdb-940009-Ray_Gunn-2026/subtitles_es.m3u8";
    let segments = hls::parse_segments(&playlist, playlist_url).unwrap();
    assert_eq!(
        segments,
        [
            "https://knight.thugtvrelay.icu/vc/NLCr6kpetlvRoNVUtxCzNd/moviebox/movies/tmdb-940009-Ray_Gunn-2026/subtitles_es/sub.vtt"
        ]
    );

    let relative = hls::parse_segments(
        "#EXTM3U\n#EXTINF:10,\nsub.vtt\n#EXT-X-ENDLIST\n",
        playlist_url,
    )
    .unwrap();
    assert_eq!(
        relative,
        [
            "https://knight.thugtvrelay.icu/vc/767-nSBzEgF9_t0_0AksuJm/moviebox/movies/tmdb-940009-Ray_Gunn-2026/sub.vtt"
        ]
    );
    assert_eq!(
        hls::parse_segments("WEBVTT\n\n00:00.000 --> 00:01.000\nHola\n", playlist_url),
        None
    );
}

// ------------------------------------------------------------------ resolve

fn sample_info(media_type: MediaType, imdb_id: Option<&str>) -> ThugtvInfo {
    ThugtvInfo {
        tmdb_id: 940009,
        media_type,
        title: "Ray Gunn".into(),
        year: Some(2026),
        synopsis: String::new(),
        poster: None,
        backdrop: None,
        rating: None,
        duration: None,
        genres: Vec::new(),
        original_language: None,
        imdb_id: imdb_id.map(str::to_string),
        seasons: Vec::new(),
    }
}

#[test]
fn resolve_server_list_labels_and_serde() {
    let slugs: Vec<&str> = Server::ALL.iter().map(|server| server.as_str()).collect();
    assert_eq!(
        slugs,
        ["falcon", "citadel", "prime", "poka", "knight", "velvet"]
    );
    let labels: Vec<&str> = Server::ALL.iter().map(|server| server.label()).collect();
    assert_eq!(
        labels,
        ["Falcon", "Citadel", "Prime", "Poka", "Knight", "Velvet"]
    );
    assert_eq!(Server::from_api(" Falcon "), Some(Server::Falcon));
    assert_eq!(Server::from_api("POKA"), Some(Server::Poka));
    assert_eq!(Server::from_api("moviebox"), None);
    assert_eq!(Server::Knight.to_string(), "Knight");
    assert_eq!(
        serde_json::to_string(&Server::Citadel).unwrap(),
        "\"citadel\""
    );
    assert_eq!(
        serde_json::from_str::<Server>("\"velvet\"").unwrap(),
        Server::Velvet
    );

    let options = ServerOptions {
        server: Server::Falcon,
        audios: vec![AudioOption {
            lang: "es".into(),
            label: "Español".into(),
            heights: vec![1080, 720],
        }],
        subtitles: vec![SubtitleOption {
            lang: "es".into(),
            label: "Español".into(),
        }],
        error: None,
    };
    let json = serde_json::to_value(&options).unwrap();
    assert_eq!(json["server"], "falcon");
    assert_eq!(json["audios"][0]["heights"], serde_json::json!([1080, 720]));
    assert_eq!(json["subtitles"][0]["label"], "Español");
    assert!(json["error"].is_null());
}

#[test]
fn resolve_format_selector_and_download_args() {
    assert_eq!(
        resolve::format_selector(Server::Falcon, 1080, Some("es")),
        "bv*[height<=1080]+ba[language=es]"
    );
    assert_eq!(
        resolve::format_selector(Server::Falcon, 480, Some("")),
        "bv*[height<=480]+ba/b[height<=480]/b"
    );
    for server in [
        Server::Citadel,
        Server::Prime,
        Server::Poka,
        Server::Knight,
        Server::Velvet,
    ] {
        assert_eq!(
            resolve::format_selector(server, 720, Some("en")),
            "bv*[height<=720]+ba/b[height<=720]/b"
        );
    }

    assert_eq!(
        resolve::audio_format_selector(Server::Falcon, Some("es")),
        "ba[language=es]"
    );
    assert_eq!(
        resolve::audio_format_selector(Server::Falcon, Some("")),
        "ba/b"
    );
    for server in [
        Server::Citadel,
        Server::Prime,
        Server::Poka,
        Server::Knight,
        Server::Velvet,
    ] {
        assert_eq!(resolve::audio_format_selector(server, Some("en")), "ba/b");
    }
    assert_eq!(resolve::video_format_selector(720), "bv*[height<=720]/bv*");

    let primary = PlannedAudio {
        lang: "es".into(),
        label: "Español".into(),
        stream_url: "https://cdn.example/master.m3u8".into(),
        format: "bv*[height<=1080]+ba[language=es]".into(),
    };
    let plan = DownloadPlan {
        referer: "https://thugtv.cc/movie/940009".into(),
        primary: primary.clone(),
        extra_audios: vec![PlannedAudio {
            lang: "en".into(),
            label: "English".into(),
            stream_url: "https://cdn.example/audio-en.m3u8".into(),
            format: "ba[language=en]".into(),
        }],
        subtitles: vec![
            SubtitleTrack {
                lang: "es".into(),
                label: "Español".into(),
                url: "https://cdn.example/es.vtt".into(),
            },
            SubtitleTrack {
                lang: "en".into(),
                label: "English".into(),
                url: "https://cdn.example/en.vtt".into(),
            },
        ],
        video: None,
    };
    let template = Path::new("/tmp/Ray Gunn (2026).%(ext)s");
    let template_text = template.to_string_lossy().into_owned();
    let args: Vec<String> = resolve::download_args(&plan, template, "progress")
        .into_iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    assert!(
        args.windows(2)
            .any(|w| w[0] == "--referer" && w[1] == plan.referer)
    );
    assert!(
        args.windows(2)
            .any(|w| w[0] == "-f" && w[1] == primary.format)
    );
    assert!(
        args.windows(2)
            .any(|w| w[0] == "-o" && w[1] == template_text)
    );
    assert!(
        args.windows(2)
            .any(|w| w[0] == "--progress-template" && w[1] == "progress")
    );
    assert_eq!(
        args.last().map(String::as_str),
        Some(primary.stream_url.as_str())
    );
    assert!(args.contains(&"--merge-output-format".to_string()));

    let local = DownloadPlan {
        referer: String::new(),
        ..plan
    };
    let args: Vec<String> = resolve::download_args(&local, template, "progress")
        .into_iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    assert!(!args.iter().any(|arg| arg == "--referer"));
    assert!(!args.iter().any(String::is_empty));
}

#[test]
fn resolve_audio_language_tags() {
    assert_eq!(resolve::audio_language_tag("en"), "eng");
    assert_eq!(resolve::audio_language_tag("ENG"), "eng");
    assert_eq!(resolve::audio_language_tag("es"), "spa");
    assert_eq!(resolve::audio_language_tag("Español"), "spa");
    assert_eq!(resolve::audio_language_tag("ru"), "rus");
    assert_eq!(resolve::audio_language_tag("Рус. Дублированный"), "rus");
    assert_eq!(resolve::audio_language_tag("uk"), "ukr");
    assert_eq!(resolve::audio_language_tag("fil"), "fil");
    assert_eq!(resolve::audio_language_tag("pt-BR"), "por");
    assert_eq!(resolve::audio_language_tag("zh"), "zho");
    assert_eq!(resolve::audio_language_tag("ger"), "deu");
    assert_eq!(resolve::audio_language_tag("deu"), "deu");
    assert_eq!(resolve::audio_language_tag("zz"), "und");
    assert_eq!(resolve::audio_language_tag(""), "und");
}

#[test]
fn resolve_audio_only_download_args() {
    let audio = PlannedAudio {
        lang: "en".into(),
        label: "English".into(),
        stream_url: "https://cdn.example/master.m3u8".into(),
        format: "ba[language=en]".into(),
    };
    let template = Path::new("/tmp/audio-1.%(ext)s");
    let template_text = template.to_string_lossy().into_owned();
    let args: Vec<String> = resolve::audio_only_download_args(
        &audio,
        "https://embed.example/movie",
        template,
        "progress",
    )
    .into_iter()
    .map(|arg| arg.to_string_lossy().into_owned())
    .collect();
    assert_eq!(
        args.iter().take(4).map(String::as_str).collect::<Vec<_>>(),
        ["--newline", "--no-colors", "--concurrent-fragments", "4"]
    );
    assert!(
        args.windows(2)
            .any(|w| w[0] == "--referer" && w[1] == "https://embed.example/movie")
    );
    assert!(
        args.windows(2)
            .any(|w| w[0] == "--progress-template" && w[1] == "progress")
    );
    assert!(
        args.windows(2)
            .any(|w| w[0] == "-f" && w[1] == audio.format)
    );
    assert!(
        args.windows(2)
            .any(|w| w[0] == "-o" && w[1] == template_text)
    );
    assert_eq!(
        args.last().map(String::as_str),
        Some(audio.stream_url.as_str())
    );
    assert!(!args.iter().any(|arg| arg == "--merge-output-format"));

    let args: Vec<String> = resolve::audio_only_download_args(&audio, "  ", template, "progress")
        .into_iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    assert!(!args.iter().any(|arg| arg == "--referer"));
    assert!(!args.iter().any(String::is_empty));
}

#[test]
fn resolve_merge_audio_args() {
    let inputs = vec![
        resolve::MuxInput {
            path: "/tmp/primary.mp4".into(),
            lang: "en".into(),
            label: "English".into(),
        },
        resolve::MuxInput {
            path: "/tmp/audio-1.m4a".into(),
            lang: "es".into(),
            label: "Español".into(),
        },
        resolve::MuxInput {
            path: "/tmp/audio-2.webm".into(),
            lang: "zz".into(),
            label: "  ".into(),
        },
    ];
    let output = Path::new("/library/Ray Gunn (2026)/Ray Gunn (2026).mp4.part");
    let args: Vec<String> = resolve::merge_audio_args(&inputs, output)
        .into_iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let expected: Vec<String> = [
        "-y",
        "-nostdin",
        "-hide_banner",
        "-loglevel",
        "error",
        "-i",
        "/tmp/primary.mp4",
        "-i",
        "/tmp/audio-1.m4a",
        "-i",
        "/tmp/audio-2.webm",
        "-map",
        "0:v:0",
        "-map",
        "0:a:0",
        "-map",
        "1:a:0",
        "-map",
        "2:a:0",
        "-c",
        "copy",
        "-metadata:s:a:0",
        "language=eng",
        "-metadata:s:a:0",
        "title=English",
        "-metadata:s:a:1",
        "language=spa",
        "-metadata:s:a:1",
        "title=Español",
        "-metadata:s:a:2",
        "language=und",
        "-f",
        "mp4",
        "/library/Ray Gunn (2026)/Ray Gunn (2026).mp4.part",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    assert_eq!(args, expected);
}

#[test]
fn resolve_video_only_args_and_merge_with_separate_audios() {
    let video = resolve::PlannedVideo {
        stream_url: "https://cdn.example/master.m3u8".into(),
        format: "bv*[height<=1080]/bv*".into(),
    };
    let template = Path::new("/tmp/video.%(ext)s");
    let template_text = template.to_string_lossy().into_owned();
    let args: Vec<String> = resolve::video_only_download_args(
        &video,
        "https://thugtv.cc/movie/940009",
        template,
        "progress",
    )
    .into_iter()
    .map(|arg| arg.to_string_lossy().into_owned())
    .collect();
    assert_eq!(
        args.iter().take(4).map(String::as_str).collect::<Vec<_>>(),
        ["--newline", "--no-colors", "--concurrent-fragments", "4"]
    );
    assert!(
        args.windows(2)
            .any(|w| w[0] == "--referer" && w[1] == "https://thugtv.cc/movie/940009")
    );
    assert!(
        args.windows(2)
            .any(|w| w[0] == "-f" && w[1] == "bv*[height<=1080]/bv*")
    );
    assert!(
        args.windows(2)
            .any(|w| w[0] == "-o" && w[1] == template_text)
    );
    assert_eq!(
        args.last().map(String::as_str),
        Some(video.stream_url.as_str())
    );

    let audios = vec![
        resolve::MuxInput {
            path: "/tmp/audio-1.mp4".into(),
            lang: "en".into(),
            label: "English".into(),
        },
        resolve::MuxInput {
            path: "/tmp/audio-2.mp4".into(),
            lang: "es".into(),
            label: "Español".into(),
        },
    ];
    let output = Path::new("/library/Ray Gunn (2026)/Ray Gunn (2026).mp4.part");
    let args: Vec<String> =
        resolve::merge_video_audio_args(Path::new("/tmp/video.mp4"), &audios, output)
            .into_iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
    let expected: Vec<String> = [
        "-y",
        "-nostdin",
        "-hide_banner",
        "-loglevel",
        "error",
        "-i",
        "/tmp/video.mp4",
        "-i",
        "/tmp/audio-1.mp4",
        "-i",
        "/tmp/audio-2.mp4",
        "-map",
        "0:v:0",
        "-map",
        "1:a:0",
        "-map",
        "2:a:0",
        "-c",
        "copy",
        "-metadata:s:a:0",
        "language=eng",
        "-metadata:s:a:0",
        "title=English",
        "-metadata:s:a:1",
        "language=spa",
        "-metadata:s:a:1",
        "title=Español",
        "-f",
        "mp4",
        "/library/Ray Gunn (2026)/Ray Gunn (2026).mp4.part",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    assert_eq!(args, expected);
}

#[test]
fn resolve_subtitle_path_and_vtt_to_srt() {
    let output = Path::new("/library/Ray Gunn (2026)/Ray Gunn (2026).mp4");
    assert_eq!(
        resolve::subtitle_path(output, "es"),
        Path::new("/library/Ray Gunn (2026)/Ray Gunn (2026).es.srt")
    );
    assert_eq!(
        resolve::subtitle_path(output, "pt-BR"),
        Path::new("/library/Ray Gunn (2026)/Ray Gunn (2026).pt-BR.srt")
    );
    assert_eq!(
        resolve::subtitle_path(output, "../x y"),
        Path::new("/library/Ray Gunn (2026)/Ray Gunn (2026).xy.srt")
    );
    assert_eq!(
        resolve::subtitle_path(output, ""),
        Path::new("/library/Ray Gunn (2026)/Ray Gunn (2026).und.srt")
    );

    let tracks: Vec<SubtitleTrack> = ["es", "es", "es-2", "", "ES"]
        .into_iter()
        .map(|lang| SubtitleTrack {
            lang: lang.into(),
            label: lang.into(),
            url: format!("https://cdn.example/{lang}.vtt"),
        })
        .collect();
    assert_eq!(
        resolve::subtitle_paths(output, &tracks),
        [
            Path::new("/library/Ray Gunn (2026)/Ray Gunn (2026).es.srt"),
            Path::new("/library/Ray Gunn (2026)/Ray Gunn (2026).es-2.srt"),
            Path::new("/library/Ray Gunn (2026)/Ray Gunn (2026).es-2-2.srt"),
            Path::new("/library/Ray Gunn (2026)/Ray Gunn (2026).und.srt"),
            Path::new("/library/Ray Gunn (2026)/Ray Gunn (2026).ES-3.srt"),
        ]
    );
    assert!(resolve::subtitle_paths(output, &[]).is_empty());

    let vtt = fixture("thugtv-sub-es.vtt");
    let srt = fixture("thugtv-sub-es.srt");
    assert_eq!(resolve::to_srt(&vtt), srt);
    // Already-SRT input is returned unchanged.
    assert_eq!(resolve::to_srt(&srt), srt);
    // Short timestamps and CRLF line endings are normalized as well.
    assert_eq!(
        resolve::to_srt("WEBVTT\r\n\r\n00:01.500 --> 00:02.000\r\nHola\r\n"),
        "1\n00:00:01,500 --> 00:00:02,000\nHola\n"
    );
    // Cue identifiers, notes and style blocks are skipped.
    assert_eq!(
        resolve::to_srt(
            "WEBVTT\n\nSTYLE\n::cue { color: red }\n\nNOTE x\n\ncue-1\n00:00:01.000 --> 00:00:02.000\nTexto\n"
        ),
        "1\n00:00:01,000 --> 00:00:02,000\nTexto\n"
    );
}

#[tokio::test]
async fn resolve_provider_errors_become_options_and_resolve_errors() {
    let client = JkClient::new();

    // Falta IMDb: Falcon no puede buscar el embed y lo reporta como error del servidor.
    let movie = sample_info(MediaType::Movie, None);
    let options = resolve::options(&client, &movie, None, None, Server::Falcon)
        .await
        .unwrap();
    assert_eq!(options.server, Server::Falcon);
    assert!(options.audios.is_empty());
    assert!(options.subtitles.is_empty());
    assert!(
        options
            .error
            .as_deref()
            .is_some_and(|error| error.contains("IMDb"))
    );
    assert!(matches!(
        resolve::resolve(&client, &movie, None, None, Server::Falcon, &[], &[], 1080).await,
        Err(JkError::NotFound(_))
    ));

    // Una serie necesita temporada y episodio antes de consultar al servidor.
    let series = sample_info(MediaType::Tv, Some("tt0944947"));
    for server in Server::ALL {
        let options = resolve::options(&client, &series, None, None, server)
            .await
            .unwrap();
        assert_eq!(options.server, server);
        assert!(
            options.error.is_some(),
            "{server} sin temporada ni episodio"
        );
    }
    assert!(matches!(
        resolve::resolve(
            &client,
            &series,
            None,
            None,
            Server::Citadel,
            &[],
            &[],
            1080
        )
        .await,
        Err(JkError::NotFound(_))
    ));
}

#[test]
fn settings_default_for_thugtv() {
    use remo_lib::settings::Settings;
    let old = r#"{"library_dir":"/mnt/media/Anime","jellyfin_layout":false}"#;
    let s = serde_json::from_str::<Settings>(old).unwrap().sanitized();
    let tv = s.source(Site::Thugtv);
    assert!(tv.enabled);
    assert_eq!(tv.library_dir, Path::new("/mnt/media/ThugTV"));
    assert!(tv.jellyfin_layout);
}
