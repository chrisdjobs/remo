//! Pruebas del gestor de descargas con una app de Tauri simulada.
//!
//!   cargo test --test downloads                         (sin red)
//!   cargo test --test downloads -- --ignored --nocapture (descarga real unos segundos)

// Usa `tauri::test::mock_app`: en Windows los binarios de test no llevan el manifiesto
// de la app y Windows no los arranca (STATUS_ENTRYPOINT_NOT_FOUND). La lógica es la
// misma en ambos sistemas, así que estos tests se ejecutan solo fuera de Windows.
#![cfg(not(windows))]

use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use remo_lib::download::{
    DownloadManager, EpisodeRequest, Job, PelisJob, PelisRequest, PelisWebJob, PelisWebKind,
    PelisWebRequest, Status, ThugtvJob, ThugtvRequest, YoutubeRequest, staged_file,
};
use remo_lib::jkanime::JkClient;
use remo_lib::library::{self, Layout};
use remo_lib::thugtv::resolve::{Server, SubtitleOption};
use remo_lib::tools;
use remo_lib::youtube::{AudioCodec, YtFormat, YtItem};

fn temp_library(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("remo-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn request(episode: u32) -> EpisodeRequest {
    EpisodeRequest {
        anime: "Elfen Lied".into(),
        anime_url: "https://jkanime.net/elfen-lied".into(),
        is_movie: false,
        season: 1,
        episode,
    }
}

async fn wait_for(dm: &DownloadManager, id: u64, secs: u64, pred: impl Fn(&Status) -> bool) -> Job {
    let start = Instant::now();
    loop {
        let job = dm.jobs().into_iter().find(|j| j.id == id).expect("trabajo");
        if pred(&job.status) || start.elapsed() > Duration::from_secs(secs) {
            return job;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

#[tokio::test]
async fn duplicate_requests_are_ignored_while_active() {
    let app = tauri::test::mock_app();
    let dm = DownloadManager::new(1, JkClient::new(), None);
    let lib = temp_library("dup");
    // Concurrencia 1: el segundo queda en cola, y repetirlo no crea otro trabajo
    let first = dm.enqueue(
        app.handle(),
        &lib,
        Layout::Jellyfin,
        vec![request(1), request(2)],
    );
    let again = dm.enqueue(app.handle(), &lib, Layout::Jellyfin, vec![request(2)]);
    assert_eq!(first.len(), 2);
    assert!(again.is_empty(), "el episodio 2 ya estaba en cola");
    for id in first {
        dm.cancel(app.handle(), id);
    }
    let _ = std::fs::remove_dir_all(lib);
}

#[tokio::test]
async fn existing_complete_file_is_skipped() {
    let app = tauri::test::mock_app();
    let dm = DownloadManager::new(1, JkClient::new(), None);
    let lib = temp_library("skip");
    // Un MP4 válido mínimo generado con ffmpeg (si no hay ffmpeg, se omite la prueba)
    let out = library::episode_path(&lib, "Elfen Lied", 1, 3);
    std::fs::create_dir_all(out.parent().unwrap()).unwrap();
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
        return;
    }
    let ids = dm.enqueue(app.handle(), &lib, Layout::Jellyfin, vec![request(3)]);
    let job = wait_for(&dm, ids[0], 20, |s| {
        matches!(s, Status::Skipped | Status::Failed { .. })
    })
    .await;
    assert!(
        matches!(job.status, Status::Skipped),
        "estado: {:?}",
        job.status
    );
    let _ = std::fs::remove_dir_all(lib);
}

#[tokio::test]
#[ignore = "usa la red y descarga unos segundos de un episodio real"]
async fn live_download_progress_and_cancel() {
    let app = tauri::test::mock_app();
    let dm = DownloadManager::new(1, JkClient::new(), None);
    let lib = temp_library("live");
    let ids = dm.enqueue(app.handle(), &lib, Layout::Jellyfin, vec![request(1)]);
    let id = ids[0];

    let job = wait_for(&dm, id, 120, |s| {
        matches!(s, Status::Downloading { percent: Some(p), .. } if *p > 0.5)
            || matches!(s, Status::Failed { .. })
    })
    .await;
    println!("estado tras arrancar: {:?}", job.status);
    assert!(
        matches!(job.status, Status::Downloading { .. }),
        "no llegó a descargar: {:?}",
        job.status
    );
    println!("destino: {}", job.output.display());
    assert!(
        job.output
            .ends_with("Elfen Lied/Season 01/Elfen Lied - S01E01.mp4")
    );

    // Pausar y reanudar: yt-dlp debe continuar con los fragmentos ya bajados
    dm.pause(app.handle(), id);
    let job = wait_for(&dm, id, 20, |s| matches!(s, Status::Paused)).await;
    println!("estado tras pausar: {:?}", job.status);
    assert!(matches!(job.status, Status::Paused));
    dm.resume(app.handle(), id);
    let job = wait_for(
        &dm,
        id,
        120,
        |s| matches!(s, Status::Downloading { percent: Some(p), .. } if *p > 0.0),
    )
    .await;
    println!("estado tras reanudar: {:?}", job.status);
    assert!(matches!(job.status, Status::Downloading { .. }));

    dm.cancel(app.handle(), id);
    let job = wait_for(&dm, id, 20, |s| matches!(s, Status::Cancelled)).await;
    println!("estado tras cancelar: {:?}", job.status);
    assert!(matches!(job.status, Status::Cancelled));
    let _ = std::fs::remove_dir_all(lib);
}

fn unreachable_request(episode: u32) -> EpisodeRequest {
    // Puerto 9 en local: conexión rechazada, igual que con jkanime caído
    EpisodeRequest {
        anime_url: "http://127.0.0.1:9/elfen-lied".into(),
        ..request(episode)
    }
}

#[tokio::test]
async fn temporary_failure_waits_to_retry() {
    let app = tauri::test::mock_app();
    let dm = DownloadManager::new(1, JkClient::new(), None);
    let lib = temp_library("retry");
    let id = dm.enqueue(
        app.handle(),
        &lib,
        Layout::Jellyfin,
        vec![unreachable_request(1)],
    )[0];
    let job = wait_for(&dm, id, 60, |s| {
        matches!(s, Status::Waiting { .. } | Status::Failed { .. })
    })
    .await;
    match &job.status {
        Status::Waiting {
            attempt, retry_at, ..
        } => {
            assert_eq!(*attempt, 1);
            assert!(*retry_at > 0);
        }
        other => panic!("debería esperar para reintentar, está en {other:?}"),
    }
    // Pausar durante la espera
    dm.pause(app.handle(), id);
    let job = wait_for(&dm, id, 10, |s| matches!(s, Status::Paused)).await;
    assert!(matches!(job.status, Status::Paused), "{:?}", job.status);
    // Cancelar una pausada es inmediato
    dm.cancel(app.handle(), id);
    assert!(matches!(dm.jobs()[0].status, Status::Cancelled));
    let _ = std::fs::remove_dir_all(lib);
}

#[tokio::test]
async fn queue_is_saved_and_restored() {
    let app = tauri::test::mock_app();
    let lib = temp_library("persist");
    let state = lib.join("downloads.json");
    {
        let dm = DownloadManager::new(1, JkClient::new(), Some(state.clone()));
        let ids = dm.enqueue(
            app.handle(),
            &lib,
            Layout::Jellyfin,
            vec![unreachable_request(1), unreachable_request(2)],
        );
        // El segundo queda pausado antes de empezar
        dm.pause(app.handle(), ids[1]);
        wait_for(&dm, ids[1], 10, |s| matches!(s, Status::Paused)).await;
        dm.pause(app.handle(), ids[0]);
        wait_for(&dm, ids[0], 60, |s| matches!(s, Status::Paused)).await;
        dm.resume(app.handle(), ids[0]);
    }
    assert!(state.exists(), "la cola debe guardarse en disco");

    // "Reabrir la app": un gestor nuevo con el mismo archivo
    let dm = DownloadManager::new(1, JkClient::new(), Some(state.clone()));
    dm.restore(app.handle());
    let jobs = dm.jobs();
    assert_eq!(jobs.len(), 2);
    assert!(
        !matches!(jobs[0].status, Status::Paused),
        "el que estaba activo se retoma: {:?}",
        jobs[0].status
    );
    assert!(
        matches!(jobs[1].status, Status::Paused),
        "el pausado sigue pausado: {:?}",
        jobs[1].status
    );
    // Los ids nuevos no chocan con los restaurados
    let new = dm.enqueue(
        app.handle(),
        &lib,
        Layout::Jellyfin,
        vec![unreachable_request(3)],
    );
    assert!(new[0] > jobs.iter().map(|j| j.id).max().unwrap());
    for j in dm.jobs() {
        dm.cancel(app.handle(), j.id);
    }
    let _ = std::fs::remove_dir_all(lib);
}

/// Descarga cortada al 30 %: los restos `.part`/`.ytdl` y el estado `Downloading` quedan
/// guardados; al reabrir la app el trabajo se retoma (no se salta como ya descargado).
#[tokio::test]
async fn interrupted_download_with_partials_is_resumed_after_restore() {
    let app = tauri::test::mock_app();
    let lib = temp_library("resume-parts");
    let state = lib.join("downloads.json");
    let output = library::output_path(&lib, Layout::Jellyfin, "Elfen Lied", false, 1, 1);
    std::fs::create_dir_all(output.parent().unwrap()).unwrap();
    // Lo que deja yt-dlp al cortarse a ~30 %: lo ya bajado, un fragmento a medias y el índice
    let part = output.with_extension("mp4.part");
    std::fs::write(&part, b"fragmentos ya bajados").unwrap();
    std::fs::write(output.with_extension("mp4.part-Frag12.part"), b"a medias").unwrap();
    std::fs::write(
        output.with_extension("mp4.ytdl"),
        br#"{"downloader":{"current_fragment":{"index":12}}}"#,
    )
    .unwrap();
    // La cola tal como quedó guardada al cerrarse la app a media descarga
    let saved = vec![Job {
        id: 1,
        anime: "Elfen Lied".into(),
        anime_url: "http://127.0.0.1:9/elfen-lied".into(),
        is_movie: false,
        season: 1,
        episode: 1,
        output: output.clone(),
        status: Status::Downloading {
            percent: Some(30.0),
            speed: Some(1024.0),
            eta: Some(90),
            size: None,
        },
        attempts: 0,
        video_url: None,
        video_title: None,
        yt_format: None,
        pelis: None,
        pelis_web: None,
        thugtv: None,
    }];
    std::fs::write(&state, serde_json::to_string(&saved).unwrap()).unwrap();

    // "Reabrir la app": gestor nuevo que carga la cola y retoma lo que quedó a medias
    let dm = DownloadManager::new(1, JkClient::new(), Some(state));
    dm.restore(app.handle());
    let jobs = dm.jobs();
    assert_eq!(jobs.len(), 1);
    assert!(
        !matches!(
            jobs[0].status,
            Status::Paused
                | Status::Done
                | Status::Skipped
                | Status::Failed { .. }
                | Status::Cancelled
        ),
        "la descarga cortada debe retomarse, está en {:?}",
        jobs[0].status
    );

    // Sin red la resolución falla de forma temporal: el trabajo sigue vivo y reintenta
    let job = wait_for(&dm, 1, 30, |s| {
        matches!(
            s,
            Status::Waiting { .. } | Status::Failed { .. } | Status::Skipped
        )
    })
    .await;
    match &job.status {
        Status::Waiting { attempt, .. } => assert_eq!(*attempt, 1),
        other => panic!("debería reintentar la descarga cortada, está en {other:?}"),
    }
    // Los restos se conservan para que yt-dlp continúe desde donde se cortó
    assert!(part.is_file());
    assert!(!output.exists());
    dm.cancel(app.handle(), 1);
    let _ = wait_for(&dm, 1, 10, |s| matches!(s, Status::Cancelled)).await;
    let _ = std::fs::remove_dir_all(lib);
}

/// Sirve una lista HLS mínima (`/video.m3u8` y fragmentos `/segN.ts`) en 127.0.0.1 y
/// apunta las rutas pedidas, para comprobar que yt-dlp no rebaja lo ya guardado.
fn hls_server(segments: Vec<Vec<u8>>) -> (String, Arc<Mutex<Vec<String>>>, Arc<AtomicBool>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let stop = Arc::new(AtomicBool::new(false));
    let reqs = requests.clone();
    let stop_flag = stop.clone();
    let count = segments.len();
    std::thread::spawn(move || {
        listener.set_nonblocking(true).unwrap();
        let mut playlist = String::from(
            "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:2\n#EXT-X-MEDIA-SEQUENCE:0\n",
        );
        for i in 1..=count {
            playlist.push_str(&format!("#EXTINF:2.0,\n/seg{i}.ts\n"));
        }
        playlist.push_str("#EXT-X-ENDLIST\n");
        while !stop_flag.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    // Leer hasta la línea de la petición
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 512];
                    while !buf.windows(2).any(|w| w == b"\r\n") && buf.len() < 8192 {
                        match stream.read(&mut chunk) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    }
                    let request = String::from_utf8_lossy(&buf);
                    let path = request
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("")
                        .to_string();
                    let (body, content_type): (Vec<u8>, &str) = if path == "/video.m3u8" {
                        (
                            playlist.clone().into_bytes(),
                            "application/vnd.apple.mpegurl",
                        )
                    } else if let Some(i) = path
                        .strip_prefix("/seg")
                        .and_then(|p| p.strip_suffix(".ts"))
                        .and_then(|n| n.parse::<usize>().ok())
                        .and_then(|n| n.checked_sub(1))
                    {
                        (segments.get(i).cloned().unwrap_or_default(), "video/mp2t")
                    } else {
                        (Vec::new(), "application/octet-stream")
                    };
                    if !path.starts_with("/video.m3u8") {
                        reqs.lock().unwrap().push(path.clone());
                    }
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(&body);
                    let _ = stream.flush();
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5))
                }
                Err(_) => break,
            }
        }
    });
    (
        format!("http://127.0.0.1:{port}/video.m3u8"),
        requests,
        stop,
    )
}

