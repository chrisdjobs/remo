pub mod catalog;
pub mod download;
pub mod jkanime;
pub mod library;
pub mod pelisforte;
pub mod settings;
pub mod thugtv;
pub mod tools;
mod tray;
mod webdl;
pub mod youtube;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use download::{DownloadManager, EpisodeRequest, Job};
use jkanime::{
    JkClient, JkError, Site, anime::AnimeInfo, episode::VideoSource, search::SearchResult,
};
use serde::{Deserialize, Serialize};
use settings::Settings;
use tauri::{AppHandle, Manager, State};

/// Nombre del archivo de registro (sin `.log`) en la carpeta de logs de la app.
const LOG_FILE: &str = "remo";

/// Un error con todas sus causas: reqwest, por ejemplo, solo dice "error sending request"
/// y el motivo real (DNS, TLS, proxy…) está en `source()`.
pub fn error_chain(e: &dyn std::error::Error) -> String {
    let mut text = e.to_string();
    let mut cur = e.source();
    while let Some(s) = cur {
        text.push_str(": ");
        text.push_str(&s.to_string());
        cur = s.source();
    }
    text
}

/// Si hay icono en la bandeja (si no, cerrar la ventana cierra la app).
struct HasTray(bool);

/// Ajustes en memoria más la ruta del archivo donde se guardan.
struct SettingsState {
    settings: Mutex<Settings>,
    path: PathBuf,
}

/// Datos básicos de la app, para comprobar que la interfaz y Rust se comunican.
#[derive(Serialize)]
struct AppInfo {
    version: &'static str,
    os: &'static str,
    arch: &'static str,
}

#[tauri::command]
fn app_info() -> AppInfo {
    AppInfo {
        version: env!("CARGO_PKG_VERSION"),
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
    }
}

#[tauri::command]
async fn tools_status() -> tools::ToolsStatus {
    tools::status().await
}

#[tauri::command]
async fn install_tools(app: AppHandle) -> Result<tools::ToolsStatus, String> {
    tools::install_missing(&app).await
}

// ------------------------------------------------------------------ jkanime

#[tauri::command]
async fn search(
    client: State<'_, JkClient>,
    settings: State<'_, SettingsState>,
    source: Site,
    query: String,
    page: Option<u32>,
) -> Result<Vec<SearchResult>, JkError> {
    if !settings.settings.lock().unwrap().source(source).enabled {
        return Ok(Vec::new());
    }
    if source == Site::Youtube {
        return youtube::search(&query, page.unwrap_or(1)).await;
    }
    if source == Site::Pelisforte {
        return pelisforte::search::search(&client, &query, page.unwrap_or(1)).await;
    }
    if source == Site::Thugtv {
        return thugtv::search::search(&client, &query, page.unwrap_or(1)).await;
    }
    jkanime::search::search(&client, source, &query, page.unwrap_or(1)).await
}

#[tauri::command]
async fn anime(client: State<'_, JkClient>, url: String) -> Result<AnimeInfo, JkError> {
    jkanime::anime::fetch_anime(&client, &url).await
}

#[tauri::command]
async fn video_source(
    client: State<'_, JkClient>,
    anime_url: String,
    number: u32,
    is_movie: bool,
) -> Result<VideoSource, JkError> {
    jkanime::episode::fetch_video_source(&client, &anime_url, number, is_movie).await
}

// ------------------------------------------------------------------ pelisforte

/// Ficha de una película de PelisForte (datos, opciones y enlaces de descarga).
#[tauri::command]
async fn pelis_info(
    client: State<'_, JkClient>,
    url: String,
) -> Result<pelisforte::movie::PelisInfo, JkError> {
    pelisforte::movie::fetch_movie(&client, &url).await
}

