//! Búsqueda: `https://www2.pelisforte.se/?s=<consulta>` (y `/page/<n>/?s=<consulta>`).

use scraper::{Html, Selector};

use crate::jkanime::search::SearchResult;
use crate::jkanime::{JkClient, JkError, Result, Site};

pub fn search_url(query: &str, page: u32) -> String {
    let base = Site::Pelisforte.base_url();
    let q = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("s", query.trim())
        .finish();
    if page <= 1 {
        format!("{base}/?{q}")
    } else {
        format!("{base}/page/{page}/?{q}")
    }
}

/// Extrae las tarjetas de resultados (`article` con enlace a `/pelicula/`).
/// Las series que devuelva el buscador se descartan: esta fuente es solo de películas.
pub fn parse_search(html: &str) -> Vec<SearchResult> {
    let doc = Html::parse_document(html);
    let article = Selector::parse("article").unwrap();
    let title_sel = Selector::parse("h2.entry-title").unwrap();
    let link_sel = Selector::parse("a.lnk-blk").unwrap();
    let img_sel = Selector::parse(".post-thumbnail img").unwrap();
    let vote_sel = Selector::parse(".vote").unwrap();
    let year_sel = Selector::parse(".year").unwrap();
    let qlty_sel = Selector::parse(".Qlty").unwrap();

    doc.select(&article)
        .filter_map(|card| {
            let url = card
                .select(&link_sel)
                .next()?
                .value()
                .attr("href")?
                .trim()
                .to_string();
            if !url.contains("/pelicula/") {
                return None;
            }
            let title = text_of(&card.select(&title_sel).next()?)?;
            let image = card.select(&img_sel).next().and_then(|img| {
                img.value()
                    .attr("srcset")
                    .and_then(largest_srcset)
                    .or_else(|| img.value().attr("src").map(|s| s.trim().to_string()))
                    .filter(|s| !s.is_empty())
            });
            let rating = card.select(&vote_sel).next().and_then(|e| {
                let t = text_of(&e)?;
                let r = t.strip_prefix("TMDB").unwrap_or(&t).trim().to_string();
                (!r.is_empty()).then_some(r)
            });
            let year = card.select(&year_sel).next().and_then(|e| text_of(&e));
            let kind = card.select(&qlty_sel).next().and_then(|e| text_of(&e));
            let mut meta = Vec::new();
            if let Some(y) = year {
                meta.push(y);
            }
            if let Some(r) = rating {
                meta.push(format!("TMDB {r}"));
            }
            Some(SearchResult {
                source: Site::Pelisforte,
                title,
                url,
                image,
                kind,
                status: (!meta.is_empty()).then(|| meta.join(" · ")),
            })
        })
        .collect()
}

/// La URL de mayor tamaño de un `srcset` (`url 100w, url 240w`).
fn largest_srcset(srcset: &str) -> Option<String> {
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

fn text_of(e: &scraper::ElementRef) -> Option<String> {
    let t = e
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    (!t.is_empty()).then_some(t)
}

/// Busca una página de resultados. Una página inexistente (404) devuelve lista vacía.
pub async fn search(client: &JkClient, query: &str, page: u32) -> Result<Vec<SearchResult>> {
    if query.trim().is_empty() {
        return Ok(Vec::new());
    }
    match client.get_text(&search_url(query, page), None).await {
        Ok(html) => {
            let results = parse_search(&html);
            // Una página con contenido pero sin tarjetas ni el formulario de búsqueda
            // no es la página que esperamos.
            if results.is_empty() && !html.contains("entry-title") && !html.contains("name=\"s\"") {
                return Err(JkError::SiteChanged(
                    "la página de búsqueda no tiene el formato esperado".into(),
                ));
            }
            Ok(results)
        }
        Err(JkError::NotFound(_)) => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}
