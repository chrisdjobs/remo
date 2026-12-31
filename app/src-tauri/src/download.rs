//! Cola de descargas con yt-dlp. Equivale a `download_episode` / `download_season` del
//! script: obtiene una URL fresca de cada episodio justo antes de descargarlo (los
//! `.m3u8` caducan), salta los que ya están completos y remuxea a MP4 sin recodificar.
//!
//! Además (v1.1): la cola se guarda en disco y se retoma al abrir la app, cada descarga
//! se puede pausar y reanudar (yt-dlp continúa los fragmentos ya bajados), los fallos
//! temporales se reintentan solos y al vaciarse la cola se avisa con una notificación.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, Runtime};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::{Semaphore, watch};

use crate::jkanime::{JkClient, JkError, episode};
use crate::library::{self, Layout};
use crate::pelisforte::resolve;
use crate::thugtv::detail;
use crate::thugtv::hls;
use crate::thugtv::resolve as thugtv_resolve;
use crate::tools;
use crate::webdl;
use crate::youtube::{self, YtFormat, YtItem};

/// Evento que recibe la interfaz cada vez que cambia un trabajo.
pub const EVENT: &str = "download-updated";

/// Esperas entre reintentos automáticos de un fallo temporal (1, 5 y 15 minutos).
pub const RETRY_DELAYS: [u64; 3] = [60, 300, 900];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "lowercase")]
pub enum Status {
    Queued,
    /// Buscando la URL del vídeo en jkanime.
    Resolving,
    Downloading {
        /// 0.0 – 100.0, si se conoce.
        percent: Option<f64>,
        /// Bytes por segundo.
        speed: Option<f64>,
        /// Segundos restantes.
        eta: Option<u64>,
        /// Tamaño total en bytes, si se conoce (en HLS suele ser una estimación).
        #[serde(default)]
        size: Option<u64>,
    },
    /// Pausado por el usuario; los fragmentos descargados se conservan.
    Paused,
    /// Falló por un problema temporal y se reintentará solo en `retry_at` (segundos Unix).
    Waiting {
        attempt: u32,
        retry_at: u64,
        message: String,
    },
    Done,
    /// Ya existía completo en la biblioteca.
    Skipped,
    Failed {
        message: String,
    },
    Cancelled,
}

impl Status {
    pub fn is_finished(&self) -> bool {
        matches!(
            self,
            Status::Done | Status::Skipped | Status::Failed { .. } | Status::Cancelled
        )
    }

    /// Hay un proceso o una espera en marcha para este trabajo.
    pub fn is_active(&self) -> bool {
        !self.is_finished() && !matches!(self, Status::Paused)
    }

    fn kind(&self) -> std::mem::Discriminant<Status> {
        std::mem::discriminant(self)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Job {
    pub id: u64,
    /// Serie (o playlist) a la que pertenece.
    pub anime: String,
    pub anime_url: String,
    pub is_movie: bool,
    pub season: u32,
    pub episode: u32,
    pub output: PathBuf,
    pub status: Status,
    /// Reintentos automáticos ya hechos.
    #[serde(default)]
    pub attempts: u32,
    /// YouTube: URL del vídeo concreto (en una playlist, `anime_url` es la lista).
    #[serde(default)]
    pub video_url: Option<String>,
    /// YouTube: título del vídeo.
    #[serde(default)]
    pub video_title: Option<String>,
    /// YouTube: formato pedido. `None` en los episodios de jkanime/hentaijk.
    #[serde(default)]
    pub yt_format: Option<YtFormat>,
    /// PelisForte: opción elegida (se resuelve de nuevo en cada intento).
    #[serde(default)]
    pub pelis: Option<PelisJob>,
    /// PelisForte: descarga interactiva en una ventana integrada (Byse y enlaces).
    #[serde(default)]
    pub pelis_web: Option<PelisWebJob>,
    /// ThugTV: servidor, audio, subtítulo y calidad elegidos (se resuelven en cada intento).
    #[serde(default)]
    pub thugtv: Option<ThugtvJob>,
}

impl Job {
    /// "Elfen Lied T1 E3", "Akira (película)" o el título del vídeo de YouTube.
    pub fn label(&self) -> String {
        if self.yt_format.is_some() {
            return self
                .video_title
                .clone()
                .unwrap_or_else(|| self.anime.clone());
        }
        if self.pelis.is_some() || self.pelis_web.is_some() {
            return self.anime.clone();
        }
        if self.thugtv.is_some() {
            return if self.is_movie {
                self.anime.clone()
            } else {
                format!("{} T{} E{}", self.anime, self.season, self.episode)
            };
        }
        if self.is_movie {
            format!("{} (película)", self.anime)
        } else {
            format!("{} T{} E{}", self.anime, self.season, self.episode)
        }
    }
}

/// Datos de una película de PelisForte en la cola. La URL del iframe se vuelve a
/// resolver en cada intento porque los tokens del máster caducan y van atados a la IP.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PelisJob {
    /// URL del iframe de la opción (`https://mp4.nu/?h=…`).
    pub option_url: String,
    /// Idioma de la opción ("Español Latino", "Castellano"…).
    pub language: String,
    /// Servidor de la opción ("Vidara", "Okhd"…).
    pub server: String,
    /// Altura elegida (1080, 720…).
    pub height: u32,
}

/// Cómo se descarga un trabajo de PelisForte que se resuelve en una ventana integrada.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PelisWebKind {
    /// Opción de Byse: se abre su página de descarga con reCAPTCHA y cuenta atrás.
    Byse,
    /// Enlace externo de la web (Megaup, 1fichier…).
    Link,
}

/// Datos de una descarga de PelisForte en una ventana integrada: la página se abre
/// igual que en el navegador y la descarga que inicie el usuario se guarda en la app.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PelisWebJob {
    /// Enlace de la web (`https://mp4.nu/…?h=…`); `r.php` se sigue en cada intento.
    pub source_url: String,
    /// Servidor ("Byse", "Megaup", "1fichier"…).
    pub server: String,
    /// Idioma de la opción o enlace.
    pub language: String,
    /// Calidad que muestra la web ("1080-HD"); en Byse se elige en la página.
    #[serde(default)]
    pub quality: Option<String>,
    pub kind: PelisWebKind,
}

/// Una película de PelisForte a descargar.
#[derive(Debug, Clone)]
pub struct PelisRequest {
    /// Carpeta y archivo: "La Odisea (2026)".
    pub name: String,
    /// URL de la ficha.
    pub url: String,
    pub pelis: PelisJob,
}

/// Una película de PelisForte a descargar en una ventana integrada.
#[derive(Debug, Clone)]
pub struct PelisWebRequest {
    /// Carpeta y archivo: "La Odisea (2026)".
    pub name: String,
    /// URL de la ficha.
    pub url: String,
    pub pelis_web: PelisWebJob,
}

/// Accepts a single value, `null`, or an array so saved queues from older versions
/// (when only one audio and one subtitle could be chosen) still load.
fn deserialize_one_or_many<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany<T> {
        Many(Vec<T>),
        One(T),
    }
    Ok(match Option::<OneOrMany<T>>::deserialize(deserializer)? {
        Some(OneOrMany::Many(items)) => items,
        Some(OneOrMany::One(item)) => vec![item],
        None => Vec::new(),
    })
}

/// Datos de un trabajo de ThugTV en la cola. La URL, las pistas y los enlaces se
/// vuelven a resolver en cada intento porque los tokens caducan.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThugtvJob {
    /// URL canónica de la película o serie (`https://thugtv.cc/movie/<id>`).
    pub url: String,
    pub server: thugtv_resolve::Server,
    /// Etiquetas o códigos de los audios elegidos; vacío usa la primera pista del
    /// servidor y el primero se combina con el vídeo.
    #[serde(default, alias = "audio", deserialize_with = "deserialize_one_or_many")]
    pub audios: Vec<String>,
    /// Subtítulos elegidos; vacío descarga sin subtítulos.
    #[serde(
        default,
        alias = "subtitle",
        deserialize_with = "deserialize_one_or_many"
    )]
    pub subtitles: Vec<thugtv_resolve::SubtitleOption>,
    /// Altura máxima elegida (1080, 720…).
    pub height: u32,
}

