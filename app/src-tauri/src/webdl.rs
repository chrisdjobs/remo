//! Descargas interactivas en una ventana integrada de Remo: las páginas de Byse y de los
//! enlaces externos (Megaup, 1fichier…) se abren como en un navegador y lo que el usuario
//! descarga allí se guarda en el archivo final de la película.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use tauri::webview::{DownloadEvent, NewWindowResponse};
use tauri::{AppHandle, Manager, Runtime, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tokio::sync::{OwnedMutexGuard, mpsc};

/// Prefijo de la etiqueta de la ventana integrada (nunca es "main").
const WINDOW_PREFIX: &str = "webdl";
/// Título fijo de la ventana: deja claro que es una página externa abierta por Remo.
const WINDOW_TITLE: &str = "Descarga en ventana integrada — Remo";

/// Avisos de la sesión que espera el trabajador de la descarga.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// La página terminó una descarga (bien o mal).
    Finished { success: bool },
    /// El usuario cerró la ventana antes de terminar.
    Closed,
}

struct Active {
    /// Identificador de la sesión; los avisos de ventanas antiguas se ignoran.
    session: u64,
    label: String,
    /// Archivo temporal donde WebKit escribe la descarga.
    temp: PathBuf,
    /// URL de la descarga que está bajando la página.
    url: Option<String>,
    /// El usuario está cerrando la ventana (la descarga cancelada no es un error).
    closing: bool,
    events: mpsc::UnboundedSender<Event>,
}

#[derive(Default)]
struct State {
    active: Option<Active>,
    next_session: u64,
}

/// Estado compartido de las sesiones de descarga en ventana integrada.
///
/// En Linux los manejadores de descarga viven en el contexto WebKit compartido entre
/// ventanas y pueden acumularse: todos leen la sesión activa de este estado.
#[derive(Clone, Default)]
pub struct WebDownloads {
    state: Arc<Mutex<State>>,
    /// Solo una sesión interactiva (una ventana) cada vez.
    lock: Arc<tokio::sync::Mutex<()>>,
}

impl WebDownloads {
    /// Espera el turno para abrir la ventana de esta sesión.
    pub async fn lock(&self) -> OwnedMutexGuard<()> {
        self.lock.clone().lock_owned().await
    }

    /// Abre la ventana integrada en `page` para la sesión actual. La descarga que
    /// inicie la página se guardará en `temp`.
    pub fn open<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        page: &str,
        temp: &Path,
        events: mpsc::UnboundedSender<Event>,
    ) -> Result<(), String> {
        let url = url::Url::parse(page).map_err(|e| format!("URL inválida: {e}"))?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(format!("URL no válida para la ventana integrada: {page}"));
        }
        let (session, label) = {
            let mut st = self
                .state
                .lock()
                .map_err(|_| "estado de la ventana integrada bloqueado".to_string())?;
            if st.active.is_some() {
                return Err("ya hay una descarga abierta en la ventana integrada".into());
            }
            st.next_session += 1;
            let session = st.next_session;
            let label = format!("{WINDOW_PREFIX}-{session}");
            st.active = Some(Active {
                session,
                label: label.clone(),
                temp: temp.to_path_buf(),
                url: None,
                closing: false,
                events,
            });
            (session, label)
        };
        if let Err(e) = self.build_window(app, url, &label, session) {
            self.end(app);
            return Err(e);
        }
        log::info!("ventana integrada abierta ({label}) en {page}");
        Ok(())
    }

    /// Cierra la sesión activa (si la hay) y destruye su ventana, cancelando lo que
    /// estuviera descargándose.
    pub fn end<R: Runtime>(&self, app: &AppHandle<R>) {
        let label = self
            .state
            .lock()
            .ok()
            .and_then(|mut st| st.active.take())
            .map(|a| a.label);
        if let Some(label) = label
            && let Some(window) = app.get_webview_window(&label)
        {
            let _ = window.destroy();
        }
    }

    fn build_window<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        url: url::Url,
        label: &str,
        session: u64,
    ) -> Result<(), String> {
        let dl_state = self.state.clone();
        let popup_app = app.clone();
        let popup_label = label.to_string();
        let window = WebviewWindowBuilder::new(app, label, WebviewUrl::External(url))
            .title(WINDOW_TITLE)
            .inner_size(1040.0, 760.0)
            .initialization_script(WINDOW_OPEN_SCRIPT)
            .on_download(move |_webview, event| handle_download(&dl_state, event))
            .on_new_window(move |target, _features| {
                follow_popup(popup_app.clone(), popup_label.clone(), target);
                NewWindowResponse::Deny
            })
            .build()
            .map_err(|e| format!("no se pudo abrir la ventana integrada: {e}"))?;
        let state = self.state.clone();
        window.on_window_event(move |event| match event {
            WindowEvent::CloseRequested { .. } => {
                if let Ok(mut st) = state.lock()
                    && let Some(active) = st.active.as_mut().filter(|a| a.session == session)
                {
                    active.closing = true;
                }
            }
            WindowEvent::Destroyed => {
                let closed = state.lock().ok().and_then(|mut st| {
                    if st.active.as_ref().is_some_and(|a| a.session == session) {
                        st.active.take()
                    } else {
                        None
                    }
                });
                if let Some(active) = closed {
                    let _ = active.events.send(Event::Closed);
                }
            }
            _ => {}
        });
        let _ = window.set_focus();
        Ok(())
    }
}

