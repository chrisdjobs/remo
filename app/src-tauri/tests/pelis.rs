//! Tests del scraper de PelisForte contra páginas guardadas (tests/fixtures), sin red.
//! Si PelisForte cambia su web, se guarda una página nueva, se recorta y se ajustan estos tests.

use std::path::Path;

use remo_lib::catalog;
use remo_lib::download::PelisWebKind;
use remo_lib::jkanime::{JkClient, Site};
use remo_lib::library;
use remo_lib::pelisforte::movie::{self, ServerKind};
use remo_lib::pelisforte::{resolve, search};

fn fixture(name: &str) -> String {
    std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name),
    )
    .unwrap_or_else(|e| panic!("fixture {name}: {e}"))
}

// ---------------------------------------------------------------- búsqueda

#[test]
fn search_parses_cards() {
    let r = search::parse_search(&fixture("peli-search.html"));
    // La serie del recorte se descarta: esta fuente es solo de películas
    assert_eq!(r.len(), 2);
    assert_eq!(r[0].source, Site::Pelisforte);
    assert_eq!(r[0].title, "La Odisea");
    assert_eq!(
        r[0].url,
        "https://www2.pelisforte.se/pelicula/la-odisea-2026-1794173400"
    );
    // El póster es el de mayor tamaño del srcset
    assert_eq!(
        r[0].image.as_deref(),
        Some(
            "https://www2.pelisforte.se/wp-content/uploads/2026/11/sRxbUe5FB25Gde0e2FnwwSckpXb-240x360.jpg"
        )
    );
    assert_eq!(r[0].kind.as_deref(), Some("1080-HD"));
    assert_eq!(r[0].status.as_deref(), Some("2026 · TMDB 8"));
    assert_eq!(r[1].title, "La odisea de los giles");
    assert_eq!(
        r[1].url,
        "https://www2.pelisforte.se/pelicula/la-odisea-de-los-giles-2019-1711054059"
    );
    assert_eq!(
        r[1].image.as_deref(),
        Some(
            "https://www2.pelisforte.se/wp-content/uploads/2020/01/la-odisea-de-los-giles-4580-poster-240x360.jpg"
        )
    );
    assert_eq!(r[1].status.as_deref(), Some("2019 · TMDB 7.6"));
}

#[test]
fn search_empty_page() {
    assert!(search::parse_search(&fixture("peli-search-empty.html")).is_empty());
}

#[test]
fn search_urls() {
    assert_eq!(
        search::search_url("la odisea", 1),
        "https://www2.pelisforte.se/?s=la+odisea"
    );
    assert_eq!(
        search::search_url("la odisea", 2),
        "https://www2.pelisforte.se/page/2/?s=la+odisea"
    );
}

#[test]
fn site_from_url() {
    assert_eq!(
        Site::from_url("https://www2.pelisforte.se/pelicula/la-odisea-2026-1794173400"),
        Some(Site::Pelisforte)
    );
    assert_eq!(
        Site::from_url("https://www.pelisforte.se/"),
        Some(Site::Pelisforte)
    );
    assert_eq!(
        Site::from_url("https://pelisforte.se/"),
        Some(Site::Pelisforte)
    );
    assert_eq!(Site::from_url("https://example.com/"), None);
}

// ---------------------------------------------------------------- ficha

#[test]
fn movie_page_fields() {
    let info = movie::parse_movie(
        &fixture("peli-movie.html"),
        "https://www2.pelisforte.se/pelicula/la-odisea-2026-1794173400",
    )
    .unwrap();
    assert_eq!(info.title, "La Odisea");
    assert_eq!(info.year, Some(2026));
    assert_eq!(info.tmdb, Some(8.0));
    assert_eq!(info.duration.as_deref(), Some("2h 53m"));
    assert_eq!(
        info.image.as_deref(),
        Some(
            "https://www2.pelisforte.se/wp-content/uploads/2026/11/sRxbUe5FB25Gde0e2FnwwSckpXb.jpg"
        )
    );
    assert_eq!(info.trailer.as_deref(), Some("8un_UztYsw0"));
    assert_eq!(
        info.url,
        "https://www2.pelisforte.se/pelicula/la-odisea-2026-1794173400"
    );
}