/// Un título o episodio de ThugTV a descargar.
#[derive(Debug, Clone)]
pub struct ThugtvRequest {
    /// Para películas, "Título (Año)"; para series, el título de la serie.
    pub name: String,
    /// URL de la ficha en ThugTV.
    pub url: String,
    pub is_movie: bool,
    pub season: u32,
    pub episode: u32,
    pub thugtv: ThugtvJob,
}

#[derive(Debug, Clone)]
pub struct EpisodeRequest {
    pub anime: String,
    pub anime_url: String,
    pub is_movie: bool,
    pub season: u32,
    pub episode: u32,
}

/// Un vídeo de YouTube a descargar (suelto o dentro de una playlist).
#[derive(Debug, Clone)]
pub struct YoutubeRequest {
    /// Playlist que da nombre a la carpeta; `None` si el vídeo va suelto.
    pub folder: Option<String>,
    /// URL de la ficha: la de la lista o la del vídeo.
    pub url: String,
    pub item: YtItem,
    pub format: YtFormat,
}

/// Orden que recibe el trabajador de cada descarga.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Signal {
    Run,
    Pause,
    Cancel,
}

/// Cómo terminó un intento de descarga.
enum Outcome {
    Finished(Status),
    Paused,
    Cancelled,
    /// `transient`: tiene sentido reintentar más tarde (red, jkanime caído…).
    Failed {
        message: String,
        transient: bool,
    },
}

#[derive(Default)]
struct Batch {
    done: u32,
    skipped: u32,
    failed: u32,
}

struct Inner {
    jobs: Vec<Job>,
    signals: HashMap<u64, watch::Sender<Signal>>,
    next_id: u64,
    batch: Batch,
}

type ChangeHook = Arc<dyn Fn(&[Job]) + Send + Sync>;

