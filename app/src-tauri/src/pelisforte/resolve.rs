//! Resuelve una opción de PelisForte hasta su máster HLS y sus calidades reales, o hasta
//! la página que hay que abrir en la ventana integrada (Byse y enlaces de descarga).
//!
//! La URL del iframe (`https://mp4.nu/?h=<token>`) redirige con `r.php` al embed del
//! servidor (Vidara, Okhd o Byse; Content todavía no está soportado). Byse y los enlaces
//! (Megaup, 1fichier…) se descargan en una ventana integrada, no con yt-dlp. Igual que en
//! el resto de scrapers, las funciones de análisis son puras para probarlas con fixtures.

use std::ffi::OsString;
use std::path::Path;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::jkanime::{JkClient, JkError, Result};

/// Una calidad real del máster HLS.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quality {
    /// "1080p".
    pub label: String,
    pub height: u32,
}

/// Lo necesario para descargar una opción: URL fresca del máster y referer.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Resolved {
    pub stream_url: String,
    pub referer: String,
    pub qualities: Vec<Quality>,
}

/// Lo que se puede ofrecer en la interfaz para una opción.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OptionInfo {
    pub qualities: Vec<Quality>,
}

/// El token `h` de una URL de mp4.nu, sin decodificar (el `+` es parte del token).
pub fn mp4_token(url: &str) -> Option<String> {
    let (_, query) = url.trim().split_once('?')?;
    let query = query.split('#').next().unwrap_or(query);
    let token = query
        .split('&')
        .filter_map(|pair| pair.strip_prefix("h="))
        .map(str::trim)
        .find(|value| !value.is_empty())?;
    Some(token.to_string())
}

/// El código de un embed de Vidara (`https://vidara.to/e/<código>`).
pub fn vidara_filecode(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok()?;
    let mut segments = parsed.path_segments()?;
    if segments.next()? != "e" {
        return None;
    }
    let code = segments.next()?.trim();
    (!code.is_empty()).then(|| code.to_string())
}

/// La página pública de descarga de Byse a partir del embed al que redirige `r.php`:
/// `https://byseraguci.com/e/<código>/<título>.mp4` → `https://byseraguci.com/download/<código>`.
pub fn byse_download_page(embed_url: &str) -> Option<String> {
    let mut parsed = url::Url::parse(embed_url.trim()).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    let mut segments = parsed.path_segments()?;
    if !matches!(segments.next()?, "e" | "d") {
        return None;
    }
    let code = segments.next()?.trim();
    if code.is_empty() {
        return None;
    }
    parsed.set_path(&format!("/download/{code}"));
    parsed.set_query(None);
    parsed.set_fragment(None);
    Some(parsed.to_string())
}

/// El origen (`https://host[:puerto]`) de una URL de PelisForte.
fn origin_of(url: &str) -> Option<String> {
    let (scheme, rest) = url.trim().split_once("://")?;
    if !matches!(scheme, "http" | "https") {
        return None;
    }
    let host = rest
        .split(['/', '?', '#'])
        .next()
        .filter(|h| !h.is_empty())?;
    Some(format!("{scheme}://{host}"))
}

/// Sigue `r.php` de un enlace de PelisForte (opción Byse o fila de descarga) hasta la
/// URL a la que redirige, sin abrirla. El token se conserva tal cual (puede llevar `+`).
pub async fn web_target(client: &JkClient, source_url: &str) -> Result<String> {
    let token = mp4_token(source_url)
        .ok_or_else(|| JkError::SiteChanged(format!("enlace sin token: {source_url}")))?;
    let origin = origin_of(source_url).unwrap_or_else(|| "https://mp4.nu".to_string());
    let rphp = format!("{origin}/r.php?h={token}");
    client
        .get_location(&rphp, Some("https://mp4.nu/"))
        .await?
        .ok_or_else(|| JkError::SiteChanged(format!("r.php no redirigió para {source_url}")))
}

/// La página que hay que abrir en la ventana integrada para una opción de Byse o un
/// enlace de descarga: sigue `r.php` y, en Byse, pasa del embed a su página de descarga.
pub async fn web_page(
    client: &JkClient,
    kind: crate::download::PelisWebKind,
    source_url: &str,
) -> Result<String> {
    let target = web_target(client, source_url).await?;
    match kind {
        crate::download::PelisWebKind::Byse => byse_download_page(&target).ok_or_else(|| {
            JkError::SiteChanged(format!("redirección de Byse inesperada: {target}"))
        }),
        crate::download::PelisWebKind::Link => {
            let parsed = url::Url::parse(target.trim())
                .map_err(|e| JkError::SiteChanged(format!("URL de descarga inválida: {e}")))?;
            if !matches!(parsed.scheme(), "http" | "https") {
                return Err(JkError::SiteChanged(format!(
                    "URL de descarga no válida: {target}"
                )));
            }
            Ok(parsed.to_string())
        }
    }
}

