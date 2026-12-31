//! Scraper de jkanime.net y de los sitios de su misma plataforma (hentaijk.com):
//! mismo HTML y mismas APIs, solo cambia el dominio.
//!
//! Traducción a Rust de la lógica del script `Remo`. Las funciones `parse_*` /
//! `extract_*` son puras (reciben HTML y devuelven datos) para poder probarlas con
//! páginas guardadas, sin red. Las funciones `async` hacen las peticiones.

pub mod anime;
pub mod episode;
pub mod search;

use std::time::Duration;

use reqwest::StatusCode;
use serde::{Deserialize, Serialize};

/// Sitios que la app sabe leer. jkanime y hentaijk usan la misma plataforma; YouTube
/// se lee con `yt-dlp` (búsqueda, ficha y descarga); PelisForte es solo de películas.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum Site {
    #[default]
    Jkanime,
    /// Contenido +18: desactivado por defecto.
    Hentaijk,
    /// YouTube (vídeos y playlists); activo por defecto.
    Youtube,
    /// PelisForte (películas); activo por defecto.
    Pelisforte,
    /// ThugTV (películas y series).
    Thugtv,
}

impl Site {
    pub const ALL: [Site; 5] = [
        Site::Jkanime,
        Site::Hentaijk,
        Site::Youtube,
        Site::Pelisforte,
        Site::Thugtv,
    ];

    pub fn base_url(self) -> &'static str {
        match self {
            Site::Jkanime => "https://jkanime.net",
            Site::Hentaijk => "https://hentaijk.com",
            Site::Youtube => "https://www.youtube.com",
            Site::Pelisforte => "https://www2.pelisforte.se",
            Site::Thugtv => "https://thugtv.cc",
        }
    }

    /// YouTube no se lee por HTTP sino con `yt-dlp`.
    pub fn is_youtube(self) -> bool {
        self == Site::Youtube
    }

    /// Sitio de una URL absoluta (`https://hentaijk.com/...` → `Hentaijk`,
    /// `https://youtu.be/...` → `Youtube`).
    pub fn from_url(url: &str) -> Option<Site> {
        let host = url::Url::parse(url.trim())
            .ok()?
            .host_str()?
            .to_ascii_lowercase();
        let host = host.strip_prefix("www.").unwrap_or(&host);
        let host = host.strip_prefix("m.").unwrap_or(host);
        if matches!(
            host,
            "youtube.com" | "youtu.be" | "music.youtube.com" | "youtube-nocookie.com"
        ) {
            return Some(Site::Youtube);
        }
        // PelisForte usa subdominios (www2, www…): vale cualquier host del dominio
        if host == "pelisforte.se" || host.ends_with(".pelisforte.se") {
            return Some(Site::Pelisforte);
        }
        if matches!(host, "thugtv.cc" | "thugtv.st") {
            return Some(Site::Thugtv);
        }
        Site::ALL
            .into_iter()
            .find(|s| s.base_url().ends_with(&format!("//{host}")))
    }
}

/// Mismo navegador con el que se identifica el script.
pub const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
    (KHTML, like Gecko) Chrome/156.0.0.0 Safari/537.36";

/// Errores que la interfaz distingue para dar un mensaje claro.
#[derive(Debug, thiserror::Error, Serialize)]
#[serde(tag = "kind", content = "detail")]
pub enum JkError {
    /// No hay conexión, se agotó el tiempo o jkanime no responde (5xx tras reintentos).
    #[error("la web no responde: {0}")]
    Unavailable(String),
    /// La página no existe (404).
    #[error("no encontrado: {0}")]
    NotFound(String),
    /// La página llegó pero no tiene lo que esperamos: probablemente la web cambió.
    #[error("la web parece haber cambiado: {0}")]
    SiteChanged(String),
    /// El servidor de una opción todavía no se puede resolver (Byse, Content…).
    #[error("opción no soportada: {0}")]
    Unsupported(String),
}

pub type Result<T> = std::result::Result<T, JkError>;

/// Cliente HTTP con cookies (la API de episodios usa sesión + token CSRF)
/// y reintentos ante los 502/503/504 que jkanime devuelve a menudo.
#[derive(Clone)]
pub struct JkClient {
    http: reqwest::Client,
    /// Para leer la cabecera `Location` sin seguir la redirección.
    no_redirect: reqwest::Client,
    retries: u32,
}