#[derive(Clone)]
pub struct DownloadManager {
    inner: Arc<Mutex<Inner>>,
    permits: Arc<Semaphore>,
    client: JkClient,
    /// Archivo donde se guarda la cola (None en tests).
    state_file: Option<PathBuf>,
    on_change: Option<ChangeHook>,
    webdl: webdl::WebDownloads,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl DownloadManager {
    pub fn new(concurrent: u32, client: JkClient, state_file: Option<PathBuf>) -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner {
                jobs: Vec::new(),
                signals: HashMap::new(),
                next_id: 1,
                batch: Batch::default(),
            })),
            permits: Arc::new(Semaphore::new(concurrent.max(1) as usize)),
            client,
            state_file,
            on_change: None,
            webdl: webdl::WebDownloads::default(),
        }
    }

    /// Función a la que se llama tras cada cambio (para el icono de la bandeja).
    pub fn with_hook(mut self, hook: impl Fn(&[Job]) + Send + Sync + 'static) -> Self {
        self.on_change = Some(Arc::new(hook));
        self
    }

    pub fn jobs(&self) -> Vec<Job> {
        self.inner.lock().unwrap().jobs.clone()
    }

    pub fn has_active(&self) -> bool {
        self.inner
            .lock()
            .unwrap()
            .jobs
            .iter()
            .any(|j| j.status.is_active())
    }

    /// Carga la cola guardada y retoma lo que estaba pendiente. Lo pausado sigue pausado.
    pub fn restore<R: Runtime>(&self, app: &AppHandle<R>) {
        let Some(path) = &self.state_file else { return };
        let Ok(text) = std::fs::read_to_string(path) else {
            return;
        };
        let Ok(mut jobs) = serde_json::from_str::<Vec<Job>>(&text) else {
            return;
        };
        let mut resume = Vec::new();
        for job in &mut jobs {
            if job.status.is_active() {
                if job.pelis_web.is_some() {
                    // Las ventanas integradas necesitan al usuario: no se abren solas.
                    job.status = Status::Paused;
                } else {
                    job.status = Status::Queued;
                    resume.push(job.id);
                }
            }
        }
        {
            let mut inner = self.inner.lock().unwrap();
            inner.next_id = jobs.iter().map(|j| j.id).max().unwrap_or(0) + 1;
            inner.jobs = jobs;
        }
        for id in resume {
            self.start(app, id);
        }
        self.changed();
    }

    /// Encola episodios. Los que ya están en cola, en curso o en pausa se ignoran.
    pub fn enqueue<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        library_dir: &Path,
        layout: Layout,
        requests: Vec<EpisodeRequest>,
    ) -> Vec<u64> {
        let mut ids = Vec::new();
        for req in requests {
            let output = library::output_path(
                library_dir,
                layout,
                &req.anime,
                req.is_movie,
                req.season,
                req.episode,
            );
            let job = {
                let mut inner = self.inner.lock().unwrap();
                if inner
                    .jobs
                    .iter()
                    .any(|j| j.output == output && !j.status.is_finished())
                {
                    continue;
                }
                let id = inner.next_id;
                inner.next_id += 1;
                let job = Job {
                    id,
                    anime: req.anime.clone(),
                    anime_url: req.anime_url.clone(),
                    is_movie: req.is_movie,
                    season: req.season,
                    episode: req.episode,
                    output,
                    status: Status::Queued,
                    attempts: 0,
                    video_url: None,
                    video_title: None,
                    yt_format: None,
                    pelis: None,
                    pelis_web: None,
                    thugtv: None,
                };
                inner.jobs.push(job.clone());
                job
            };
            ids.push(job.id);
            log::info!("{}: en cola → {}", job.label(), job.output.display());
            let _ = app.emit(EVENT, &job);
            self.start(app, job.id);
        }
        self.changed();
        ids
    }

    /// Encola vídeos de YouTube. Los que ya están en cola, en curso o en pausa para
    /// el mismo archivo se ignoran.
    pub fn enqueue_youtube<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        library_dir: &Path,
        requests: Vec<YoutubeRequest>,
    ) -> Vec<u64> {
        let mut ids = Vec::new();
        for req in requests {
            let output = library::youtube_output_path(
                library_dir,
                req.folder.as_deref(),
                req.item.index,
                &req.item.title,
                req.format.extension(),
            );
            let job = {
                let mut inner = self.inner.lock().unwrap();
                if inner
                    .jobs
                    .iter()
                    .any(|j| j.output == output && !j.status.is_finished())
                {
                    continue;
                }
                let id = inner.next_id;
                inner.next_id += 1;
                let job = Job {
                    id,
                    anime: req.folder.clone().unwrap_or_else(|| req.item.title.clone()),
                    anime_url: req.url.clone(),
                    is_movie: false,
                    season: 1,
                    episode: req.item.index.unwrap_or(1),
                    output,
                    status: Status::Queued,
                    attempts: 0,
                    video_url: Some(req.item.url.clone()),
                    video_title: Some(req.item.title.clone()),
                    yt_format: Some(req.format.clone()),
                    pelis: None,
                    pelis_web: None,
                    thugtv: None,
                };
                inner.jobs.push(job.clone());
                job
            };
            ids.push(job.id);
            log::info!("{}: en cola → {}", job.label(), job.output.display());
            let _ = app.emit(EVENT, &job);
            self.start(app, job.id);
        }
        self.changed();
        ids
    }

    /// Encola películas de PelisForte. Las que ya están en cola, en curso o en pausa
    /// para el mismo archivo se ignoran.
    pub fn enqueue_pelis<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        library_dir: &Path,
        layout: Layout,
        requests: Vec<PelisRequest>,
    ) -> Vec<u64> {
        let mut ids = Vec::new();
        for req in requests {
            let output = library::output_path(library_dir, layout, &req.name, true, 1, 1);
            let job = {
                let mut inner = self.inner.lock().unwrap();
                if inner
                    .jobs
                    .iter()
                    .any(|j| j.output == output && !j.status.is_finished())
                {
                    continue;
                }
                let id = inner.next_id;
                inner.next_id += 1;
                let job = Job {
                    id,
                    anime: req.name.clone(),
                    anime_url: req.url.clone(),
                    is_movie: true,
                    season: 1,
                    episode: 1,
                    output,
                    status: Status::Queued,
                    attempts: 0,
                    video_url: None,
                    video_title: None,
                    yt_format: None,
                    pelis: Some(req.pelis.clone()),
                    pelis_web: None,
                    thugtv: None,
                };
                inner.jobs.push(job.clone());
                job
            };
            ids.push(job.id);
            log::info!("{}: en cola → {}", job.label(), job.output.display());
            let _ = app.emit(EVENT, &job);
            self.start(app, job.id);
        }
        self.changed();
        ids
    }

    /// Encola descargas de PelisForte en una ventana integrada (Byse y enlaces). Las que
    /// ya están en cola, en curso o en pausa para el mismo archivo se ignoran.
    pub fn enqueue_pelis_web<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        library_dir: &Path,
        layout: Layout,
        requests: Vec<PelisWebRequest>,
    ) -> Vec<u64> {
        let mut ids = Vec::new();
        for req in requests {
            let output = library::output_path(library_dir, layout, &req.name, true, 1, 1);
            let job = {
                let mut inner = self.inner.lock().unwrap();
                if inner
                    .jobs
                    .iter()
                    .any(|j| j.output == output && !j.status.is_finished())
                {
                    continue;
                }
                let id = inner.next_id;
                inner.next_id += 1;
                let job = Job {
                    id,
                    anime: req.name.clone(),
                    anime_url: req.url.clone(),
                    is_movie: true,
                    season: 1,
                    episode: 1,
                    output,
                    status: Status::Queued,
                    attempts: 0,
                    video_url: None,
                    video_title: None,
                    yt_format: None,
                    pelis: None,
                    pelis_web: Some(req.pelis_web.clone()),
                    thugtv: None,
                };
                inner.jobs.push(job.clone());
                job
            };
            ids.push(job.id);
            log::info!("{}: en cola → {}", job.label(), job.output.display());
            let _ = app.emit(EVENT, &job);
            self.start(app, job.id);
        }
        self.changed();
        ids
    }

    /// Encola títulos y episodios de ThugTV. Los que ya están en cola, en curso o en
    /// pausa para el mismo archivo se ignoran.
    pub fn enqueue_thugtv<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        library_dir: &Path,
        layout: Layout,
        requests: Vec<ThugtvRequest>,
    ) -> Vec<u64> {
        let mut ids = Vec::new();
        for req in requests {
            let output = thugtv_output_path(
                library_dir,
                layout,
                &req.name,
                req.is_movie,
                req.season,
                req.episode,
            );
            let job = {
                let mut inner = self.inner.lock().unwrap();
                if inner
                    .jobs
                    .iter()
                    .any(|j| j.output == output && !j.status.is_finished())
                {
                    continue;
                }
                let id = inner.next_id;
                inner.next_id += 1;
                let job = Job {
                    id,
                    anime: req.name.clone(),
                    anime_url: req.url.clone(),
                    is_movie: req.is_movie,
                    season: req.season,
                    episode: req.episode,
                    output,
                    status: Status::Queued,
                    attempts: 0,
                    video_url: None,
                    video_title: None,
                    yt_format: None,
                    pelis: None,
                    pelis_web: None,
                    thugtv: Some(req.thugtv.clone()),
                };
                inner.jobs.push(job.clone());
                job
            };
            ids.push(job.id);
            log::info!("{}: en cola → {}", job.label(), job.output.display());
            let _ = app.emit(EVENT, &job);
            self.start(app, job.id);
        }
        self.changed();
        ids
    }

    /// Lanza el trabajador de una descarga (que espera su turno en la cola).
    fn start<R: Runtime>(&self, app: &AppHandle<R>, id: u64) {
        let (tx, rx) = watch::channel(Signal::Run);
        self.inner.lock().unwrap().signals.insert(id, tx);
        let this = self.clone();
        let app = app.clone();
        tauri::async_runtime::spawn(async move { this.worker(&app, id, rx).await });
    }

    async fn worker<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        id: u64,
        mut signal: watch::Receiver<Signal>,
    ) {
        loop {
            // Esperar turno; se puede pausar o cancelar mientras tanto
            let permit = tokio::select! {
                p = self.permits.clone().acquire_owned() => p.ok(),
                _ = signal.changed() => None,
            };
            if let Some(stop) = stop_status(*signal.borrow()) {
                self.set_status(app, id, stop);
                return;
            }
            let Some(_permit) = permit else { return };
            let Some(job) = self.get(id) else { return };

            let label = job.label();
            match self.attempt(app, &job, &mut signal).await {
                Outcome::Finished(status) => {
                    let skipped = matches!(status, Status::Skipped);
                    log::info!(
                        "{label}: {}",
                        if skipped {
                            "ya estaba en la biblioteca"
                        } else {
                            "descargado"
                        }
                    );
                    self.set_status(app, id, status);
                    self.finished(app, if skipped { Final::Skipped } else { Final::Done });
                    return;
                }
                Outcome::Paused => return self.set_status(app, id, Status::Paused),
                Outcome::Cancelled => return self.set_status(app, id, Status::Cancelled),
                Outcome::Failed { message, transient } => {
                    let attempts = self.bump_attempts(id);
                    let delay = RETRY_DELAYS.get(attempts as usize - 1).copied();
                    let Some(delay) = delay.filter(|_| transient) else {
                        log::error!("{label}: falló (intento {attempts}): {message}");
                        self.set_status(app, id, Status::Failed { message });
                        self.finished(app, Final::Failed);
                        return;
                    };
                    log::warn!(
                        "{label}: fallo temporal (intento {attempts}), reintento en {delay} s: {message}"
                    );
                    drop(_permit);
                    let retry_at = now_secs() + delay;
                    self.set_status(
                        app,
                        id,
                        Status::Waiting {
                            attempt: attempts,
                            retry_at,
                            message,
                        },
                    );
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(delay)) => {}
                        _ = signal.changed() => {}
                    }
                    if let Some(stop) = stop_status(*signal.borrow()) {
                        self.set_status(app, id, stop);
                        return;
                    }
                    self.set_status(app, id, Status::Queued);
                }
            }
        }
    }

    fn get(&self, id: u64) -> Option<Job> {
        self.inner
            .lock()
            .unwrap()
            .jobs
            .iter()
            .find(|j| j.id == id)
            .cloned()
    }

    fn bump_attempts(&self, id: u64) -> u32 {
        let mut inner = self.inner.lock().unwrap();
        inner
            .jobs
            .iter_mut()
            .find(|j| j.id == id)
            .map(|j| {
                j.attempts += 1;
                j.attempts
            })
            .unwrap_or(1)
    }

    fn send(&self, id: u64, signal: Signal) -> bool {
        let tx = self.inner.lock().unwrap().signals.get(&id).cloned();
        tx.map(|tx| tx.send(signal).is_ok()).unwrap_or(false)
    }

    pub fn pause<R: Runtime>(&self, app: &AppHandle<R>, id: u64) {
        if self.get(id).is_some_and(|j| j.status.is_active()) && !self.send(id, Signal::Pause) {
            self.set_status(app, id, Status::Paused);
        }
    }

    /// Reanuda una pausada o vuelve a intentar una fallida/cancelada.
    pub fn resume<R: Runtime>(&self, app: &AppHandle<R>, id: u64) {
        let Some(job) = self.get(id) else { return };
        if job.status.is_active() || matches!(job.status, Status::Done | Status::Skipped) {
            return;
        }
        {
            let mut inner = self.inner.lock().unwrap();
            if let Some(j) = inner.jobs.iter_mut().find(|j| j.id == id) {
                j.attempts = 0;
                j.status = Status::Queued;
                let _ = app.emit(EVENT, &*j);
            }
        }
        self.start(app, id);
        self.changed();
    }

    pub fn cancel<R: Runtime>(&self, app: &AppHandle<R>, id: u64) {
        let Some(job) = self.get(id) else { return };
        if job.status.is_finished() {
            return;
        }
        // Una descarga pausada no tiene trabajador: se marca directamente
        if matches!(job.status, Status::Paused) || !self.send(id, Signal::Cancel) {
            self.set_status(app, id, Status::Cancelled);
        }
    }

    pub fn pause_all<R: Runtime>(&self, app: &AppHandle<R>) {
        for j in self.jobs().into_iter().filter(|j| j.status.is_active()) {
            self.pause(app, j.id);
        }
    }

    pub fn resume_all<R: Runtime>(&self, app: &AppHandle<R>) {
        for j in self
            .jobs()
            .into_iter()
            .filter(|j| matches!(j.status, Status::Paused))
        {
            self.resume(app, j.id);
        }
    }

    /// Quita de la lista los trabajos terminados.
    pub fn clear_finished(&self) {
        {
            let mut inner = self.inner.lock().unwrap();
            let finished: Vec<u64> = inner
                .jobs
                .iter()
                .filter(|j| j.status.is_finished())
                .map(|j| j.id)
                .collect();
            inner.jobs.retain(|j| !j.status.is_finished());
            for id in finished {
                inner.signals.remove(&id);
            }
        }
        self.changed();
    }

    fn set_status<R: Runtime>(&self, app: &AppHandle<R>, id: u64, status: Status) {
        let (job, kind_changed) = {
            let mut inner = self.inner.lock().unwrap();
            let Some(job) = inner.jobs.iter_mut().find(|j| j.id == id) else {
                return;
            };
            // Un trabajo cancelado solo sale de ahí con `resume`
            if matches!(job.status, Status::Cancelled) {
                return;
            }
            let kind_changed = job.status.kind() != status.kind();
            job.status = status;
            (job.clone(), kind_changed)
        };
        let _ = app.emit(EVENT, &job);
        // El progreso cambia muchas veces por segundo: solo se guarda al cambiar de estado
        if kind_changed {
            self.changed();
        } else if let Some(hook) = &self.on_change {
            hook(&self.jobs());
        }
    }

    /// Guarda la cola y avisa al icono de la bandeja.
    fn changed(&self) {
        let jobs = self.jobs();
        if let Some(path) = &self.state_file {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            if let Ok(text) = serde_json::to_string_pretty(&jobs) {
                let tmp = path.with_extension("tmp");
                if std::fs::write(&tmp, text).is_ok() {
                    let _ = std::fs::rename(&tmp, path);
                }
            }
        }
        if let Some(hook) = &self.on_change {
            hook(&jobs);
        }
    }

    /// Cuenta el resultado y, si ya no queda nada en marcha, notifica el resumen.
    fn finished<R: Runtime>(&self, app: &AppHandle<R>, result: Final) {
        let summary = {
            let mut inner = self.inner.lock().unwrap();
            match result {
                Final::Done => inner.batch.done += 1,
                Final::Skipped => inner.batch.skipped += 1,
                Final::Failed => inner.batch.failed += 1,
            }
            if inner.jobs.iter().any(|j| j.status.is_active()) {
                None
            } else {
                Some(std::mem::take(&mut inner.batch))
            }
        };
        if let Some(b) = summary {
            let mut parts = Vec::new();
            if b.done > 0 {
                parts.push(format!("{} descargado{}", b.done, plural(b.done)));
            }
            if b.skipped > 0 {
                parts.push(format!(
                    "{} ya estaba{} en la biblioteca",
                    b.skipped,
                    plural(b.skipped)
                ));
            }
            if b.failed > 0 {
                parts.push(format!("{} fallido{}", b.failed, plural(b.failed)));
            }
            notify(
                app,
                "Descargas terminadas",
                &format!("{}.", parts.join(", ")),
            );
        }
    }

    /// Un intento completo: comprobar disco, buscar la URL y ejecutar yt-dlp.
    async fn attempt<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        job: &Job,
        signal: &mut watch::Receiver<Signal>,
    ) -> Outcome {
        if is_complete(&job.output).await {
            return Outcome::Finished(Status::Skipped);
        }
        if let Some(web) = &job.pelis_web {
            return self.attempt_web(app, job, web, signal).await;
        }

        // En YouTube el enlace ya es el del vídeo: no hay que resolver ninguna fuente.
        // En PelisForte la opción se resuelve en cada intento (los tokens caducan).
        let mut resolved: Option<resolve::Resolved> = None;
        let mut thugtv_plan: Option<thugtv_resolve::DownloadPlan> = None;
        let url = if let Some(thugtv) = &job.thugtv {
            self.set_status(app, job.id, Status::Resolving);
            let result = tokio::select! {
                r = resolve_thugtv(&self.client, thugtv, job.is_movie, job.season, job.episode) => r,
                _ = signal.changed() => return stop_outcome(*signal.borrow()),
            };
            match result {
                Ok(plan) => {
                    log::debug!(
                        "{}: {} · audios {:?} · {}p",
                        job.label(),
                        thugtv.server.label(),
                        thugtv.audios,
                        thugtv.height
                    );
                    let stream_url = plan.primary.stream_url.clone();
                    thugtv_plan = Some(plan);
                    stream_url
                }
                Err(e) => {
                    let transient = matches!(e, JkError::Unavailable(_));
                    return Outcome::Failed {
                        message: e.to_string(),
                        transient,
                    };
                }
            }
        } else if job.yt_format.is_some() {
            job.video_url
                .clone()
                .unwrap_or_else(|| job.anime_url.clone())
        } else if let Some(pelis) = &job.pelis {
            self.set_status(app, job.id, Status::Resolving);
            let result = tokio::select! {
                r = resolve::resolve(&self.client, &pelis.option_url) => r,
                _ = signal.changed() => return stop_outcome(*signal.borrow()),
            };
            match result {
                Ok(r) => {
                    log::debug!(
                        "{}: {} calidades, hasta {}p",
                        job.label(),
                        r.qualities.len(),
                        pelis.height
                    );
                    let stream_url = r.stream_url.clone();
                    resolved = Some(r);
                    stream_url
                }
                Err(e) => {
                    let transient = matches!(e, JkError::Unavailable(_));
                    return Outcome::Failed {
                        message: e.to_string(),
                        transient,
                    };
                }
            }
        } else {
            self.set_status(app, job.id, Status::Resolving);
            let source = tokio::select! {
                r = episode::fetch_video_source(&self.client, &job.anime_url, job.episode, job.is_movie) => r,
                _ = signal.changed() => return stop_outcome(*signal.borrow()),
            };
            match source {
                Ok(s) => {
                    log::debug!("{}: fuente {:?}", job.label(), s.kind);
                    s.url
                }
                Err(e) => {
                    let transient = matches!(e, JkError::Unavailable(_));
                    return Outcome::Failed {
                        message: e.to_string(),
                        transient,
                    };
                }
            }
        };

        if let Some(dir) = job.output.parent()
            && let Err(e) = tokio::fs::create_dir_all(dir).await
        {
            return Outcome::Failed {
                message: format!("no se pudo crear {}: {e}", dir.display()),
                transient: false,
            };
        }

        if let Some(plan) = &thugtv_plan
            && !plan.subtitles.is_empty()
        {
            let referer = plan.referer.trim();
            let referer = (!referer.is_empty()).then_some(referer);
            let paths = thugtv_resolve::subtitle_paths(&job.output, &plan.subtitles);
            for (sub, sub_path) in plan.subtitles.iter().zip(paths) {
                let body = tokio::select! {
                    r = self.client.get_text(&sub.url, referer) => r,
                    _ = signal.changed() => return stop_outcome(*signal.borrow()),
                };
                let text = match body {
                    Ok(text) => text,
                    Err(e) => {
                        log::warn!(
                            "{}: no se pudo descargar el subtítulo {}: {e}",
                            job.label(),
                            sub.label
                        );
                        return Outcome::Failed {
                            message: format!(
                                "no se pudo descargar el subtítulo ({}): {e}",
                                sub.label
                            ),
                            transient: matches!(e, JkError::Unavailable(_)),
                        };
                    }
                };
                // Algunos proveedores (Velvet) anuncian el subtítulo como una lista
                // HLS cuyo único segmento es el WebVTT; se resuelve aquí, al descargar.
                let text = match hls::parse_segments(&text, &sub.url) {
                    Some(segments) if segments.is_empty() => {
                        return Outcome::Failed {
                            message: format!(
                                "no se pudo descargar el subtítulo ({}): la lista HLS no trae segmentos",
                                sub.label
                            ),
                            transient: false,
                        };
                    }
                    Some(segments) => {
                        let mut parts = Vec::with_capacity(segments.len());
                        for segment in &segments {
                            let part = tokio::select! {
                                r = self.client.get_text(segment, referer) => r,
                                _ = signal.changed() => return stop_outcome(*signal.borrow()),
                            };
                            match part {
                                Ok(part) => parts.push(part),
                                Err(e) => {
                                    log::warn!(
                                        "{}: no se pudo descargar el subtítulo {}: {e}",
                                        job.label(),
                                        sub.label
                                    );
                                    return Outcome::Failed {
                                        message: format!(
                                            "no se pudo descargar el subtítulo ({}): {e}",
                                            sub.label
                                        ),
                                        transient: matches!(e, JkError::Unavailable(_)),
                                    };
                                }
                            }
                        }
                        parts.join("\n\n")
                    }
                    None => text,
                };
                if let Err(e) = tokio::fs::write(&sub_path, thugtv_resolve::to_srt(&text)).await {
                    return Outcome::Failed {
                        message: format!("no se pudo guardar {}: {e}", sub_path.display()),
                        transient: false,
                    };
                }
            }
        }

        if let Some(plan) = &thugtv_plan
            && (plan.video.is_some() || !plan.extra_audios.is_empty())
        {
            return self
                .attempt_thugtv_audio_tracks(app, job, plan, signal)
                .await;
        }

        let template = job.output.with_extension("%(ext)s");
        let mut cmd = tools::command(tools::ytdlp());
        if let Some(dir) = tools::managed_ffmpeg_dir() {
            cmd.arg("--ffmpeg-location").arg(dir);
        }
        if let Some(format) = &job.yt_format {
            cmd.args(youtube::download_args(
                &url,
                &template,
                format,
                PROGRESS_TEMPLATE,
            ));
        } else if let (Some(pelis), Some(r)) = (&job.pelis, &resolved) {
            cmd.args(resolve::download_args(
                &url,
                &r.referer,
                pelis.height,
                &template,
                PROGRESS_TEMPLATE,
            ));
        } else if let Some(plan) = &thugtv_plan {
            cmd.args(thugtv_resolve::download_args(
                plan,
                &template,
                PROGRESS_TEMPLATE,
            ));
        } else {
            cmd.args([
                "--newline",
                "--no-colors",
                "--concurrent-fragments",
                "4",
                "--merge-output-format",
                "mp4",
                "--progress-template",
                PROGRESS_TEMPLATE,
                "-o",
            ])
            .arg(&template)
            .arg(&url);
        }

        let err = match self.run_ytdlp(app, job, &mut cmd, (0, 1), signal).await {
            Ok(err) => err,
            Err(outcome) => return outcome,
        };
        if tokio::fs::try_exists(&job.output).await.unwrap_or(false) {
            // Restos de un intento anterior cortado de golpe (cierre de la app, apagón):
            // con el MP4 ya terminado sobran y harían que el episodio pareciera incompleto
            remove_partials(&job.output);
            Outcome::Finished(Status::Done)
        } else {
            ytdlp_missing_output(job, &err)
        }
    }

    /// Runs one yt-dlp command, scaling its progress across `(stage, total)` stages
    /// and killing the process when the job is paused or cancelled. Returns the last
    /// `ERROR` line reported by yt-dlp, if any.
    async fn run_ytdlp<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        job: &Job,
        cmd: &mut tokio::process::Command,
        stage: (usize, usize),
        signal: &mut watch::Receiver<Signal>,
    ) -> std::result::Result<String, Outcome> {
        cmd.stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                log::error!("no se pudo ejecutar {}: {e}", tools::ytdlp().display());
                return Err(Outcome::Failed {
                    message: format!("no se pudo ejecutar yt-dlp ({e}). ¿Está instalado?"),
                    transient: false,
                });
            }
        };

        let stdout = child.stdout.take().expect("stdout");
        let stderr = child.stderr.take().expect("stderr");
        let mut lines = BufReader::new(stdout).lines();
        // Última línea con ERROR (para la interfaz) y las últimas líneas (para el registro)
        let errors = tokio::spawn(async move {
            let mut last = String::new();
            let mut tail = std::collections::VecDeque::new();
            let mut l = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = l.next_line().await {
                if line.contains("ERROR") {
                    last = line.clone();
                }
                if tail.len() == 15 {
                    tail.pop_front();
                }
                tail.push_back(line);
            }
            (last, Vec::from(tail).join("\n"))
        });

        let (stage_index, total) = stage;
        loop {
            tokio::select! {
                line = lines.next_line() => match line {
                    Ok(Some(line)) => {
                        if let Some(p) = parse_progress(&line) {
                            self.set_status(
                                app,
                                job.id,
                                scale_progress(p, stage_index, total),
                            );
                        }
                    }
                    _ => break,
                },
                _ = signal.changed() => {
                    // Pausar o cancelar: se corta yt-dlp; los fragmentos quedan para continuar
                    let _ = child.kill().await;
                    return Err(stop_outcome(*signal.borrow()));
                }
            }
        }

        let exit = child.wait().await;
        let ok = exit.as_ref().map(|s| s.success()).unwrap_or(false);
        let (err, tail) = errors.await.unwrap_or_default();
        if ok {
            return Ok(err);
        }
        log::warn!(
            "{}: yt-dlp terminó con {:?}. Últimas líneas:\n{tail}",
            job.label(),
            exit.map(|s| s.code())
        );
        let message = if err.is_empty() {
            "yt-dlp terminó sin generar el archivo".to_string()
        } else {
            err
        };
        // Casi todos los fallos de yt-dlp son de red o de un enlace caducado: reintentar
        // con una URL nueva tiene sentido. Lo que no, es un enlace que no sabe leer o un
        // vídeo de YouTube privado/borrado/restringido.
        let transient = ytdlp_transient(job, &message);
        Err(Outcome::Failed { message, transient })
    }

    /// Downloads the primary audio/video and each extra audio-only track into a
    /// staging folder, then muxes everything into one MP4 with ffmpeg. Finished
    /// stages are reused on retries.
    async fn attempt_thugtv_audio_tracks<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        job: &Job,
        plan: &thugtv_resolve::DownloadPlan,
        signal: &mut watch::Receiver<Signal>,
    ) -> Outcome {
        let data_dir = match app.path().app_data_dir() {
            Ok(dir) => dir,
            Err(e) => {
                return Outcome::Failed {
                    message: format!("no se pudo preparar la carpeta temporal: {e}"),
                    transient: false,
                };
            }
        };
        let staging = data_dir.join("tmp").join(format!("thugtv-{}", job.id));
        if let Err(e) = tokio::fs::create_dir_all(&staging).await {
            return Outcome::Failed {
                message: format!("no se pudo crear {}: {e}", staging.display()),
                transient: false,
            };
        }
        let total = if plan.video.is_some() {
            2 + plan.extra_audios.len()
        } else {
            1 + plan.extra_audios.len()
        };

        if let Some(video) = &plan.video {
            if staged_file(&staging, "video").is_none() {
                let template = staging.join("video.%(ext)s");
                let mut cmd = tools::command(tools::ytdlp());
                if let Some(dir) = tools::managed_ffmpeg_dir() {
                    cmd.arg("--ffmpeg-location").arg(dir);
                }
                cmd.args(thugtv_resolve::video_only_download_args(
                    video,
                    &plan.referer,
                    &template,
                    PROGRESS_TEMPLATE,
                ));
                let err = match self.run_ytdlp(app, job, &mut cmd, (0, total), signal).await {
                    Ok(err) => err,
                    Err(outcome) => return outcome,
                };
                if staged_file(&staging, "video").is_none() {
                    return ytdlp_missing_output(job, &err);
                }
            }
            for (index, audio) in std::iter::once(&plan.primary)
                .chain(plan.extra_audios.iter())
                .enumerate()
            {
                let stem = format!("audio-{}", index + 1);
                if staged_file(&staging, &stem).is_some() {
                    continue;
                }
                let template = staging.join(format!("{stem}.%(ext)s"));
                let mut cmd = tools::command(tools::ytdlp());
                if let Some(dir) = tools::managed_ffmpeg_dir() {
                    cmd.arg("--ffmpeg-location").arg(dir);
                }
                cmd.args(thugtv_resolve::audio_only_download_args(
                    audio,
                    &plan.referer,
                    &template,
                    PROGRESS_TEMPLATE,
                ));
                let err = match self
                    .run_ytdlp(app, job, &mut cmd, (index + 1, total), signal)
                    .await
                {
                    Ok(err) => err,
                    Err(outcome) => return outcome,
                };
                if staged_file(&staging, &stem).is_none() {
                    return ytdlp_missing_output(job, &err);
                }
            }
        } else {
            if staged_file(&staging, "primary").is_none() {
                let template = staging.join("primary.%(ext)s");
                let mut cmd = tools::command(tools::ytdlp());
                if let Some(dir) = tools::managed_ffmpeg_dir() {
                    cmd.arg("--ffmpeg-location").arg(dir);
                }
                cmd.args(thugtv_resolve::download_args(
                    plan,
                    &template,
                    PROGRESS_TEMPLATE,
                ));
                let err = match self.run_ytdlp(app, job, &mut cmd, (0, total), signal).await {
                    Ok(err) => err,
                    Err(outcome) => return outcome,
                };
                if staged_file(&staging, "primary").is_none() {
                    return ytdlp_missing_output(job, &err);
                }
            }
            for (index, audio) in plan.extra_audios.iter().enumerate() {
                let stem = format!("audio-{}", index + 1);
                if staged_file(&staging, &stem).is_some() {
                    continue;
                }
                let template = staging.join(format!("{stem}.%(ext)s"));
                let mut cmd = tools::command(tools::ytdlp());
                if let Some(dir) = tools::managed_ffmpeg_dir() {
                    cmd.arg("--ffmpeg-location").arg(dir);
                }
                cmd.args(thugtv_resolve::audio_only_download_args(
                    audio,
                    &plan.referer,
                    &template,
                    PROGRESS_TEMPLATE,
                ));
                let err = match self
                    .run_ytdlp(app, job, &mut cmd, (index + 1, total), signal)
                    .await
                {
                    Ok(err) => err,
                    Err(outcome) => return outcome,
                };
                if staged_file(&staging, &stem).is_none() {
                    return ytdlp_missing_output(job, &err);
                }
            }
        }

        let mut inputs = Vec::with_capacity(total);
        let video_input = if plan.video.is_some() {
            for (index, audio) in std::iter::once(&plan.primary)
                .chain(plan.extra_audios.iter())
                .enumerate()
            {
                let stem = format!("audio-{}", index + 1);
                let Some(path) = staged_file(&staging, &stem) else {
                    return ytdlp_missing_output(job, "");
                };
                inputs.push(thugtv_resolve::MuxInput {
                    path,
                    lang: audio.lang.clone(),
                    label: audio.label.clone(),
                });
            }
            let Some(video) = staged_file(&staging, "video") else {
                return ytdlp_missing_output(job, "");
            };
            Some(video)
        } else {
            let Some(primary) = staged_file(&staging, "primary") else {
                return ytdlp_missing_output(job, "");
            };
            inputs.push(thugtv_resolve::MuxInput {
                path: primary,
                lang: plan.primary.lang.clone(),
                label: plan.primary.label.clone(),
            });
            for (index, audio) in plan.extra_audios.iter().enumerate() {
                let stem = format!("audio-{}", index + 1);
                let Some(path) = staged_file(&staging, &stem) else {
                    return ytdlp_missing_output(job, "");
                };
                inputs.push(thugtv_resolve::MuxInput {
                    path,
                    lang: audio.lang.clone(),
                    label: audio.label.clone(),
                });
            }
            None
        };

        let Some(ffmpeg) = tools::ffmpeg() else {
            return Outcome::Failed {
                message: "falta ffmpeg para unir las pistas de audio; instálalo desde Ajustes"
                    .to_string(),
                transient: false,
            };
        };
        let temp = job.output.with_extension("mp4.part");
        let _ = tokio::fs::remove_file(&temp).await;
        let mut cmd = tools::command(ffmpeg);
        let merge_args = if let Some(video) = &video_input {
            thugtv_resolve::merge_video_audio_args(video, &inputs, &temp)
        } else {
            thugtv_resolve::merge_audio_args(&inputs, &temp)
        };
        cmd.args(merge_args);
        cmd.stdout(Stdio::null());
        cmd.stderr(Stdio::piped());
        cmd.kill_on_drop(true);
        let output = tokio::select! {
            r = cmd.output() => r,
            _ = signal.changed() => {
                let _ = tokio::fs::remove_file(&temp).await;
                return stop_outcome(*signal.borrow());
            }
        };
        let output = match output {
            Ok(output) => output,
            Err(e) => {
                let _ = tokio::fs::remove_file(&temp).await;
                return Outcome::Failed {
                    message: format!("no se pudo ejecutar ffmpeg ({e}); instálalo desde Ajustes"),
                    transient: false,
                };
            }
        };
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let detail = stderr
                .lines()
                .rev()
                .map(str::trim)
                .find(|line| !line.is_empty())
                .unwrap_or("");
            log::warn!(
                "{}: ffmpeg falló al unir las pistas de audio: {}",
                job.label(),
                stderr.trim()
            );
            let _ = tokio::fs::remove_file(&temp).await;
            let message = if detail.is_empty() {
                "ffmpeg no pudo unir las pistas de audio".to_string()
            } else {
                format!("ffmpeg no pudo unir las pistas de audio: {detail}")
            };
            return Outcome::Failed {
                message,
                transient: false,
            };
        }
        if tokio::fs::try_exists(&job.output).await.unwrap_or(false)
            && let Err(e) = tokio::fs::remove_file(&job.output).await
        {
            let _ = tokio::fs::remove_file(&temp).await;
            return Outcome::Failed {
                message: format!("no se pudo reemplazar {}: {e}", job.output.display()),
                transient: false,
            };
        }
        if let Err(e) = tokio::fs::rename(&temp, &job.output).await {
            let _ = tokio::fs::remove_file(&temp).await;
            return Outcome::Failed {
                message: format!("no se pudo guardar {}: {e}", job.output.display()),
                transient: false,
            };
        }
        remove_partials(&job.output);
        if let Err(e) = tokio::fs::remove_dir_all(&staging).await {
            log::warn!("no se pudo limpiar {}: {e}", staging.display());
        }
        Outcome::Finished(Status::Done)
    }

    /// Un intento de una descarga de PelisForte en la ventana integrada (Byse y enlaces):
    /// resuelve la página, abre la ventana y espera a que el usuario descargue el archivo.
    async fn attempt_web<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        job: &Job,
        web: &PelisWebJob,
        signal: &mut watch::Receiver<Signal>,
    ) -> Outcome {
        self.set_status(app, job.id, Status::Resolving);
        let page = tokio::select! {
            r = resolve::web_page(&self.client, web.kind, &web.source_url) => r,
            _ = signal.changed() => return stop_outcome(*signal.borrow()),
        };
        let page = match page {
            Ok(p) => p,
            Err(e) => {
                log::warn!("{}: no se pudo preparar {}: {e}", job.label(), web.server);
                let transient = matches!(e, JkError::Unavailable(_));
                return Outcome::Failed {
                    message: e.to_string(),
                    transient,
                };
            }
        };
        if let Some(dir) = job.output.parent()
            && let Err(e) = tokio::fs::create_dir_all(dir).await
        {
            return Outcome::Failed {
                message: format!("no se pudo crear {}: {e}", dir.display()),
                transient: false,
            };
        }
        // Solo se abre una ventana integrada cada vez
        let _session = tokio::select! {
            guard = self.webdl.lock() => guard,
            _ = signal.changed() => return stop_outcome(*signal.borrow()),
        };
        let temp = job.output.with_extension("mp4.part");
        let _ = tokio::fs::remove_file(&temp).await;
        self.set_status(
            app,
            job.id,
            Status::Downloading {
                percent: None,
                speed: None,
                eta: None,
                size: None,
            },
        );
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        if let Err(e) = self.webdl.open(app, &page, &temp, tx) {
            self.webdl.end(app);
            return Outcome::Failed {
                message: e,
                transient: false,
            };
        }
        log::info!("{}: ventana integrada abierta en {page}", job.label());
        let outcome = tokio::select! {
            event = rx.recv() => match event {
                Some(webdl::Event::Finished { success: true }) => {
                    match finish_web_download(&temp, &job.output).await {
                        Ok(()) => Outcome::Finished(Status::Done),
                        Err(message) => Outcome::Failed { message, transient: false },
                    }
                }
                Some(webdl::Event::Finished { success: false }) => Outcome::Failed {
                    message: format!(
                        "la descarga en {} desde la ventana integrada falló",
                        web.server
                    ),
                    transient: false,
                },
                Some(webdl::Event::Closed) | None => Outcome::Paused,
            },
            _ = signal.changed() => stop_outcome(*signal.borrow()),
        };
        self.webdl.end(app);
        if !matches!(&outcome, Outcome::Finished(_)) {
            let _ = tokio::fs::remove_file(&temp).await;
        }
        outcome
    }
}