#[test]
fn movie_options() {
    let info = movie::parse_movie(
        &fixture("peli-movie.html"),
        "https://www2.pelisforte.se/pelicula/la-odisea-2026-1794173400",
    )
    .unwrap();
    assert_eq!(info.options.len(), 9);
    // Español Latino: Byse, Vidara, Okhd
    assert_eq!(info.options[0].number, 1);
    assert_eq!(info.options[0].language, "Español Latino");
    assert_eq!(info.options[0].server, "Byse");
    assert_eq!(info.options[0].kind, ServerKind::Byse);
    assert!(info.options[0].url.starts_with("https://mp4.nu/?h="));
    assert_eq!(info.options[1].number, 2);
    assert_eq!(info.options[1].server, "Vidara");
    assert_eq!(info.options[1].kind, ServerKind::Vidara);
    assert_eq!(info.options[2].server, "Okhd");
    assert_eq!(info.options[2].kind, ServerKind::Okhd);
    // Castellano: Content, Vidara, Okhd
    assert_eq!(info.options[3].number, 4);
    assert_eq!(info.options[3].language, "Castellano");
    assert_eq!(info.options[3].server, "Content");
    assert_eq!(info.options[3].kind, ServerKind::Content);
    assert_eq!(info.options[4].server, "Vidara");
    // Subtitulado: Byse, Vidara, Okhd
    assert_eq!(info.options[6].number, 7);
    assert_eq!(info.options[6].language, "Subtitulado");
    assert_eq!(info.options[6].server, "Byse");
    assert_eq!(info.options[8].number, 9);
    assert_eq!(info.options[8].server, "Okhd");
    // Cada opción tiene su propia URL
    let urls: std::collections::BTreeSet<&str> =
        info.options.iter().map(|o| o.url.as_str()).collect();
    assert_eq!(urls.len(), 9);
}

#[test]
fn movie_download_links() {
    let info = movie::parse_movie(
        &fixture("peli-movie.html"),
        "https://www2.pelisforte.se/pelicula/la-odisea-2026-1794173400",
    )
    .unwrap();
    assert_eq!(info.downloads.len(), 6);
    assert_eq!(info.downloads[0].server, "Megaup");
    assert_eq!(info.downloads[0].language, "Español Latino");
    assert_eq!(info.downloads[0].quality, "1080-HD");
    assert!(
        info.downloads[0]
            .url
            .starts_with("https://mp4.nu/download.php?h=")
    );
    assert_eq!(info.downloads[1].server, "1fichier");
    assert_eq!(info.downloads[1].language, "Español Latino");
    assert_eq!(info.downloads[2].language, "Castellano");
    assert_eq!(info.downloads[5].language, "Subtitulado");
}

// ---------------------------------------------------------------- resolver

#[test]
fn mp4_token_keeps_plus_signs() {
    // El token es base64: `+` es parte del token, no un espacio de formulario
    let token = "YUNUajB3bE4wNWFKZ0Zsc2lkdVFvUWsrUEY4bnlPRGlvZUM2Rjd0cnFsMDRaalZuZERhdTlL";
    assert_eq!(
        resolve::mp4_token(&format!("https://mp4.nu/?h={token}")),
        Some(token.to_string())
    );
    assert_eq!(
        resolve::mp4_token("https://mp4.nu/r.php?x=1&h=abc+def"),
        Some("abc+def".to_string())
    );
    assert_eq!(resolve::mp4_token("https://mp4.nu/"), None);
    assert_eq!(resolve::mp4_token("https://mp4.nu/?h="), None);
}

