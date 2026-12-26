//! Ficha de una película: datos, OPCIONES (idioma + servidor) y enlaces de descarga.

use regex::Regex;
use scraper::{Html, Selector};
use serde::{Deserialize, Serialize};

use super::{largest_srcset, text_of};
use crate::jkanime::{JkClient, JkError, Result, Site};

/// Servidor de una opción, según el nombre que muestra la web.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ServerKind {
    Vidara,
    Okhd,
    Byse,
    Content,
    Other,
}

impl ServerKind {
    pub fn from_name(name: &str) -> Self {
        match name.trim().to_ascii_lowercase().as_str() {
            "vidara" => Self::Vidara,
            "okhd" => Self::Okhd,
            "byse" => Self::Byse,
            "content" => Self::Content,
            _ => Self::Other,
        }
    }
}

/// Una opción del reproductor ("OPCIÓN 2 · Vidara").
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PelisOption {
    /// Número que muestra la web ("OPCIÓN 2" → 2).
    pub number: u32,
    /// "Español Latino", "Castellano", "Subtitulado"…
    pub language: String,
    /// Nombre del servidor ("Vidara", "Okhd", "Byse", "Content"…).
    pub server: String,
    pub kind: ServerKind,
    /// URL del iframe (`https://mp4.nu/?h=…`).
    pub url: String,
}

/// Una fila de la tabla "Descargar enlaces" (Megaup, 1fichier…).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PelisDownload {
    pub server: String,
    pub language: String,
    /// "1080-HD".
    pub quality: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PelisInfo {
    pub url: String,
    pub title: String,
    pub year: Option<u32>,
    pub image: Option<String>,
    /// Nota de TMDB ("8", "7.6").
    pub tmdb: Option<f64>,
    /// "2h 53m".
    pub duration: Option<String>,
    /// Id del vídeo de YouTube del tráiler.
    pub trailer: Option<String>,
    pub options: Vec<PelisOption>,
    pub downloads: Vec<PelisDownload>,
}

fn selector(s: &str) -> Result<Selector> {
    Selector::parse(s).map_err(|e| JkError::SiteChanged(format!("selector inválido ({s}): {e}")))
}

