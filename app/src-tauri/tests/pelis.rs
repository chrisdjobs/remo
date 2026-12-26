//! Tests del scraper de PelisForte contra páginas guardadas (tests/fixtures), sin red.
//! Si PelisForte cambia su web, se guarda una página nueva, se recorta y se ajustan estos tests.

use std::path::Path;

use remo_lib::jkanime::Site;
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

#[test]
fn settings_defaults() {
    use remo_lib::settings::Settings;
    let s = Settings::default().sanitized();
    let p = s.source(Site::Pelisforte);
    assert!(p.enabled);
    assert!(!p.jellyfin_layout);
    assert!(p.library_dir.ends_with("Peliculas"));
}