/// Ruta de un título de ThugTV: las películas siempre van en su carpeta
/// (`<Título (Año)>/<Título (Año)>.mp4`); las series siguen el formato elegido.
fn thugtv_output_path(
    library_dir: &Path,
    layout: Layout,
    name: &str,
    is_movie: bool,
    season: u32,
    episode: u32,
) -> PathBuf {
    if is_movie {
        library::output_path(library_dir, Layout::Simple, name, true, season, episode)
    } else {
        library::output_path(library_dir, layout, name, false, season, episode)
    }
}

/// Resuelve los datos actuales de un trabajo de ThugTV (ficha + servidor elegido).
async fn resolve_thugtv(
    client: &JkClient,
    job: &ThugtvJob,
    is_movie: bool,
    season: u32,
    episode: u32,
) -> crate::jkanime::Result<thugtv_resolve::DownloadPlan> {
    let info = detail::fetch_info(client, &job.url).await?;
    let (season, episode) = if is_movie {
        (None, None)
    } else {
        (Some(season), Some(episode))
    };
    thugtv_resolve::resolve(
        client,
        &info,
        season,
        episode,
        job.server,
        &job.audios,
        &job.subtitles,
        job.height,
    )
    .await
}

/// Finds a finished yt-dlp artifact in a staging folder by stem (`primary`,
/// `audio-1`), ignoring partial downloads and metadata files.
pub fn staged_file(dir: &Path, stem: &str) -> Option<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .filter(|path| {
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                return false;
            };
            path.file_stem().and_then(|stem| stem.to_str()) == Some(stem)
                && !name.contains(".part")
                && !name.ends_with(".ytdl")
        })
        .collect();
    found.sort();
    found.into_iter().next()
}