#[test]
fn byse_download_page_from_embed() {
    assert_eq!(
        resolve::byse_download_page("https://byseraguci.com/e/bwjl5kaqy7yk/L0D1SE-18LA.mp4")
            .as_deref(),
        Some("https://byseraguci.com/download/bwjl5kaqy7yk")
    );
    // La forma /d/<código>/… también se acepta
    assert_eq!(
        resolve::byse_download_page("https://byseraguci.com/d/abc123/titulo.mp4").as_deref(),
        Some("https://byseraguci.com/download/abc123")
    );
    // Consulta y fragmento del embed no pasan a la página de descarga
    assert_eq!(
        resolve::byse_download_page("https://byseraguci.com/e/abc/t.mp4?x=1#y").as_deref(),
        Some("https://byseraguci.com/download/abc")
    );
    // Otras páginas del sitio no son un embed de Byse
    assert_eq!(resolve::byse_download_page("https://byseraguci.com/"), None);
    assert_eq!(
        resolve::byse_download_page("https://byseraguci.com/e/"),
        None
    );
    assert_eq!(
        resolve::byse_download_page("https://byseraguci.com/embed/abc"),
        None
    );
    assert_eq!(
        resolve::byse_download_page("ftp://byseraguci.com/e/abc"),
        None
    );
}

#[tokio::test]
async fn web_pages_require_token() {
    let client = JkClient::new();
    for kind in [PelisWebKind::Byse, PelisWebKind::Link] {
        let err = resolve::web_page(&client, kind, "https://mp4.nu/download.php")
            .await
            .unwrap_err();
        assert!(err.to_string().contains("enlace sin token"), "{err}");
    }
}

#[test]
fn vidara_filecode_from_embed() {
    assert_eq!(
        resolve::vidara_filecode("https://vidara.to/e/tLaPSWPYQ6xRs"),
        Some("tLaPSWPYQ6xRs".to_string())
    );
    assert_eq!(
        resolve::vidara_filecode("https://vidara.to/api/stream"),
        None
    );
    assert_eq!(resolve::vidara_filecode("https://vidara.to/e/"), None);
}