/// Con yt-dlp real (se omite si no está instalado): un vídeo cortado al 50 % se retoma
/// al reabrir la app desde los fragmentos guardados, sin volver a bajar los ya hechos.
#[tokio::test]
async fn ytdlp_resumes_saved_fragments_after_restore() {
    let ytdlp = tools::ytdlp();
    let has_ytdlp = std::process::Command::new(&ytdlp)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success());
    if !has_ytdlp {
        eprintln!("yt-dlp no disponible: prueba omitida");
        return;
    }

    let app = tauri::test::mock_app();
    let lib = temp_library("resume-ytdlp");
    let state = lib.join("downloads.json");
    let segments: Vec<Vec<u8>> = (0..4u8).map(|i| vec![b'a' + i; 1024]).collect();
    let (url, requests, stop) = hls_server(segments.clone());

    let output = library::youtube_output_path(&lib, None, None, "Video", "mp4");
    std::fs::create_dir_all(output.parent().unwrap()).unwrap();
    // Corte al 50 %: 2 de 4 fragmentos ya estaban en el .part y el .ytdl lo apunta
    std::fs::write(output.with_extension("mp4.part"), segments[..2].concat()).unwrap();
    std::fs::write(
        output.with_extension("mp4.ytdl"),
        r#"{"downloader":{"current_fragment":{"index":2}}}"#,
    )
    .unwrap();

    let job = Job {
        id: 1,
        anime: "Video".into(),
        anime_url: url.clone(),
        is_movie: false,
        season: 1,
        episode: 1,
        output: output.clone(),
        status: Status::Downloading {
            percent: Some(50.0),
            speed: Some(1024.0),
            eta: Some(2),
            size: None,
        },
        attempts: 0,
        video_url: Some(url.clone()),
        video_title: Some("Video".into()),
        yt_format: Some(YtFormat::Video { max_height: None }),
        pelis: None,
        pelis_web: None,
        thugtv: None,
    };
    std::fs::write(&state, serde_json::to_string(&[job]).unwrap()).unwrap();

    let dm = DownloadManager::new(1, JkClient::new(), Some(state));
    dm.restore(app.handle());
    let done = wait_for(&dm, 1, 60, |s| {
        matches!(s, Status::Done | Status::Failed { .. })
    })
    .await;
    stop.store(true, Ordering::Relaxed);
    let asked = requests.lock().unwrap().clone();
    let file = std::fs::read(&output).unwrap_or_default();
    let leftovers: Vec<PathBuf> = [
        output.with_extension("mp4.part"),
        output.with_extension("mp4.ytdl"),
    ]
    .into_iter()
    .filter(|p| p.exists())
    .collect();
    let _ = std::fs::remove_dir_all(&lib);

    assert!(
        matches!(done.status, Status::Done),
        "estado: {:?}",
        done.status
    );
    assert_eq!(
        file,
        segments.concat(),
        "el MP4 final debe tener los 4 fragmentos"
    );
    assert!(
        !asked.iter().any(|p| p == "/seg1.ts" || p == "/seg2.ts"),
        "no debe volver a bajar lo ya guardado: {asked:?}"
    );
    assert!(
        asked.iter().any(|p| p == "/seg3.ts") && asked.iter().any(|p| p == "/seg4.ts"),
        "debe bajar solo lo que falta: {asked:?}"
    );
    assert!(
        leftovers.is_empty(),
        "no deben quedar restos: {leftovers:?}"
    );
}