/// Una ventana emergente (el `window.open` del stream de Byse o un enlace `_blank`): no
/// se abre otra ventana; si es del mismo sitio o un stream de Byse, se carga en la
/// ventana actual para que su descarga pase por `on_download`.
fn follow_popup<R: Runtime>(app: AppHandle<R>, label: String, target: url::Url) {
    if !matches!(target.scheme(), "http" | "https") {
        return;
    }
    tauri::async_runtime::spawn(async move {
        let Some(window) = app.get_webview_window(&label) else {
            return;
        };
        let same_host = window
            .url()
            .ok()
            .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
            .zip(target.host_str().map(str::to_ascii_lowercase))
            .is_some_and(|(a, b)| a == b);
        let is_stream = target.path().contains("/api/videos/stream/");
        if same_host || is_stream {
            let _ = window.navigate(target);
        }
    });
}

/// Decide el destino de las descargas de la sesión activa. Los manejadores de ventanas
/// antiguas también llegan aquí, así que solo actúa si hay sesión activa.
fn handle_download(state: &Arc<Mutex<State>>, event: DownloadEvent<'_>) -> bool {
    match event {
        DownloadEvent::Requested { url, destination } => {
            if !matches!(url.scheme(), "http" | "https") {
                return false;
            }
            let Ok(mut st) = state.lock() else {
                return false;
            };
            let Some(active) = st.active.as_mut() else {
                return false;
            };
            *destination = active.temp.clone();
            active.url = Some(url.to_string());
            true
        }
        DownloadEvent::Finished { url, success, .. } => {
            let Ok(st) = state.lock() else {
                return true;
            };
            let Some(active) = st.active.as_ref() else {
                return true;
            };
            if active.closing || active.url.as_deref() != Some(url.as_str()) {
                return true;
            }
            let _ = active.events.send(Event::Finished { success });
            true
        }
        _ => true,
    }
}

/// Byse abre el stream con `window.open(..., "_blank")`: en Remo se carga en esta misma
/// ventana para que WebKit lo trate como descarga y se guarde en la biblioteca. El
/// resto de ventanas emergentes (anuncios de Megaup, 1fichier…) se ignoran.
const WINDOW_OPEN_SCRIPT: &str = r#"
(function () {
  window.open = function (url) {
    try {
      if (url) {
        var target = new URL(String(url), window.location.href);
        var stream = target.pathname.indexOf("/api/videos/stream/") !== -1;
        if (stream && target.origin === window.location.origin) {
          window.location.assign(target.href);
        }
      }
    } catch (e) {}
    return null;
  };
})();
"#;