/// Maps a stage's 0–100 progress onto its slice of the overall download.
fn scale_progress(status: Status, stage: usize, total: usize) -> Status {
    let total = total.max(1);
    match status {
        Status::Downloading {
            percent: Some(percent),
            speed,
            eta,
            size,
        } => {
            let stage = stage.min(total.saturating_sub(1)) as f64;
            let overall = (stage + percent.clamp(0.0, 100.0) / 100.0) / total as f64 * 100.0;
            Status::Downloading {
                percent: Some(overall.clamp(0.0, 100.0)),
                speed,
                eta,
                size,
            }
        }
        other => other,
    }
}

fn ytdlp_transient(job: &Job, message: &str) -> bool {
    if job.yt_format.is_some() {
        !youtube::is_permanent_error(message)
    } else {
        !message.contains("Unsupported URL")
    }
}

fn ytdlp_missing_output(job: &Job, err: &str) -> Outcome {
    let message = if err.is_empty() {
        "yt-dlp terminó sin generar el archivo".to_string()
    } else {
        err.to_string()
    };
    Outcome::Failed {
        transient: ytdlp_transient(job, &message),
        message,
    }
}

/// Mueve lo descargado en la ventana integrada al archivo final de la película.
async fn finish_web_download(temp: &Path, output: &Path) -> Result<(), String> {
    let meta = tokio::fs::metadata(temp)
        .await
        .map_err(|e| format!("la ventana integrada no guardó la descarga: {e}"))?;
    if meta.len() == 0 {
        return Err("la ventana integrada guardó un archivo vacío".into());
    }
    if tokio::fs::try_exists(output).await.unwrap_or(false) {
        tokio::fs::remove_file(output)
            .await
            .map_err(|e| format!("no se pudo reemplazar {}: {e}", output.display()))?;
    }
    tokio::fs::rename(temp, output).await.map_err(|e| {
        format!(
            "no se pudo guardar la descarga en {}: {e}",
            output.display()
        )
    })?;
    remove_partials(output);
    Ok(())
}