// ---------------------------------------------------------------- YouTube

fn yt_item(url: &str, title: &str, index: u32) -> YtItem {
    YtItem {
        url: url.to_string(),
        title: title.to_string(),
        index: Some(index),
    }
}

fn yt_request(index: u32, format: YtFormat) -> YoutubeRequest {
    YoutubeRequest {
        folder: Some("My List".into()),
        url: "https://www.youtube.com/playlist?list=PL1".into(),
        item: yt_item(
            &format!("https://www.youtube.com/watch?v=a{index}"),
            &format!("Video {index}"),
            index,
        ),
        format,
    }
}

#[test]
fn old_queue_entries_load_without_youtube_fields() {
    let old = r#"[{"id":1,"anime":"Elfen Lied","anime_url":"https://jkanime.net/elfen-lied","is_movie":false,"season":1,"episode":1,"output":"/tmp/Elfen Lied/Season 01/Elfen Lied - S01E01.mp4","status":{"state":"done"},"attempts":0}]"#;
    let jobs: Vec<Job> = serde_json::from_str(old).unwrap();
    assert_eq!(jobs.len(), 1);
    assert!(jobs[0].yt_format.is_none());
    assert!(jobs[0].video_url.is_none());
    assert!(jobs[0].video_title.is_none());
    assert!(jobs[0].pelis.is_none());
    assert!(jobs[0].pelis_web.is_none());
    assert!(jobs[0].thugtv.is_none());
}