#[test]
fn vidara_stream_json() {
    let url = resolve::parse_vidara_stream(&fixture("vidara-stream.json")).unwrap();
    assert_eq!(url, "https://cdn.example/hls/FALSO/master.m3u8?token=abc");
    assert!(resolve::parse_vidara_stream("{}").is_err());
    assert!(resolve::parse_vidara_stream("no es json").is_err());
    assert!(resolve::parse_vidara_stream(r#"{"streaming_url":""}"#).is_err());
}

#[test]
fn okhd_packer_unpacks_to_master() {
    let html = fixture("okhd-embed.html");
    let js = resolve::unpack_packer(&html).unwrap();
    assert!(js.starts_with("jwplayer(\"vplayer\").setup({sources:[{file:\"https://"));
    let expected = "https://w25iv97cec-tiktok-ads-sg.okhd.nu/hls2/02/00004/\
ok6ahj8bpve7_,l,h,x,.urlset/master.m3u8?t=q5kht7UOrCLEVqsHidIrLEqlKbDrnFNFM5ZHtGeEBXw\
&s=1798291442&e=43200&v=49280284&i=0.0&sp=0";
    assert_eq!(resolve::extract_okhd_stream(&js).as_deref(), Some(expected));
    assert_eq!(resolve::parse_okhd_embed(&html).as_deref(), Some(expected));
    // Un HTML sin packer también se lee si trae el `file` directo
    let direct = r#"<script>jwplayer("v").setup({sources:[{file:"https://cdn.example/master.m3u8"}]});</script>"#;
    assert_eq!(
        resolve::parse_okhd_embed(direct).as_deref(),
        Some("https://cdn.example/master.m3u8")
    );
    assert_eq!(resolve::unpack_packer("<script>otra cosa</script>"), None);
    assert_eq!(resolve::parse_okhd_embed("<html></html>"), None);
}

#[test]
fn master_qualities_sorted_and_deduped() {
    let v = resolve::parse_master_qualities(&fixture("vidara-master.m3u8"));
    assert_eq!(
        v.iter().map(|q| q.label.as_str()).collect::<Vec<_>>(),
        ["1080p", "720p", "480p"]
    );
    assert_eq!(
        v.iter().map(|q| q.height).collect::<Vec<_>>(),
        [1080, 720, 480]
    );
    // Okhd trae además líneas I-FRAME con las mismas resoluciones: se ignoran
    let o = resolve::parse_master_qualities(&fixture("okhd-master.m3u8"));
    assert_eq!(
        o.iter().map(|q| q.height).collect::<Vec<_>>(),
        [1080, 720, 360]
    );
    assert_eq!(o[0].label, "1080p");
    let repeated = "#EXTM3U\n#EXT-X-STREAM-INF:RESOLUTION=1280x720\na\n\
#EXT-X-STREAM-INF:RESOLUTION=1920x1080\nb\n\
#EXT-X-STREAM-INF:RESOLUTION=1280x720\nc\n\
#EXT-X-I-FRAME-STREAM-INF:RESOLUTION=3840x2160\n";
    assert_eq!(
        resolve::parse_master_qualities(repeated)
            .iter()
            .map(|q| q.height)
            .collect::<Vec<_>>(),
        [1080, 720]
    );
    assert!(resolve::parse_master_qualities("#EXTM3U\n").is_empty());
}

#[test]
fn yt_dlp_args_for_pelis_quality() {
    let template = Path::new("/lib/Peliculas/La Odisea (2026)/La Odisea (2026).%(ext)s");
    let args = resolve::download_args(
        "https://cdn.example/master.m3u8?t=1",
        "https://vidara.to/e/abc",
        720,
        template,
        "PROGRESS",
    );
    let args: Vec<String> = args
        .iter()
        .map(|a| a.to_string_lossy().to_string())
        .collect();
    let after = |flag: &str| {
        let i = args
            .iter()
            .position(|a| a == flag)
            .unwrap_or_else(|| panic!("falta {flag} en {args:?}"));
        args[i + 1].as_str()
    };
    assert_eq!(after("--concurrent-fragments"), "4");
    assert_eq!(after("--referer"), "https://vidara.to/e/abc");
    assert_eq!(after("--merge-output-format"), "mp4");
    assert_eq!(after("--progress-template"), "PROGRESS");
    assert_eq!(
        after("-f"),
        "bv*[ext=mp4][height<=720]+ba[ext=m4a]/b[ext=mp4][height<=720]/b"
    );
    assert_eq!(after("-o"), template.to_string_lossy());
    assert_eq!(
        args.last().map(String::as_str),
        Some("https://cdn.example/master.m3u8?t=1")
    );
}

// ---------------------------------------------------------------- biblioteca

#[test]
fn library_folder_resolves_to_movie_page() {
    // Carpeta que crea la descarga: "La Odisea (2026)" → búsqueda por "La Odisea"
    let folder = library::movie_name("La Odisea", Some(2026));
    let query = catalog::folder_query(&folder);
    assert_eq!(query, "La Odisea");
    let want = catalog::normalize_title(&query);
    let results = search::parse_search(&fixture("peli-search.html"));
    let hit = results
        .iter()
        .find(|r| catalog::normalize_title(&r.title) == want)
        .expect("La Odisea en los resultados");
    assert_eq!(
        hit.url,
        "https://www2.pelisforte.se/pelicula/la-odisea-2026-1794173400"
    );
    // La ficha da el título y la portada que se guardan en el índice
    let info = movie::parse_movie(&fixture("peli-movie.html"), &hit.url).unwrap();
    assert_eq!(info.title, "La Odisea");
    assert_eq!(
        info.image.as_deref(),
        Some(
            "https://www2.pelisforte.se/wp-content/uploads/2026/11/sRxbUe5FB25Gde0e2FnwwSckpXb.jpg"
        )
    );
    // Sin los signos que Windows no admite, el título normalizado sigue coincidiendo
    let folder = library::movie_name("Spider-Man: No Way Home", Some(2021));
    assert_eq!(
        catalog::normalize_title(&catalog::folder_query(&folder)),
        catalog::normalize_title("Spider-Man: No Way Home")
    );
}

#[test]
fn settings_defaults() {
    use remo_lib::settings::Settings;
    let s = Settings::default().sanitized();
    let p = s.source(Site::Pelisforte);
    assert!(p.enabled);
    assert!(!p.jellyfin_layout);
    assert!(p.library_dir.ends_with("Peliculas"));
}
