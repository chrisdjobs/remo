//! Scraper de pelisforte.se (WordPress con el tema "torofilm"): solo películas.
//!
//! Igual que en `jkanime`, las funciones `parse_*` son puras (reciben HTML y devuelven
//! datos) para poder probarlas con páginas guardadas, sin red. Las funciones `async`
//! hacen las peticiones.

pub mod movie;
pub mod resolve;
pub mod search;

/// Texto de un elemento con los espacios normalizados.
pub(crate) fn text_of(e: &scraper::ElementRef) -> Option<String> {
    let t = e
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    (!t.is_empty()).then_some(t)
}

/// La URL de mayor tamaño de un `srcset` (`url 100w, url 240w`).
pub(crate) fn largest_srcset(srcset: &str) -> Option<String> {
    srcset
        .split(',')
        .filter_map(|part| {
            let mut it = part.split_whitespace();
            let url = it.next()?;
            let width = it
                .next()
                .and_then(|w| w.trim_end_matches('w').parse::<u32>().ok())
                .unwrap_or(0);
            Some((width, url.to_string()))
        })
        .max_by_key(|(w, _)| *w)
        .map(|(_, url)| url)
}