#[test]
fn youtube_format_serializes_for_the_frontend() {
    let video = serde_json::to_value(YtFormat::Video {
        max_height: Some(1080),
    })
    .unwrap();
    assert_eq!(video["kind"], "video");
    assert_eq!(video["max_height"], 1080);
    let audio = serde_json::to_value(YtFormat::Audio {
        codec: AudioCodec::M4a,
    })
    .unwrap();
    assert_eq!(audio["kind"], "audio");
    assert_eq!(audio["codec"], "m4a");
}

#[tokio::test]
async fn youtube_jobs_have_their_own_paths_and_are_deduplicated() {
    let app = tauri::test::mock_app();
    let dm = DownloadManager::new(1, JkClient::new(), None);
    let lib = temp_library("yt");
    let ids = dm.enqueue_youtube(
        app.handle(),
        &lib,
        vec![
            yt_request(
                1,
                YtFormat::Video {
                    max_height: Some(720),
                },
            ),
            yt_request(
                2,
                YtFormat::Audio {
                    codec: AudioCodec::Mp3,
                },
            ),
        ],
    );
    assert_eq!(ids.len(), 2);
    let jobs = dm.jobs();
    assert_eq!(jobs[0].anime, "My List");
    assert_eq!(jobs[0].video_title.as_deref(), Some("Video 1"));
    assert_eq!(jobs[0].episode, 1);
    assert!(
        jobs[0].output.ends_with("My List/01 - Video 1.mp4"),
        "{}",
        jobs[0].output.display()
    );
    assert!(
        jobs[1].output.ends_with("My List/02 - Video 2.mp3"),
        "{}",
        jobs[1].output.display()
    );
    // Repetir un vídeo ya encolado no crea otro trabajo
    let again = dm.enqueue_youtube(
        app.handle(),
        &lib,
        vec![yt_request(
            1,
            YtFormat::Video {
                max_height: Some(720),
            },
        )],
    );
    assert!(again.is_empty());
    for j in dm.jobs() {
        dm.cancel(app.handle(), j.id);
    }
    let _ = std::fs::remove_dir_all(lib);
}

