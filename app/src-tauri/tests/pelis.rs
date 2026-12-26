//! Tests del scraper de PelisForte contra páginas guardadas (tests/fixtures), sin red.
//! Si PelisForte cambia su web, se guarda una página nueva, se recorta y se ajustan estos tests.

use std::path::Path;

use remo_lib::jkanime::Site;
use remo_lib::pelisforte::movie::{self, ServerKind};
use remo_lib::pelisforte::search;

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

#[test]
fn settings_defaults() {
    use remo_lib::settings::Settings;
    let s = Settings::default().sanitized();
    let p = s.source(Site::Pelisforte);
    assert!(p.enabled);
    assert!(!p.jellyfin_layout);
    assert!(p.library_dir.ends_with("Peliculas"));
}