/// Resuelve una opción de PelisForte y devuelve sus calidades reales.
#[tauri::command]
async fn pelis_option(
    client: State<'_, JkClient>,
    option_url: String,
) -> Result<pelisforte::resolve::OptionInfo, JkError> {
    pelisforte::resolve::option_info(&client, &option_url).await
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PelisDownloadArgs {
    /// URL de la ficha de la película.
    url: String,
    title: String,
    #[serde(default)]
    year: Option<u32>,
    #[serde(default)]
    image: Option<String>,
    option: pelisforte::movie::PelisOption,
    /// Altura de la calidad elegida.
    height: u32,
}

/// Encola la descarga de una película de PelisForte con la opción y calidad elegidas.
#[tauri::command]
fn enqueue_pelis_downloads(
    app: AppHandle,
    downloads: State<'_, DownloadManager>,
    settings: State<'_, SettingsState>,
    index: State<'_, Arc<catalog::Index>>,
    args: PelisDownloadArgs,
) -> Vec<u64> {
    let name = library::movie_name(&args.title, args.year);
    index.record(catalog::IndexEntry {
        source: Site::Pelisforte,
        folder: name.clone(),
        title: args.title.clone(),
        url: args.url.clone(),
        image: args.image.clone(),
    });
    let (library_dir, layout) = settings.settings.lock().unwrap().library(Site::Pelisforte);
    let request = download::PelisRequest {
        name,
        url: args.url,
        pelis: download::PelisJob {
            option_url: args.option.url,
            language: args.option.language,
            server: args.option.server,
            height: args.height,
        },
    };
    downloads.enqueue_pelis(&app, &library_dir, layout, vec![request])
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PelisWebDownloadArgs {
    /// URL de la ficha de la película.
    url: String,
    title: String,
    #[serde(default)]
    year: Option<u32>,
    #[serde(default)]
    image: Option<String>,
    /// Enlace de la opción Byse o de la fila de descarga (`https://mp4.nu/…?h=…`).
    source_url: String,
    /// Servidor que muestra la web ("Byse", "Megaup", "1fichier"…).
    server: String,
    language: String,
    #[serde(default)]
    quality: Option<String>,
    kind: download::PelisWebKind,
}

/// Encola una descarga de PelisForte en una ventana integrada (Byse y enlaces externos).
#[tauri::command]
fn enqueue_pelis_web_download(
    app: AppHandle,
    downloads: State<'_, DownloadManager>,
    settings: State<'_, SettingsState>,
    index: State<'_, Arc<catalog::Index>>,
    args: PelisWebDownloadArgs,
) -> Vec<u64> {
    let name = library::movie_name(&args.title, args.year);
    index.record(catalog::IndexEntry {
        source: Site::Pelisforte,
        folder: name.clone(),
        title: args.title.clone(),
        url: args.url.clone(),
        image: args.image.clone(),
    });
    let (library_dir, layout) = settings.settings.lock().unwrap().library(Site::Pelisforte);
    let request = download::PelisWebRequest {
        name,
        url: args.url,
        pelis_web: download::PelisWebJob {
            source_url: args.source_url,
            server: args.server,
            language: args.language,
            quality: args.quality,
            kind: args.kind,
        },
    };
    downloads.enqueue_pelis_web(&app, &library_dir, layout, vec![request])
}

// ------------------------------------------------------------------ thugtv

/// Ficha de una película o serie de ThugTV (datos de TMDB y temporadas).
#[tauri::command]
async fn thugtv_info(
    client: State<'_, JkClient>,
    url: String,
) -> Result<thugtv::detail::ThugtvInfo, JkError> {
    thugtv::detail::fetch_info(&client, &url).await
}

/// Episodios de una temporada de ThugTV.
#[tauri::command]
async fn thugtv_season(
    client: State<'_, JkClient>,
    url: String,
    season: u32,
) -> Result<Vec<thugtv::detail::ThugtvEpisode>, JkError> {
    thugtv::detail::fetch_season(&client, &url, season.max(1)).await
}

/// Pistas de audio y subtítulos de un servidor de ThugTV para una película o episodio.
#[tauri::command]
async fn thugtv_options(
    client: State<'_, JkClient>,
    url: String,
    season: Option<u32>,
    episode: Option<u32>,
    server: thugtv::resolve::Server,
) -> Result<thugtv::resolve::ServerOptions, JkError> {
    let info = thugtv::detail::fetch_info(&client, &url).await?;
    thugtv::resolve::options(
        &client,
        &info,
        season.map(|season| season.max(1)),
        episode.map(|episode| episode.max(1)),
        server,
    )
    .await
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThugtvDownloadArgs {
    /// URL canónica de la película o serie.
    url: String,
    /// Título de la película o serie, sin el año.
    title: String,
    #[serde(default)]
    year: Option<u32>,
    #[serde(default)]
    image: Option<String>,
    /// `true` para películas; `false` para series.
    is_movie: bool,
    /// Temporada de la serie (en películas se ignora).
    #[serde(default)]
    season: u32,
    /// Episodios a descargar; en películas es `[1]`.
    episodes: Vec<u32>,
    server: thugtv::resolve::Server,
    /// Etiquetas o códigos de los audios elegidos; el primero se combina con el vídeo.
    #[serde(default)]
    audios: Vec<String>,
    /// Subtítulos elegidos; vacío descarga sin subtítulos.
    #[serde(default)]
    subtitles: Vec<thugtv::resolve::SubtitleOption>,
    /// Altura máxima elegida.
    height: u32,
}

/// Encola películas o episodios de ThugTV con el servidor, audios, subtítulos y calidad elegidos.
#[tauri::command]
fn enqueue_thugtv_downloads(
    app: AppHandle,
    downloads: State<'_, DownloadManager>,
    settings: State<'_, SettingsState>,
    index: State<'_, Arc<catalog::Index>>,
    args: ThugtvDownloadArgs,
) -> Vec<u64> {
    let name = if args.is_movie {
        library::movie_name(&args.title, args.year)
    } else {
        library::sanitize_filename(&args.title)
    };
    index.record(catalog::IndexEntry {
        source: Site::Thugtv,
        folder: name.clone(),
        title: args.title.clone(),
        url: args.url.clone(),
        image: args.image.clone(),
    });
    let (library_dir, layout) = settings.settings.lock().unwrap().library(Site::Thugtv);
    let season = args.season.max(1);
    let episodes = if args.is_movie && args.episodes.is_empty() {
        vec![1]
    } else {
        args.episodes
    };
    let requests = episodes
        .into_iter()
        .map(|episode| download::ThugtvRequest {
            name: name.clone(),
            url: args.url.clone(),
            is_movie: args.is_movie,
            season,
            episode: episode.max(1),
            thugtv: download::ThugtvJob {
                url: args.url.clone(),
                server: args.server,
                audios: args.audios.clone(),
                subtitles: args.subtitles.clone(),
                height: args.height,
            },
        })
        .collect();
    downloads.enqueue_thugtv(&app, &library_dir, layout, requests)
}

// ------------------------------------------------------------------ youtube

/// Ficha de un vídeo o de una playlist de YouTube (título, portada, vídeos).
#[tauri::command]
async fn youtube_info(url: String) -> Result<youtube::YtInfo, JkError> {
    youtube::fetch_info(&url).await
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct YoutubeDownloadArgs {
    /// Playlist que da nombre a la carpeta; ausente si el vídeo va suelto.
    #[serde(default)]
    folder: Option<String>,
    /// URL de la ficha (la del vídeo o la de la playlist).
    url: String,
    #[serde(default)]
    image: Option<String>,
    format: youtube::YtFormat,
    items: Vec<youtube::YtItem>,
}

#[tauri::command]
fn enqueue_youtube_downloads(
    app: AppHandle,
    downloads: State<'_, DownloadManager>,
    settings: State<'_, SettingsState>,
    index: State<'_, Arc<catalog::Index>>,
    args: YoutubeDownloadArgs,
) -> Vec<u64> {
    let (library_dir, _) = settings.settings.lock().unwrap().library(Site::Youtube);
    // En el índice: la playlist por el nombre de su carpeta y cada vídeo por su título
    if let Some(folder) = &args.folder {
        index.record(catalog::IndexEntry {
            source: Site::Youtube,
            folder: folder.clone(),
            title: folder.clone(),
            url: args.url.clone(),
            image: args.image.clone(),
        });
    }
    for item in &args.items {
        index.record(catalog::IndexEntry {
            source: Site::Youtube,
            folder: item.title.clone(),
            title: item.title.clone(),
            url: item.url.clone(),
            image: args.image.clone(),
        });
    }
    let requests = args
        .items
        .into_iter()
        .map(|item| download::YoutubeRequest {
            folder: args.folder.clone(),
            url: args.url.clone(),
            item,
            format: args.format.clone(),
        })
        .collect();
    downloads.enqueue_youtube(&app, &library_dir, requests)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct YoutubeOnDiskArgs {
    #[serde(default)]
    folder: Option<String>,
    format: youtube::YtFormat,
    items: Vec<youtube::YtItem>,
}

#[derive(Debug, Serialize)]
struct YoutubeOnDisk {
    url: String,
    path: String,
}

/// Vídeos de YouTube que ya están completos en la biblioteca.
#[tauri::command]
fn youtube_items_on_disk(
    settings: State<'_, SettingsState>,
    args: YoutubeOnDiskArgs,
) -> Vec<YoutubeOnDisk> {
    let (library_dir, _) = settings.settings.lock().unwrap().library(Site::Youtube);
    args.items
        .into_iter()
        .filter_map(|item| {
            let path = library::youtube_output_path(
                &library_dir,
                args.folder.as_deref(),
                item.index,
                &item.title,
                args.format.extension(),
            );
            (path.is_file() && !download::has_leftovers(&path)).then(|| YoutubeOnDisk {
                url: item.url,
                path: path.display().to_string(),
            })
        })
        .collect()
}

// ------------------------------------------------------------------ ajustes

#[tauri::command]
fn get_settings(state: State<'_, SettingsState>) -> Settings {
    state.settings.lock().unwrap().clone()
}

#[tauri::command]
fn set_settings(state: State<'_, SettingsState>, settings: Settings) -> Result<Settings, String> {
    let settings = settings.sanitized();
    settings.save(&state.path).map_err(|e| e.to_string())?;
    *state.settings.lock().unwrap() = settings.clone();
    Ok(settings)
}

// ------------------------------------------------------------------ descargas

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DownloadArgs {
    anime: String,
    anime_url: String,
    /// Título en el sitio y portada, para la biblioteca.
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    image: Option<String>,
    is_movie: bool,
    season: u32,
    episodes: Vec<u32>,
}

#[tauri::command]
fn enqueue_downloads(
    app: AppHandle,
    downloads: State<'_, DownloadManager>,
    settings: State<'_, SettingsState>,
    index: State<'_, Arc<catalog::Index>>,
    args: DownloadArgs,
) -> Vec<u64> {
    // Cada sitio guarda en su propia biblioteca
    let site = Site::from_url(&args.anime_url).unwrap_or_default();
    index.record(catalog::IndexEntry {
        source: site,
        folder: args.anime.clone(),
        title: args.title.clone().unwrap_or_else(|| args.anime.clone()),
        url: args.anime_url.clone(),
        image: args.image.clone(),
    });
    let (library_dir, layout) = settings.settings.lock().unwrap().library(site);
    let season = args.season.max(1);
    let requests = args
        .episodes
        .into_iter()
        .map(|episode| EpisodeRequest {
            anime: args.anime.clone(),
            anime_url: args.anime_url.clone(),
            is_movie: args.is_movie,
            season,
            episode,
        })
        .collect();
    downloads.enqueue(&app, &library_dir, layout, requests)
}

#[tauri::command]
fn list_downloads(downloads: State<'_, DownloadManager>) -> Vec<Job> {
    downloads.jobs()
}

#[tauri::command]
fn cancel_download(app: AppHandle, downloads: State<'_, DownloadManager>, id: u64) {
    downloads.cancel(&app, id);
}

#[tauri::command]
fn pause_download(app: AppHandle, downloads: State<'_, DownloadManager>, id: u64) {
    downloads.pause(&app, id);
}

/// Reanuda una pausada o reintenta una fallida/cancelada.
#[tauri::command]
fn resume_download(app: AppHandle, downloads: State<'_, DownloadManager>, id: u64) {
    downloads.resume(&app, id);
}

#[tauri::command]
fn pause_all_downloads(app: AppHandle, downloads: State<'_, DownloadManager>) {
    downloads.pause_all(&app);
}

#[tauri::command]
fn resume_all_downloads(app: AppHandle, downloads: State<'_, DownloadManager>) {
    downloads.resume_all(&app);
}

#[tauri::command]
fn clear_finished_downloads(downloads: State<'_, DownloadManager>) {
    downloads.clear_finished();
}

#[tauri::command]
async fn episodes_on_disk(
    settings: State<'_, SettingsState>,
    source: Site,
    anime: String,
    is_movie: bool,
    season: u32,
    episodes: Vec<u32>,
) -> Result<Vec<u32>, String> {
    let (library_dir, layout) = settings.settings.lock().unwrap().library(source);
    Ok(download::episodes_on_disk(
        &library_dir,
        layout,
        &anime,
        is_movie,
        season.max(1),
        &episodes,
    )
    .await)
}

/// Temporadas de un anime que ya tienen episodios en la biblioteca (formato Jellyfin).
#[tauri::command]
fn seasons_on_disk(settings: State<'_, SettingsState>, source: Site, anime: String) -> Vec<u32> {
    let (library_dir, _) = settings.settings.lock().unwrap().library(source);
    library::seasons_on_disk(&library_dir, &anime)
}

/// Animes de las bibliotecas de las fuentes activas (lo más reciente primero).
#[tauri::command]
async fn scan_library(
    settings: State<'_, SettingsState>,
    index: State<'_, Arc<catalog::Index>>,
) -> Result<Vec<catalog::LibraryAnime>, String> {
    let dirs: Vec<(Site, PathBuf)> = {
        let s = settings.settings.lock().unwrap();
        Site::ALL
            .into_iter()
            .filter(|site| s.source(*site).enabled)
            .map(|site| (site, s.library(site).0))
            .collect()
    };
    let index = index.inner().clone();
    // Leer carpetas (quizá en un disco USB) fuera del hilo de la interfaz
    tauri::async_runtime::spawn_blocking(move || {
        dirs.iter()
            .flat_map(|(site, dir)| catalog::scan(*site, dir, &index))
            .collect()
    })
    .await
    .map_err(|e| e.to_string())
}

/// Completa el enlace y la portada de un anime de la biblioteca: lee su ficha si ya
/// se conoce el enlace o, si no (bajado con el script), lo busca por nombre y lo
/// acepta si el título coincide exactamente o es el único resultado. Lo encontrado queda en el índice.
#[tauri::command]
async fn resolve_library_anime(
    client: State<'_, JkClient>,
    index: State<'_, Arc<catalog::Index>>,
    source: Site,
    name: String,
) -> Result<Option<catalog::IndexEntry>, JkError> {
    // YouTube no tiene ficha HTML que leer: lo que se guardó al descargar es todo
    if source == Site::Youtube {
        return Ok(index.get(source, &name));
    }
    let known = index.get(source, &name);
    let (url, title) = match &known {
        Some(e) => (e.url.clone(), e.title.clone()),
        None => {
            let query = catalog::folder_query(&name);
            let want = catalog::normalize_title(&query);
            let mut found = None;
            // La carpeta no lleva los signos que Windows no admite ("Anehame: Ore no…" se
            // guarda como "Anehame Ore no…") y la búsqueda de la web no lo encuentra así:
            // si la consulta completa falla, se prueba con las primeras palabras
            for (i, q) in catalog::search_queries(&query).iter().enumerate() {
                let mut results = match source {
                    Site::Pelisforte => pelisforte::search::search(&client, q, 1).await?,
                    Site::Thugtv => thugtv::search::search(&client, q, 1).await?,
                    _ => jkanime::search::search(&client, source, q, 1).await?,
                };
                let exact = results
                    .iter()
                    .position(|r| catalog::normalize_title(&r.title) == want);
                // Con la consulta completa vale también un único resultado
                // ("Junji Ito Collection" → "Itou Junji: Collection")
                let pick = exact.or((i == 0 && results.len() == 1).then_some(0));
                if let Some(i) = pick {
                    found = Some(results.swap_remove(i));
                    break;
                }
            }
            let Some(hit) = found else {
                log::info!("biblioteca: no se encontró «{name}» en {source:?}");
                return Ok(None);
            };
            (hit.url, hit.title)
        }
    };
    let (title, image) = match source {
        Site::Pelisforte => {
            let movie = pelisforte::movie::fetch_movie(&client, &url).await?;
            (movie.title, movie.image)
        }
        Site::Thugtv => {
            let info = thugtv::detail::fetch_info(&client, &url).await?;
            (info.title, info.poster)
        }
        _ => {
            let html = client.get_text(&url, None).await?;
            let page = jkanime::anime::parse_anime_page(&html);
            (page.title.unwrap_or(title), page.image)
        }
    };
    let entry = catalog::IndexEntry {
        source,
        folder: name,
        title,
        url,
        image,
    };
    index.record(entry.clone());
    Ok(Some(entry))
}

/// Nombre de la serie y temporada que se deducen del título de jkanime.
#[tauri::command]
fn split_season(title: String) -> (String, u32) {
    library::split_season(&title)
}

/// Carpeta del anime en la biblioteca (para el botón "Abrir carpeta").
#[tauri::command]
fn anime_folder(settings: State<'_, SettingsState>, source: Site, anime: String) -> String {
    let (library_dir, _) = settings.settings.lock().unwrap().library(source);
    library_dir
        .join(library::sanitize_filename(&anime))
        .display()
        .to_string()
}

/// Registro para adjuntar a un aviso de error: datos del equipo, herramientas y las
/// últimas líneas del archivo de log.
#[tauri::command]
async fn read_log(app: AppHandle) -> Result<String, String> {
    let path = app
        .path()
        .app_log_dir()
        .map_err(|e| e.to_string())?
        .join(format!("{LOG_FILE}.log"));
    let tools = tools::status().await;
    let text = tokio::fs::read_to_string(&path).await.unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    let tail = lines[lines.len().saturating_sub(400)..].join("\n");
    Ok(format!(
        "remo {} · {} {}\nyt-dlp: {:?} {}\nffmpeg: {:?} {}\nRegistro: {}\n\n{tail}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        tools.ytdlp.source,
        tools.ytdlp.version.as_deref().unwrap_or("-"),
        tools.ffmpeg.source,
        tools.ffmpeg.version.as_deref().unwrap_or("-"),
        path.display(),
    ))
}

/// Ruta del archivo de registro (para "Mostrar en la carpeta").
#[tauri::command]
fn log_file(app: AppHandle) -> Result<String, String> {
    let dir = app.path().app_log_dir().map_err(|e| e.to_string())?;
    Ok(dir.join(format!("{LOG_FILE}.log")).display().to_string())
}

#[tauri::command]
async fn update_ytdlp() -> Result<String, String> {
    tools::update_ytdlp().await
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    use tauri_plugin_log::{RotationStrategy, Target, TargetKind, TimezoneStrategy};
    tauri::Builder::default()
        .plugin(
            tauri_plugin_log::Builder::new()
                .targets([
                    Target::new(TargetKind::Stdout),
                    Target::new(TargetKind::LogDir {
                        file_name: Some(LOG_FILE.into()),
                    }),
                ])
                // Lo nuestro con detalle; de las librerías, solo avisos
                .level(log::LevelFilter::Warn)
                .level_for("remo_lib", log::LevelFilter::Debug)
                .level_for("webview", log::LevelFilter::Info)
                .max_file_size(1_000_000)
                .rotation_strategy(RotationStrategy::KeepOne)
                .timezone_strategy(TimezoneStrategy::UseLocal)
                .build(),
        )
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .manage(JkClient::new())
        .setup(|app| {
            log::info!(
                "remo {} arranca en {} {}",
                env!("CARGO_PKG_VERSION"),
                std::env::consts::OS,
                std::env::consts::ARCH
            );
            tools::init(&app.path().app_data_dir()?);
            tauri::async_runtime::spawn(async {
                let s = tools::status().await;
                log::info!(
                    "herramientas: yt-dlp {:?} {:?} · ffmpeg {:?} {:?}",
                    s.ytdlp.source,
                    s.ytdlp.version,
                    s.ffmpeg.source,
                    s.ffmpeg.version
                );
            });
            let path = app.path().app_config_dir()?.join("settings.json");
            let settings = Settings::load(&path).sanitized();
            let queue_file = app.path().app_data_dir()?.join("downloads.json");
            let client = app.state::<JkClient>().inner().clone();
            let mut manager =
                DownloadManager::new(settings.concurrent_downloads, client, Some(queue_file));
            // Bandeja opcional: sin ella la app funciona igual (cerrar = salir)
            let tray = tray::available()
                .then(|| tray::build(app.handle()).ok())
                .flatten();
            app.manage(HasTray(tray.is_some()));
            if tray.is_some() {
                // El icono solo se toca desde el hilo principal: TrayIcon usa Rc por dentro
                // y clonarlo desde los hilos de las descargas corrompía su contador (abort).
                let handle = app.handle().clone();
                manager = manager.with_hook(move |jobs| {
                    let jobs = jobs.to_vec();
                    let h = handle.clone();
                    let _ = handle.run_on_main_thread(move || {
                        if let Some(tray) = h.tray_by_id(tray::ID) {
                            tray::update(&tray, &jobs);
                        }
                    });
                });
            }
            // Índice de la biblioteca (enlace y portada de cada anime)
            let index = Arc::new(catalog::Index::load(Some(
                app.path().app_data_dir()?.join("library.json"),
            )));
            app.manage(index.clone());
            app.manage(manager.clone());
            app.manage(SettingsState {
                settings: Mutex::new(settings),
                path,
            });
            // Retoma la cola guardada (lo que quedó a medias al cerrar)
            manager.restore(app.handle());
            // Lo descargado antes de existir el índice: sale de la cola guardada
            for job in manager.jobs() {
                let source = Site::from_url(&job.anime_url).unwrap_or_default();
                if index.get(source, &job.anime).is_none() {
                    index.record(catalog::IndexEntry {
                        source,
                        folder: job.anime.clone(),
                        title: job.anime.clone(),
                        url: job.anime_url.clone(),
                        image: None,
                    });
                }
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            // Solo la ventana principal se oculta en la bandeja: la ventana integrada de
            // descarga (y cualquier otra) se cierra con normalidad.
            if window.label() != "main" {
                return;
            }
            // Con descargas en marcha, cerrar la ventana la esconde en la bandeja
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                let app = window.app_handle();
                if app.state::<HasTray>().0 && app.state::<DownloadManager>().has_active() {
                    api.prevent_close();
                    let _ = window.hide();
                    tray::notify_background(app);
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            app_info,
            search,
            anime,
            video_source,
            pelis_info,
            pelis_option,
            enqueue_pelis_downloads,
            enqueue_pelis_web_download,
            thugtv_info,
            thugtv_season,
            thugtv_options,
            enqueue_thugtv_downloads,
            youtube_info,
            enqueue_youtube_downloads,
            youtube_items_on_disk,
            get_settings,
            set_settings,
            enqueue_downloads,
            list_downloads,
            cancel_download,
            clear_finished_downloads,
            pause_download,
            resume_download,
            pause_all_downloads,
            resume_all_downloads,
            episodes_on_disk,
            seasons_on_disk,
            scan_library,
            resolve_library_anime,
            split_season,
            anime_folder,
            update_ytdlp,
            read_log,
            log_file,
            tools_status,
            install_tools,
        ])
        .run(tauri::generate_context!())
        .expect("error al arrancar remo");
}