// ---------------------------------------------------------------- PelisForte

fn pelis_request(option_url: &str) -> PelisRequest {
    PelisRequest {
        name: "La Odisea (2026)".into(),
        url: "https://www2.pelisforte.se/pelicula/la-odisea-2026-1794173400".into(),
        pelis: PelisJob {
            option_url: option_url.into(),
            language: "Español Latino".into(),
            server: "Vidara".into(),
            height: 1080,
        },
    }
}

#[tokio::test]
async fn pelis_jobs_have_movie_path_and_are_deduplicated() {
    let app = tauri::test::mock_app();
    let dm = DownloadManager::new(1, JkClient::new(), None);
    let lib = temp_library("pelis");
    // Misma película dos veces en la misma cola: solo se encola una
    let ids = dm.enqueue_pelis(
        app.handle(),
        &lib,
        Layout::Simple,
        vec![
            pelis_request("https://mp4.nu/?h=TOKEN"),
            pelis_request("https://mp4.nu/?h=OTRO"),
        ],
    );
    assert_eq!(ids.len(), 1);
    let job = dm.jobs().into_iter().find(|j| j.id == ids[0]).unwrap();
    assert_eq!(job.anime, "La Odisea (2026)");
    assert!(job.is_movie);
    assert_eq!((job.season, job.episode), (1, 1));
    assert!(
        job.output
            .ends_with("La Odisea (2026)/La Odisea (2026).mp4"),
        "{}",
        job.output.display()
    );
    let pelis = job.pelis.clone().expect("datos de PelisForte");
    assert_eq!(pelis.option_url, "https://mp4.nu/?h=TOKEN");
    assert_eq!(pelis.language, "Español Latino");
    assert_eq!(pelis.server, "Vidara");
    assert_eq!(pelis.height, 1080);
    assert_eq!(job.label(), "La Odisea (2026)");
    dm.cancel(app.handle(), ids[0]);
    let _ = std::fs::remove_dir_all(lib);
}

#[tokio::test]
async fn pelis_bad_option_fails_permanently() {
    let app = tauri::test::mock_app();
    let dm = DownloadManager::new(1, JkClient::new(), None);
    let lib = temp_library("pelis-fail");
    // Sin token, la resolución falla antes de hacer ninguna petición de red
    let ids = dm.enqueue_pelis(
        app.handle(),
        &lib,
        Layout::Simple,
        vec![pelis_request("https://mp4.nu/")],
    );
    let job = wait_for(&dm, ids[0], 20, |s| matches!(s, Status::Failed { .. })).await;
    match &job.status {
        Status::Failed { message } => {
            assert!(message.contains("opción sin token"), "mensaje: {message}")
        }
        other => panic!("debería fallar sin reintentar, está en {other:?}"),
    }
    assert_eq!(job.attempts, 1, "un fallo permanente no se reintenta");
    let _ = std::fs::remove_dir_all(lib);
}

fn web_request(kind: PelisWebKind, source_url: &str, server: &str) -> PelisWebRequest {
    PelisWebRequest {
        name: "La Odisea (2026)".into(),
        url: "https://www2.pelisforte.se/pelicula/la-odisea-2026-1794173400".into(),
        pelis_web: PelisWebJob {
            source_url: source_url.into(),
            server: server.into(),
            language: "Español Latino".into(),
            quality: Some("1080-HD".into()),
            kind,
        },
    }
}

#[test]
fn pelis_web_job_serializes_for_the_frontend() {
    let job = PelisWebJob {
        source_url: "https://mp4.nu/download.php?h=TOKEN".into(),
        server: "Megaup".into(),
        language: "Español Latino".into(),
        quality: Some("1080-HD".into()),
        kind: PelisWebKind::Link,
    };
    let value = serde_json::to_value(&job).unwrap();
    assert_eq!(value["kind"], "link");
    assert_eq!(value["source_url"], "https://mp4.nu/download.php?h=TOKEN");
    assert_eq!(value["quality"], "1080-HD");
    assert_eq!(serde_json::to_value(PelisWebKind::Byse).unwrap(), "byse");
    let back: PelisWebJob = serde_json::from_value(value).unwrap();
    assert_eq!(back, job);
    // Una cola sin `quality` (Byse no elige calidad hasta su página) también carga
    let minimal: PelisWebJob = serde_json::from_value(serde_json::json!({
        "source_url": "https://mp4.nu/?h=TOKEN",
        "server": "Byse",
        "language": "Español Latino",
        "kind": "byse"
    }))
    .unwrap();
    assert!(minimal.quality.is_none());
    assert_eq!(minimal.kind, PelisWebKind::Byse);
}