/// Resultado final de un episodio, para el resumen de la notificación.
enum Final {
    Done,
    Skipped,
    Failed,
}

fn plural(n: u32) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// Estado final si el trabajador recibió una orden de parar.
fn stop_status(signal: Signal) -> Option<Status> {
    match signal {
        Signal::Run => None,
        Signal::Pause => Some(Status::Paused),
        Signal::Cancel => Some(Status::Cancelled),
    }
}

fn stop_outcome(signal: Signal) -> Outcome {
    match signal {
        Signal::Cancel => Outcome::Cancelled,
        _ => Outcome::Paused,
    }
}

/// Notificación de escritorio (si el plugin está cargado; en tests no lo está).
pub fn notify<R: Runtime>(app: &AppHandle<R>, title: &str, body: &str) {
    use tauri_plugin_notification::NotificationExt;
    if app
        .try_state::<tauri_plugin_notification::Notification<R>>()
        .is_some()
    {
        let _ = app.notification().builder().title(title).body(body).show();
    }
}

const PROGRESS_TEMPLATE: &str = "download:TW|%(progress.downloaded_bytes)s|%(progress.total_bytes)s|\
%(progress.total_bytes_estimate)s|%(progress.speed)s|%(progress.eta)s|\
%(progress.fragment_index)s|%(progress.fragment_count)s";