/// La `streaming_url` de la respuesta JSON de Vidara.
pub fn parse_vidara_stream(json: &str) -> Result<String> {
    #[derive(Deserialize)]
    struct VidaraStream {
        streaming_url: Option<String>,
    }
    let parsed: VidaraStream = serde_json::from_str(json)
        .map_err(|e| JkError::SiteChanged(format!("respuesta de Vidara inesperada: {e}")))?;
    parsed
        .streaming_url
        .map(|u| u.trim().to_string())
        .filter(|u| u.starts_with("http"))
        .ok_or_else(|| JkError::SiteChanged("Vidara no devolvió streaming_url".into()))
}

/// Deshace los escapes de un literal de cadena JavaScript (`\'` → `'`, `\\` → `\`).
fn unescape_js(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(next) = chars.next() {
                out.push(next);
            }
        } else {
            out.push(c);
        }
    }
    out
}

const BASE62: &[u8; 62] = b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";

/// `n` en base `base` (2..=62), como `n.toString(base)` en JavaScript.
fn to_base(mut n: u32, base: u32) -> String {
    let base = base.clamp(2, 62);
    if n == 0 {
        return "0".into();
    }
    let mut out = Vec::new();
    while n > 0 {
        out.push(BASE62[(n % base) as usize] as char);
        n /= base;
    }
    out.iter().rev().collect()
}

/// Desempaqueta un `eval(function(p,a,c,k,e,d){…}('PAYLOAD',a,c,'DICT'.split('|')))`:
/// desescapa el payload y sustituye los tokens `\b<base36(c)>\b` (de mayor a menor `c`)
/// por la palabra correspondiente del diccionario.
pub fn unpack_packer(source: &str) -> Option<String> {
    let marker = "eval(function(p,a,c,k,e,d)";
    let start = source.find(marker)? + marker.len();
    let rest = &source[start..];
    // El payload empieza tras `…return p}('` (el `('` de `new RegExp('` aparece antes)
    let payload_start = match rest.find("}('") {
        Some(i) => i + 3,
        None => rest.find("('")? + 2,
    };
    let tail = &rest[payload_start..];
    let params = Regex::new(r"',(\d+),(\d+),'").ok()?.captures(tail)?;
    let base: u32 = params.get(1)?.as_str().parse().ok()?;
    let count: usize = params.get(2)?.as_str().parse().ok()?;
    if !(2..=62).contains(&base) || count == 0 {
        return None;
    }
    let dict_start = params.get(0)?.end();
    let dict_end = tail[dict_start..].find("'.split('|')")? + dict_start;
    let words: Vec<&str> = tail[dict_start..dict_end].split('|').collect();
    let mut out = unescape_js(&tail[..params.get(0)?.start()]);
    for c in (0..count).rev() {
        let Some(word) = words.get(c).copied().filter(|w| !w.is_empty()) else {
            continue;
        };
        let token = to_base(c as u32, base);
        let re = Regex::new(&format!(r"\b{}\b", regex::escape(&token))).ok()?;
        out = re.replace_all(&out, word).into_owned();
    }
    Some(out)
}