#[tokio::test]
async fn pelis_web_jobs_have_movie_path_and_are_deduplicated() {
    let app = tauri::test::mock_app();
    let dm = DownloadManager::new(1, JkClient::new(), None);
    let lib = temp_library("pelis-web");
    // Origen local sin servidor: el trabajo sigue activo (reintenta) sin salir a la red
    let source = "http://127.0.0.1:9/download.php?h=TOKEN";
    let ids = dm.enqueue_pelis_web(
        app.handle(),
        &lib,
        Layout::Simple,
        vec![
            web_request(PelisWebKind::Link, source, "Megaup"),
            web_request(PelisWebKind::Byse, "http://127.0.0.1:9/?h=OTRO", "Byse"),
        ],
    );
    assert_eq!(ids.len(), 1);
    let job = dm.jobs().into_iter().find(|j| j.id == ids[0]).unwrap();
    assert_eq!(job.anime, "La Odisea (2026)");
    assert!(job.is_movie);
    assert_eq!((job.season, job.episode), (1, 1));
    assert!(job.pelis.is_none());
    assert!(
        job.output
            .ends_with("La Odisea (2026)/La Odisea (2026).mp4"),
        "{}",
        job.output.display()
    );
    let web = job
        .pelis_web
        .clone()
        .expect("datos de la ventana integrada");
    assert_eq!(web.server, "Megaup");
    assert_eq!(web.language, "Español Latino");
    assert_eq!(web.quality.as_deref(), Some("1080-HD"));
    assert_eq!(web.kind, PelisWebKind::Link);
    assert_eq!(job.label(), "La Odisea (2026)");
    // Repetir la misma película mientras sigue activa no crea otro trabajo
    let again = dm.enqueue_pelis_web(
        app.handle(),
        &lib,
        Layout::Simple,
        vec![web_request(
            PelisWebKind::Byse,
            "http://127.0.0.1:9/?h=OTRO",
            "Byse",
        )],
    );
    assert!(again.is_empty(), "la película ya estaba en cola");
    for id in ids {
        dm.cancel(app.handle(), id);
    }
    let _ = std::fs::remove_dir_all(lib);
}

#[tokio::test]
async fn pelis_web_without_token_fails_permanently() {
    let app = tauri::test::mock_app();
    let dm = DownloadManager::new(1, JkClient::new(), None);
    let lib = temp_library("pelis-web-fail");
    // Sin token falla antes de abrir ninguna ventana ni pedir nada a la red
    let ids = dm.enqueue_pelis_web(
        app.handle(),
        &lib,
        Layout::Simple,
        vec![web_request(PelisWebKind::Byse, "https://mp4.nu/", "Byse")],
    );
    let job = wait_for(&dm, ids[0], 20, |s| matches!(s, Status::Failed { .. })).await;
    match &job.status {
        Status::Failed { message } => {
            assert!(message.contains("enlace sin token"), "mensaje: {message}")
        }
        other => panic!("debería fallar sin reintentar, está en {other:?}"),
    }
    assert_eq!(job.attempts, 1, "un fallo permanente no se reintenta");
    let _ = std::fs::remove_dir_all(lib);
}

#[tokio::test]
async fn restore_pauses_active_web_jobs() {
    let app = tauri::test::mock_app();
    let lib = temp_library("pelis-web-restore");
    let state = lib.join("downloads.json");
    let output = library::output_path(&lib, Layout::Jellyfin, "La Odisea (2026)", true, 1, 1);
    std::fs::create_dir_all(output.parent().unwrap()).unwrap();
    // La cola tal como quedó al cerrarse la app con la ventana integrada abierta
    let saved = vec![Job {
        id: 1,
        anime: "La Odisea (2026)".into(),
        anime_url: "https://www2.pelisforte.se/pelicula/la-odisea-2026-1794173400".into(),
        is_movie: true,
        season: 1,
        episode: 1,
        output: output.clone(),
        status: Status::Downloading {
            percent: None,
            speed: None,
            eta: None,
            size: None,
        },
        attempts: 0,
        video_url: None,
        video_title: None,
        yt_format: None,
        pelis: None,
        pelis_web: Some(PelisWebJob {
            source_url: "https://mp4.nu/download.php?h=TOKEN".into(),
            server: "Megaup".into(),
            language: "Español Latino".into(),
            quality: Some("1080-HD".into()),
            kind: PelisWebKind::Link,
        }),
        thugtv: None,
    }];
    std::fs::write(&state, serde_json::to_string(&saved).unwrap()).unwrap();

    // "Reabrir la app": la ventana integrada necesita al usuario, así que queda en pausa
    let dm = DownloadManager::new(1, JkClient::new(), Some(state));
    dm.restore(app.handle());
    let jobs = dm.jobs();
    assert_eq!(jobs.len(), 1);
    assert!(
        matches!(jobs[0].status, Status::Paused),
        "una descarga integrada activa no se retoma sola: {:?}",
        jobs[0].status
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        matches!(dm.jobs()[0].status, Status::Paused),
        "no debe abrirse ninguna ventana al restaurar: {:?}",
        dm.jobs()[0].status
    );
    let _ = std::fs::remove_dir_all(lib);
}