impl JkClient {
    pub fn new() -> Self {
        let http = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .cookie_store(true)
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(60))
            .build()
            .expect("configuración del cliente HTTP");
        let no_redirect = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(60))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("configuración del cliente HTTP sin redirecciones");
        Self {
            http,
            no_redirect,
            retries: 3,
        }
    }

    /// GET que devuelve el cuerpo como texto, con reintentos ante errores 5xx de red.
    pub async fn get_text(&self, url: &str, referer: Option<&str>) -> Result<String> {
        self.send_text(
            || {
                let mut req = self.http.get(url);
                if let Some(r) = referer {
                    req = req.header(reqwest::header::REFERER, r);
                }
                req
            },
            url,
        )
        .await
    }

    /// POST de formulario (API de episodios) con cabeceras de petición AJAX.
    pub async fn post_ajax(&self, url: &str, csrf: &str, referer: &str) -> Result<String> {
        self.send_text(
            || {
                self.http
                    .post(url)
                    .header("X-Requested-With", "XMLHttpRequest")
                    .header("X-CSRF-TOKEN", csrf)
                    .header(reqwest::header::REFERER, referer)
                    .form(&[("_token", csrf)])
            },
            url,
        )
        .await
    }

    /// GET that returns the status code and body for successful responses and 404s.
    /// Transport errors and 5xx responses are retried like in [`Self::get_text`].
    pub async fn get_text_status(&self, url: &str, referer: Option<&str>) -> Result<(u16, String)> {
        let mut last = String::new();
        for attempt in 0..self.retries {
            if attempt > 0 {
                tokio::time::sleep(Duration::from_millis(800 * u64::from(attempt))).await;
            }
            let mut req = self.http.get(url);
            if let Some(r) = referer {
                req = req.header(reqwest::header::REFERER, r);
            }
            match req.send().await {
                Ok(resp) => {
                    let status = resp.status();
                    if status.is_success() || status == StatusCode::NOT_FOUND {
                        let body = resp
                            .text()
                            .await
                            .map_err(|e| JkError::Unavailable(e.to_string()))?;
                        return Ok((status.as_u16(), body));
                    }
                    if status.is_server_error() {
                        last = format!("HTTP {} en {url}", status.as_u16());
                        log::warn!("{last} (intento {})", attempt + 1);
                        continue;
                    }
                    return Err(JkError::Unavailable(format!(
                        "HTTP {} en {url}",
                        status.as_u16()
                    )));
                }
                Err(e) => {
                    last = crate::error_chain(&e);
                    log::warn!("{url}: {last} (intento {})", attempt + 1);
                }
            }
        }
        Err(JkError::Unavailable(last))
    }

    /// POST con cuerpo JSON y `Referer` (API de Vidara).
    pub async fn post_json<T: Serialize>(
        &self,
        url: &str,
        referer: &str,
        body: &T,
    ) -> Result<String> {
        self.send_text(
            || {
                self.http
                    .post(url)
                    .header(reqwest::header::REFERER, referer)
                    .json(body)
            },
            url,
        )
        .await
    }

    /// GET sin seguir redirecciones: devuelve la URL de `Location` si la respuesta es
    /// una redirección (3xx) y `None` en cualquier otro caso.
    pub async fn get_location(&self, url: &str, referer: Option<&str>) -> Result<Option<String>> {
        let mut last = String::new();
        for attempt in 0..self.retries {
            if attempt > 0 {
                tokio::time::sleep(Duration::from_millis(800 * u64::from(attempt))).await;
            }
            let mut req = self.no_redirect.get(url);
            if let Some(r) = referer {
                req = req.header(reqwest::header::REFERER, r);
            }
            match req.send().await {
                Ok(resp) => {
                    let status = resp.status();
                    if status.is_redirection() {
                        let Some(location) = resp.headers().get(reqwest::header::LOCATION) else {
                            return Ok(None);
                        };
                        let location = location
                            .to_str()
                            .map_err(|e| JkError::Unavailable(e.to_string()))?;
                        let base = url::Url::parse(url).map_err(|e| {
                            JkError::SiteChanged(format!("URL inválida {url}: {e}"))
                        })?;
                        let target = base
                            .join(location)
                            .map_err(|e| JkError::SiteChanged(format!("Location inválida: {e}")))?;
                        return Ok(Some(target.to_string()));
                    }
                    if status.is_server_error() {
                        last = format!("HTTP {} en {url}", status.as_u16());
                        log::warn!("{last} (intento {})", attempt + 1);
                        continue;
                    }
                    return Ok(None);
                }
                Err(e) => {
                    last = crate::error_chain(&e);
                    log::warn!("{url}: {last} (intento {})", attempt + 1);
                }
            }
        }
        Err(JkError::Unavailable(last))
    }

    async fn send_text(
        &self,
        build: impl Fn() -> reqwest::RequestBuilder,
        url: &str,
    ) -> Result<String> {
        let mut last = String::new();
        for attempt in 0..self.retries {
            if attempt > 0 {
                tokio::time::sleep(Duration::from_millis(800 * u64::from(attempt))).await;
            }
            match build().send().await {
                Ok(resp) => match resp.status() {
                    s if s.is_success() => {
                        return resp
                            .text()
                            .await
                            .map_err(|e| JkError::Unavailable(e.to_string()));
                    }
                    StatusCode::NOT_FOUND => return Err(JkError::NotFound(url.to_string())),
                    s if s.is_server_error() => {
                        last = format!("HTTP {} en {url}", s.as_u16());
                        log::warn!("{last} (intento {})", attempt + 1);
                    }
                    s => {
                        return Err(JkError::Unavailable(format!(
                            "HTTP {} en {url}",
                            s.as_u16()
                        )));
                    }
                },
                Err(e) => {
                    last = crate::error_chain(&e);
                    log::warn!("{url}: {last} (intento {})", attempt + 1);
                }
            }
        }
        Err(JkError::Unavailable(last))
    }
}

impl Default for JkClient {
    fn default() -> Self {
        Self::new()
    }
}