/// Interpreta una línea de progreso de yt-dlp generada con `PROGRESS_TEMPLATE`.
pub fn parse_progress(line: &str) -> Option<Status> {
    let rest = line.trim().strip_prefix("TW|")?;
    let f: Vec<Option<f64>> = rest
        .split('|')
        .map(|v| v.trim().parse::<f64>().ok())
        .collect();
    if f.len() < 7 {
        return None;
    }
    let (done, total, estimate, speed, eta, frag, frags) =
        (f[0], f[1], f[2], f[3], f[4], f[5], f[6]);
    // En HLS el tamaño total es una estimación muy variable al principio (64 MB y luego
    // 612 MB en la misma descarga): los fragmentos dan un porcentaje más estable.
    let percent = match (frag, frags) {
        (Some(i), Some(n)) if n > 0.0 => Some(i / n * 100.0),
        _ => match (done, total.or(estimate)) {
            (Some(d), Some(t)) if t > 0.0 => Some(d / t * 100.0),
            _ => None,
        },
    }
    .map(|p| p.clamp(0.0, 100.0));
    // En HLS `total_bytes` suele ser NA y solo hay una estimación (`total_bytes_estimate`).
    let size = total.or(estimate).filter(|v| *v > 0.0).map(|v| v as u64);
    Some(Status::Downloading {
        percent,
        speed,
        eta: eta.map(|e| e.max(0.0) as u64),
        size,
    })
}