// ---------------------------------------------------------------- ThugTV

fn thugtv_job(url: &str, server: Server, audio: Option<&str>) -> ThugtvJob {
    ThugtvJob {
        url: url.into(),
        server,
        audios: audio.map(str::to_string).into_iter().collect(),
        subtitles: vec![SubtitleOption {
            lang: "es".into(),
            label: "Español".into(),
        }],
        height: 1080,
    }
}

fn thugtv_request(name: &str, is_movie: bool, season: u32, episode: u32) -> ThugtvRequest {
    // URL inválida a propósito: el trabajo falla sin salir a la red
    let url = "https://example.invalid/thugtv";
    ThugtvRequest {
        name: name.into(),
        url: url.into(),
        is_movie,
        season,
        episode,
        thugtv: thugtv_job(url, Server::Falcon, Some("Español")),
    }
}

#[test]
fn thugtv_staged_file_ignores_partials_and_metadata() {
    let dir = std::env::temp_dir().join(format!("remo-staged-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    assert_eq!(staged_file(&dir, "primary"), None);
    std::fs::write(dir.join("primary.part"), b"partial").unwrap();
    std::fs::write(dir.join("primary.ytdl"), b"meta").unwrap();
    std::fs::write(dir.join("primary.temp.mp4"), b"temp").unwrap();
    assert_eq!(staged_file(&dir, "primary"), None);

    std::fs::write(dir.join("primary.mp4"), b"video").unwrap();
    std::fs::write(dir.join("audio-1.m4a"), b"audio").unwrap();
    std::fs::write(dir.join("audio-2.m4a.part"), b"partial").unwrap();
    assert_eq!(staged_file(&dir, "primary"), Some(dir.join("primary.mp4")));
    assert_eq!(staged_file(&dir, "audio-1"), Some(dir.join("audio-1.m4a")));
    assert_eq!(staged_file(&dir, "audio-2"), None);
    assert_eq!(staged_file(&dir.join("missing"), "primary"), None);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn thugtv_job_serializes_for_the_frontend() {
    let job = ThugtvJob {
        url: "https://thugtv.cc/movie/940009".into(),
        server: Server::Falcon,
        audios: vec!["Español".into(), "English".into()],
        subtitles: vec![
            SubtitleOption {
                lang: "es".into(),
                label: "Español".into(),
            },
            SubtitleOption {
                lang: "en".into(),
                label: "English".into(),
            },
        ],
        height: 1080,
    };
    let value = serde_json::to_value(&job).unwrap();
    assert_eq!(value["url"], "https://thugtv.cc/movie/940009");
    assert_eq!(value["server"], "falcon");
    assert_eq!(value["audios"], serde_json::json!(["Español", "English"]));
    assert_eq!(value["subtitles"][0]["lang"], "es");
    assert_eq!(value["subtitles"][0]["label"], "Español");
    assert_eq!(value["subtitles"][1]["lang"], "en");
    assert_eq!(value["height"], 1080);
    assert!(value.get("audio").is_none());
    assert!(value.get("subtitle").is_none());
    let back: ThugtvJob = serde_json::from_value(value).unwrap();
    assert_eq!(back, job);

    // audios y subtitles son opcionales
    let minimal: ThugtvJob = serde_json::from_value(serde_json::json!({
        "url": "https://thugtv.cc/tv/1399",
        "server": "poka",
        "height": 720
    }))
    .unwrap();
    assert_eq!(minimal.server, Server::Poka);
    assert!(minimal.audios.is_empty());
    assert!(minimal.subtitles.is_empty());

    // Colas antiguas: un solo audio/subtítulo o `null` siguen cargando.
    let legacy: ThugtvJob = serde_json::from_value(serde_json::json!({
        "url": "https://thugtv.cc/movie/940009",
        "server": "falcon",
        "audio": "Español",
        "subtitle": {"lang": "es", "label": "Español"},
        "height": 1080
    }))
    .unwrap();
    assert_eq!(legacy.audios, ["Español"]);
    assert_eq!(legacy.subtitles.len(), 1);
    assert_eq!(legacy.subtitles[0].label, "Español");
    let legacy_null: ThugtvJob = serde_json::from_value(serde_json::json!({
        "url": "https://thugtv.cc/movie/940009",
        "server": "falcon",
        "audio": null,
        "subtitle": null,
        "height": 1080
    }))
    .unwrap();
    assert!(legacy_null.audios.is_empty());
    assert!(legacy_null.subtitles.is_empty());

    let full = Job {
        id: 1,
        anime: "Ray Gunn (2026)".into(),
        anime_url: job.url.clone(),
        is_movie: true,
        season: 1,
        episode: 1,
        output: PathBuf::from("/library/Ray Gunn (2026)/Ray Gunn (2026).mp4"),
        status: Status::Done,
        attempts: 0,
        video_url: None,
        video_title: None,
        yt_format: None,
        pelis: None,
        pelis_web: None,
        thugtv: Some(job),
    };
    let value = serde_json::to_value(&full).unwrap();
    assert_eq!(value["thugtv"]["server"], "falcon");
    assert_eq!(value["thugtv"]["subtitles"][0]["lang"], "es");
    let back: Job = serde_json::from_value(value).unwrap();
    assert!(back.thugtv.is_some());
    assert_eq!(back.label(), "Ray Gunn (2026)");
}

#[tokio::test]
async fn thugtv_jobs_have_movie_and_series_paths_and_are_deduplicated() {
    let app = tauri::test::mock_app();
    let dm = DownloadManager::new(1, JkClient::new(), None);
    let lib = temp_library("thugtv-paths");

    let mut duplicate_movie = thugtv_request("Ray Gunn (2026)", true, 1, 1);
    duplicate_movie.thugtv.server = Server::Poka;
    let mut duplicate_episode = thugtv_request("Severance", false, 1, 1);
    duplicate_episode.thugtv.audios = vec!["English".into()];
    let ids = dm.enqueue_thugtv(
        app.handle(),
        &lib,
        Layout::Jellyfin,
        vec![
            thugtv_request("Ray Gunn (2026)", true, 1, 1),
            duplicate_movie,
            thugtv_request("Severance", false, 1, 1),
            duplicate_episode,
            thugtv_request("Severance", false, 1, 2),
        ],
    );
    assert_eq!(ids.len(), 3, "los duplicados se ignoran");
    let jobs = dm.jobs();
    let movie = jobs.iter().find(|j| j.anime == "Ray Gunn (2026)").unwrap();
    assert!(movie.is_movie);
    assert_eq!(movie.label(), "Ray Gunn (2026)");
    assert!(
        movie
            .output
            .ends_with("Ray Gunn (2026)/Ray Gunn (2026).mp4"),
        "{}",
        movie.output.display()
    );
    let episode1 = jobs
        .iter()
        .find(|j| j.anime == "Severance" && j.episode == 1)
        .unwrap();
    assert!(!episode1.is_movie);
    assert_eq!(episode1.label(), "Severance T1 E1");
    assert!(
        episode1
            .output
            .ends_with("Severance/Season 01/Severance - S01E01.mp4"),
        "{}",
        episode1.output.display()
    );
    let episode2 = jobs
        .iter()
        .find(|j| j.anime == "Severance" && j.episode == 2)
        .unwrap();
    assert!(
        episode2
            .output
            .ends_with("Severance/Season 01/Severance - S01E02.mp4"),
        "{}",
        episode2.output.display()
    );
    assert_eq!(
        movie.thugtv.as_ref().map(|t| t.server),
        Some(Server::Falcon)
    );
    assert_eq!(movie.anime_url, movie.thugtv.as_ref().unwrap().url);
    for id in ids {
        dm.cancel(app.handle(), id);
    }
    let _ = std::fs::remove_dir_all(lib);

    // Sin formato Jellyfin, las series van a `<Serie>/<Serie> - NN.mp4`;
    // las películas siempre a su propia carpeta.
    let dm = DownloadManager::new(1, JkClient::new(), None);
    let lib = temp_library("thugtv-simple");
    let ids = dm.enqueue_thugtv(
        app.handle(),
        &lib,
        Layout::Simple,
        vec![
            thugtv_request("Severance", false, 1, 3),
            thugtv_request("Ray Gunn (2026)", true, 1, 1),
        ],
    );
    let jobs = dm.jobs();
    let episode = jobs.iter().find(|j| j.anime == "Severance").unwrap();
    assert!(
        episode.output.ends_with("Severance/Severance - 03.mp4"),
        "{}",
        episode.output.display()
    );
    let movie = jobs.iter().find(|j| j.anime == "Ray Gunn (2026)").unwrap();
    assert!(
        movie
            .output
            .ends_with("Ray Gunn (2026)/Ray Gunn (2026).mp4"),
        "{}",
        movie.output.display()
    );
    for id in ids {
        dm.cancel(app.handle(), id);
    }
    let _ = std::fs::remove_dir_all(lib);
}

#[tokio::test]
async fn thugtv_invalid_url_fails_permanently() {
    let app = tauri::test::mock_app();
    let dm = DownloadManager::new(1, JkClient::new(), None);
    let lib = temp_library("thugtv-fail");
    let ids = dm.enqueue_thugtv(
        app.handle(),
        &lib,
        Layout::Jellyfin,
        vec![thugtv_request("Ray Gunn (2026)", true, 1, 1)],
    );
    let job = wait_for(&dm, ids[0], 20, |s| matches!(s, Status::Failed { .. })).await;
    match &job.status {
        Status::Failed { message } => assert!(
            message.contains("ThugTV"),
            "el fallo de la ficha debe ser permanente: {message}"
        ),
        other => panic!("debería fallar sin reintentar, está en {other:?}"),
    }
    assert_eq!(job.attempts, 1, "un fallo permanente no se reintenta");
    let _ = std::fs::remove_dir_all(lib);
}