/// La URL del máster (`file:"…"`) dentro del JavaScript ya desempaquetado de Okhd.
pub fn extract_okhd_stream(js: &str) -> Option<String> {
    let re = Regex::new(r#"file\s*:\s*["']([^"']+)["']"#).ok()?;
    re.captures(js)
        .map(|c| c[1].trim().to_string())
        .filter(|u| u.starts_with("http"))
}

/// La URL del máster a partir del HTML de un embed de Okhd (el `file` puede venir directo
/// o dentro de un script empaquetado).
pub fn parse_okhd_embed(html: &str) -> Option<String> {
    match unpack_packer(html) {
        Some(js) => extract_okhd_stream(&js),
        None => extract_okhd_stream(html),
    }
}

/// Las calidades reales de un máster HLS: solo líneas `#EXT-X-STREAM-INF:` (no las
/// `I-FRAME`), de `RESOLUTION=ANCHO x ALTO`, sin repetir y de mayor a menor.
pub fn parse_master_qualities(m3u8: &str) -> Vec<Quality> {
    let Ok(re) = Regex::new(r"RESOLUTION=\d+x(\d+)") else {
        return Vec::new();
    };
    let mut heights: Vec<u32> = m3u8
        .lines()
        .map(str::trim_start)
        .filter(|l| l.starts_with("#EXT-X-STREAM-INF:"))
        .filter_map(|l| re.captures(l))
        .filter_map(|c| c[1].parse::<u32>().ok())
        .collect();
    heights.sort_unstable_by(|a, b| b.cmp(a));
    heights.dedup();
    heights
        .into_iter()
        .map(|height| Quality {
            label: format!("{height}p"),
            height,
        })
        .collect()
}

/// Argumentos de `yt-dlp` para bajar un máster de PelisForte a `template` con la
/// calidad elegida (la mejor hasta `height`).
pub fn download_args(
    stream_url: &str,
    referer: &str,
    height: u32,
    template: &Path,
    progress_template: &str,
) -> Vec<OsString> {
    let selector =
        format!("bv*[ext=mp4][height<={height}]+ba[ext=m4a]/b[ext=mp4][height<={height}]/b");
    let mut args: Vec<OsString> = [
        "--newline",
        "--no-colors",
        "--concurrent-fragments",
        "4",
        "--referer",
        referer,
        "--merge-output-format",
        "mp4",
        "--progress-template",
        progress_template,
        "-f",
    ]
    .into_iter()
    .map(OsString::from)
    .collect();
    args.push(selector.into());
    args.push("-o".into());
    args.push(template.as_os_str().to_owned());
    args.push(stream_url.trim().into());
    args
}

/// Resuelve una opción (`https://mp4.nu/?h=<token>`) hasta su máster y calidades.
pub async fn resolve(client: &JkClient, option_url: &str) -> Result<Resolved> {
    let token = mp4_token(option_url)
        .ok_or_else(|| JkError::SiteChanged(format!("opción sin token: {option_url}")))?;
    let rphp = format!("https://mp4.nu/r.php?h={token}");
    let embed = client
        .get_location(&rphp, None)
        .await?
        .ok_or_else(|| JkError::SiteChanged(format!("r.php no redirigió para {option_url}")))?;
    let host = url::Url::parse(&embed)
        .ok()
        .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
        .unwrap_or_default();
    if host == "vidara.to" || host.ends_with(".vidara.to") {
        resolve_vidara(client, &embed).await
    } else if host == "okhd.nu" || host.ends_with(".okhd.nu") {
        resolve_okhd(client, &embed).await
    } else if byse_download_page(&embed).is_some() {
        // Byse se descarga en una ventana integrada, no con yt-dlp: aquí solo se piden
        // calidades y esta opción no pasa por `option_info`.
        Err(JkError::Unsupported(
            "Byse se descarga desde su página en una ventana integrada".into(),
        ))
    } else {
        let shown = if host.is_empty() {
            "desconocido".to_string()
        } else {
            host
        };
        Err(JkError::Unsupported(format!(
            "esta opción no está soportada todavía ({shown})"
        )))
    }
}

/// Devuelve solo las calidades de una opción (para el selector de la interfaz).
pub async fn option_info(client: &JkClient, option_url: &str) -> Result<OptionInfo> {
    let resolved = resolve(client, option_url).await?;
    Ok(OptionInfo {
        qualities: resolved.qualities,
    })
}

async fn resolve_vidara(client: &JkClient, embed: &str) -> Result<Resolved> {
    let filecode = vidara_filecode(embed)
        .ok_or_else(|| JkError::SiteChanged(format!("URL de Vidara inesperada: {embed}")))?;
    let body = serde_json::json!({
        "filecode": filecode,
        "device": "web",
        "codecs": [],
    });
    let json = client
        .post_json("https://vidara.to/api/stream", embed, &body)
        .await?;
    let stream_url = parse_vidara_stream(&json)?;
    let qualities = fetch_qualities(client, &stream_url, Some(embed)).await?;
    Ok(Resolved {
        stream_url,
        referer: embed.to_string(),
        qualities,
    })
}

async fn resolve_okhd(client: &JkClient, embed: &str) -> Result<Resolved> {
    let html = client.get_text(embed, Some("https://mp4.nu/")).await?;
    let stream_url = parse_okhd_embed(&html)
        .ok_or_else(|| JkError::SiteChanged(format!("no se encontró el máster en {embed}")))?;
    let qualities = fetch_qualities(client, &stream_url, Some(embed)).await?;
    Ok(Resolved {
        stream_url,
        referer: embed.to_string(),
        qualities,
    })
}

async fn fetch_qualities(
    client: &JkClient,
    master_url: &str,
    referer: Option<&str>,
) -> Result<Vec<Quality>> {
    let master = client.get_text(master_url, referer).await?;
    let qualities = parse_master_qualities(&master);
    if qualities.is_empty() {
        return Err(JkError::SiteChanged(
            "el máster HLS no tiene calidades".into(),
        ));
    }
    Ok(qualities)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_of_keeps_scheme_and_host() {
        assert_eq!(
            origin_of("https://mp4.nu/?h=x").as_deref(),
            Some("https://mp4.nu")
        );
        assert_eq!(
            origin_of("http://127.0.0.1:8080/a?b").as_deref(),
            Some("http://127.0.0.1:8080")
        );
        assert_eq!(origin_of("ftp://mp4.nu/?h=x"), None);
        assert_eq!(origin_of("sin esquema"), None);
        assert_eq!(origin_of("https:///ruta"), None);
    }
}