/// Un episodio está completo si el MP4 existe, no quedan restos `.part` y, si ffprobe
/// está disponible, el archivo es un vídeo válido (mismo criterio que el script).
pub async fn is_complete(output: &Path) -> bool {
    if !tokio::fs::try_exists(output).await.unwrap_or(false) {
        return false;
    }
    if has_partials(output) {
        return false;
    }
    let Some(ffprobe) = tools::ffprobe() else {
        return true; // sin ffprobe, damos por bueno el archivo existente
    };
    match tools::command(ffprobe)
        .args(["-v", "error"])
        .arg(output)
        .output()
        .await
    {
        Ok(out) => out.status.success(),
        Err(_) => true,
    }
}

/// Archivos temporales de yt-dlp de un episodio (`<nombre>.mp4.part`, `…part-Frag12.part`,
/// `.ytdl`).
fn partials(output: &Path) -> Vec<PathBuf> {
    let (Some(dir), Some(stem)) = (output.parent(), output.file_stem().and_then(|s| s.to_str()))
    else {
        return Vec::new();
    };
    std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| {
                    let n = e.file_name().to_string_lossy().to_string();
                    n.starts_with(&format!("{stem}."))
                        && (n.contains(".part") || n.ends_with(".ytdl"))
                })
                .map(|e| e.path())
                .collect()
        })
        .unwrap_or_default()
}

fn has_partials(output: &Path) -> bool {
    !partials(output).is_empty()
}

/// ¿Quedan restos de descarga junto al archivo? (lo usa la biblioteca de YouTube)
pub fn has_leftovers(output: &Path) -> bool {
    has_partials(output)
}

fn remove_partials(output: &Path) {
    for p in partials(output) {
        match std::fs::remove_file(&p) {
            Ok(()) => log::info!("borrado resto de descarga: {}", p.display()),
            Err(e) => log::warn!("no se pudo borrar {}: {e}", p.display()),
        }
    }
}

/// Episodios de un anime que ya están completos en la biblioteca.
pub async fn episodes_on_disk(
    library_dir: &Path,
    layout: Layout,
    anime: &str,
    is_movie: bool,
    season: u32,
    numbers: &[u32],
) -> Vec<u32> {
    let mut present = Vec::new();
    for &n in numbers {
        let p = library::output_path(library_dir, layout, anime, is_movie, season, n);
        if tokio::fs::try_exists(&p).await.unwrap_or(false) && !has_partials(&p) {
            present.push(n);
        }
    }
    present
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pct(line: &str) -> (Option<f64>, Option<f64>, Option<u64>, Option<u64>) {
        match parse_progress(line) {
            Some(Status::Downloading {
                percent,
                speed,
                eta,
                size,
            }) => (percent, speed, eta, size),
            other => panic!("no es progreso: {other:?}"),
        }
    }

    #[test]
    fn progress_lines_from_real_ytdlp_hls() {
        // Líneas reales de yt-dlp 2026.10.21 descargando un .m3u8 de jkanime
        let (p, s, e, size) = pct("TW|1024|NA|64736672.0|362.55415878467|NA|0|364");
        assert_eq!(p, Some(0.0));
        assert!(s.unwrap() > 300.0);
        assert_eq!(e, None);
        assert_eq!(size, Some(64736672), "sin total_bytes se usa la estimación");
        let (p, _, e, size) =
            pct("TW|5238514|NA|612627834.0|582273.5663224835|1071.8373871652145|4|364");
        assert!((p.unwrap() - 4.0 / 364.0 * 100.0).abs() < 1e-9);
        assert_eq!(e, Some(1071));
        assert_eq!(size, Some(612627834));
    }

    #[test]
    fn progress_without_fragments_uses_bytes() {
        let (p, _, _, size) = pct("TW|50|100|999|10|5|NA|NA");
        assert_eq!(p, Some(50.0));
        assert_eq!(size, Some(100), "total_bytes manda sobre la estimación");
        let (_, _, _, size) = pct("TW|50|NA|NA|10|5|NA|NA");
        assert_eq!(size, None);
    }

    #[test]
    fn saved_downloading_without_size_still_loads() {
        let status: Status = serde_json::from_str(
            r#"{"state":"downloading","percent":30.0,"speed":1024.0,"eta":90}"#,
        )
        .unwrap();
        assert!(matches!(
            status,
            Status::Downloading {
                percent: Some(p),
                size: None,
                ..
            } if (p - 30.0).abs() < 1e-9
        ));
    }

    #[test]
    fn leftover_fragments_are_found_and_removed() {
        let dir = std::env::temp_dir().join(format!("remo-partials-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("Higurashi - S01E20.mp4");
        let keep = dir.join("Higurashi - S01E21.mp4.part-Frag3.part");
        std::fs::write(&out, b"mp4").unwrap();
        std::fs::write(dir.join("Higurashi - S01E20.mp4.part-Frag295.part"), b"x").unwrap();
        std::fs::write(dir.join("Higurashi - S01E20.mp4.ytdl"), b"x").unwrap();
        std::fs::write(&keep, b"x").unwrap();

        assert!(has_partials(&out));
        remove_partials(&out);
        assert!(!has_partials(&out));
        assert!(out.exists(), "el vídeo no se toca");
        assert!(keep.exists(), "los restos de otro episodio no se tocan");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scaled_progress_spans_all_stages() {
        let pct = |percent: f64, stage: usize, total: usize| match scale_progress(
            Status::Downloading {
                percent: Some(percent),
                speed: Some(1.0),
                eta: Some(2),
                size: Some(1234),
            },
            stage,
            total,
        ) {
            Status::Downloading {
                percent: Some(value),
                size,
                ..
            } => {
                assert_eq!(size, Some(1234), "el tamaño se conserva al escalar");
                value
            }
            other => panic!("no es progreso: {other:?}"),
        };
        assert_eq!(pct(0.0, 0, 2), 0.0);
        assert_eq!(pct(50.0, 0, 2), 25.0);
        assert_eq!(pct(100.0, 0, 2), 50.0);
        assert_eq!(pct(50.0, 1, 2), 75.0);
        assert_eq!(pct(100.0, 1, 2), 100.0);
        assert_eq!(pct(100.0, 0, 1), 100.0);
        let none = scale_progress(
            Status::Downloading {
                percent: None,
                speed: None,
                eta: None,
                size: None,
            },
            1,
            2,
        );
        assert!(matches!(none, Status::Downloading { percent: None, .. }));
    }

    #[test]
    fn non_progress_lines_are_ignored() {
        assert!(parse_progress("[download] Destination: x.mp4").is_none());
        assert!(parse_progress("").is_none());
    }

    #[tokio::test]
    async fn valid_file_with_leftovers_is_not_complete() {
        let dir = std::env::temp_dir().join(format!("remo-complete-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("Elfen Lied - S01E01.mp4");
        let made = std::process::Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=black:s=64x64:d=1",
                "-y",
            ])
            .arg(&out)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !made {
            eprintln!("ffmpeg no disponible: prueba omitida");
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        assert!(
            is_complete(&out).await,
            "un MP4 válido sin restos está completo"
        );
        // Restos de un intento anterior: mientras existan, la descarga no se da por terminada
        std::fs::write(out.with_extension("mp4.part"), b"resto").unwrap();
        assert!(!is_complete(&out).await);
        remove_partials(&out);
        assert!(
            is_complete(&out).await,
            "al quitar los restos vuelve a estar completo"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