fn meta_content(doc: &Html, property: &str) -> Option<String> {
    let sel = Selector::parse(&format!("meta[property='{property}']")).ok()?;
    doc.select(&sel)
        .next()?
        .value()
        .attr("content")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Interpreta la ficha de una película.
pub fn parse_movie(html: &str, url: &str) -> Result<PelisInfo> {
    let doc = Html::parse_document(html);
    let title = doc
        .select(&selector("article.post.single h1.entry-title")?)
        .next()
        .and_then(|e| text_of(&e))
        .or_else(|| meta_content(&doc, "og:title"))
        .ok_or_else(|| JkError::SiteChanged("la ficha no tiene título".into()))?;
    let year = doc
        .select(&selector("article.post.single .entry-meta .year")?)
        .next()
        .and_then(|e| text_of(&e))
        .and_then(|t| t.parse::<u32>().ok());
    let duration = doc
        .select(&selector("article.post.single .entry-meta .duration")?)
        .next()
        .and_then(|e| text_of(&e));
    let tmdb = doc
        .select(&selector("article.post.single .vote-cn .vote .num")?)
        .next()
        .and_then(|e| text_of(&e))
        .and_then(|t| t.replace(',', ".").parse::<f64>().ok());
    let image = meta_content(&doc, "og:image").or_else(|| {
        doc.select(&selector("article.post.single .post-thumbnail img").ok()?)
            .next()
            .and_then(|img| {
                img.value()
                    .attr("srcset")
                    .and_then(largest_srcset)
                    .or_else(|| img.value().attr("src").map(|s| s.trim().to_string()))
                    .filter(|s| !s.is_empty())
            })
    });
    let trailer = extract_trailer_id(html);
    let options = parse_options(&doc)?;
    let downloads = parse_downloads(&doc)?;
    Ok(PelisInfo {
        url: url.trim().to_string(),
        title,
        year,
        image,
        tmdb,
        duration,
        trailer,
        options,
        downloads,
    })
}

/// Las OPCIONES del aside `video-options`: pestañas de idioma (`span[tab=lnN]`) y, dentro
/// de cada `div#lnN`, los enlaces `#options-N` con su número y servidor. La URL sale del
/// iframe de `div#options-N` (`data-src` o `src`).
fn parse_options(doc: &Html) -> Result<Vec<PelisOption>> {
    let aside_sel = selector("aside.video-options")?;
    let Some(aside) = doc.select(&aside_sel).next() else {
        return Ok(Vec::new());
    };
    let tab_sel = selector("span[tab]")?;
    let link_sel = selector("a[href^='#options-']")?;
    let span_sel = selector("span")?;
    let server_sel = selector("span.server")?;
    let iframe_sel = selector("iframe")?;

    let mut options = Vec::new();
    for tab in aside.select(&tab_sel) {
        let Some(tab_id) = tab.value().attr("tab") else {
            continue;
        };
        let Some(language) = text_of(&tab) else {
            continue;
        };
        let Ok(div_sel) = Selector::parse(&format!("div#{tab_id}")) else {
            continue;
        };
        let Some(div) = aside.select(&div_sel).next() else {
            continue;
        };
        for link in div.select(&link_sel) {
            let Some(href) = link.value().attr("href") else {
                continue;
            };
            let target = href.trim_start_matches('#');
            let number = link
                .select(&span_sel)
                .find(|s| !s.value().classes().any(|c| c == "server"))
                .and_then(|s| text_of(&s))
                .and_then(|t| t.parse::<u32>().ok())
                .or_else(|| {
                    target
                        .strip_prefix("options-")
                        .and_then(|n| n.parse::<u32>().ok())
                        .map(|n| n + 1)
                })
                .unwrap_or(0);
            let raw_server = link
                .select(&server_sel)
                .next()
                .and_then(|s| text_of(&s))
                .unwrap_or_default();
            let server = server_name(&raw_server, &language);
            let kind = ServerKind::from_name(&server);
            let Ok(target_sel) = Selector::parse(&format!("div#{target}")) else {
                continue;
            };
            let url = doc
                .select(&target_sel)
                .next()
                .and_then(|d| d.select(&iframe_sel).next())
                .and_then(|f| f.value().attr("data-src").or_else(|| f.value().attr("src")))
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let Some(url) = url else {
                continue;
            };
            options.push(PelisOption {
                number,
                language: language.clone(),
                server,
                kind,
                url,
            });
        }
    }
    Ok(options)
}

/// "Byse -Español Latino" → "Byse".
fn server_name(raw: &str, language: &str) -> String {
    let raw = raw.trim();
    let suffix = format!("-{language}");
    let name = raw.strip_suffix(&suffix).unwrap_or(raw);
    let name = name.split(" -").next().unwrap_or(name);
    name.trim().trim_end_matches('-').trim().to_string()
}

/// La tabla "Descargar enlaces" (`#mdl-download`): servidor, idioma, calidad y enlace.
fn parse_downloads(doc: &Html) -> Result<Vec<PelisDownload>> {
    let row_sel = selector("#mdl-download tbody tr")?;
    let td_sel = selector("td")?;
    let a_sel = selector("a[href]")?;
    let mut out = Vec::new();
    for row in doc.select(&row_sel) {
        let tds: Vec<_> = row.select(&td_sel).collect();
        if tds.len() < 4 {
            continue;
        }
        let Some(raw_server) = text_of(&tds[0]) else {
            continue;
        };
        let server = if raw_server.starts_with('#') {
            raw_server
                .split_once(' ')
                .map(|(_, rest)| rest.trim().to_string())
                .unwrap_or(raw_server)
        } else {
            raw_server
        };
        let Some(language) = text_of(&tds[1]) else {
            continue;
        };
        let Some(quality) = text_of(&tds[2]) else {
            continue;
        };
        let Some(url) = tds[3]
            .select(&a_sel)
            .next()
            .and_then(|a| a.value().attr("href"))
            .map(|s| s.trim().to_string())
            .filter(|s| s.starts_with("http"))
        else {
            continue;
        };
        out.push(PelisDownload {
            server,
            language,
            quality,
            url,
        });
    }
    Ok(out)
}

/// Id de YouTube del tráiler, que la web guarda como HTML de iframe en las traducciones.
fn extract_trailer_id(html: &str) -> Option<String> {
    let re = Regex::new(r#""trailer":"((?:[^"\\]|\\.)*)""#).ok()?;
    let raw = re.captures(html)?.get(1)?.as_str();
    let id_re =
        Regex::new(r#"(?:youtube\.com/(?:embed/|watch\?v=)|youtu\.be/)([A-Za-z0-9_-]{11})"#)
            .ok()?;
    id_re.captures(raw).map(|c| c[1].to_string())
}

/// Descarga e interpreta la ficha de una película.
pub async fn fetch_movie(client: &JkClient, url: &str) -> Result<PelisInfo> {
    let url = url.trim();
    if Site::from_url(url) != Some(Site::Pelisforte) {
        return Err(JkError::NotFound(format!(
            "no es una URL de PelisForte: {url}"
        )));
    }
    let html = client.get_text(url, None).await?;
    parse_movie(&html, url)
}
