# Remo app — diseño de la versión de escritorio (Tauri)

Estado: **aprobado** (2026-10-25). Publicadas la 1.0.0 (fases 0–3) y la 1.1.0 (cola persistente con
pausa/reanudar, reintentos automáticos, notificaciones, bandeja, formato Jellyfin opcional y registro).
1.2.0: varias fuentes de la plataforma de jkanime (jkanime y HentaiJK, cada una con su biblioteca) y
sección **Biblioteca**, que lee las carpetas de descarga y completa portadas y enlaces en un índice
propio (`library.json` en los datos de la app, nunca en la carpeta de la biblioteca).
Después se añadieron **YouTube** (vídeos y listas en MP4 o solo audio, con el `yt-dlp` de la app) y
**PelisForte** (películas en español latino, castellano o subtituladas: las opciones de Vidara y Okhd
se resuelven en cada intento y las calidades salen del máster HLS; Byse —un servicio externo, no una
opción oficial— y los enlaces Megaup/1fichier se descargan en una ventana integrada de Remo, y Content
se muestra como no disponible) y **ThugTV** (películas y series desde la API JSON de TMDB del sitio:
Falcon, Citadel, Prime, Poka, Knight y Velvet; el vídeo se resuelve en cada intento, se pueden elegir
varias pistas de audio —unidas en un solo MP4— y varios subtítulos, que se guardan como `.srt`), cada
una con su biblioteca.

## Objetivo

Publicar en GitHub Releases una **app de escritorio** para Windows y Linux (macOS opcional)
que haga lo mismo que el script: buscar anime en jkanime, ver la lista de episodios,
reproducir y descargar episodios o temporadas a una biblioteca de Jellyfin.

El modelo es Parabolic: un núcleo con la lógica, una interfaz encima, y binarios
generados por GitHub Actions al crear una etiqueta.

## Lo que NO cambia

- El **script de bash** sigue siendo la forma principal de uso en terminal:
  `git clone` + `./install.sh` + `remo`, `remo -d`, `remo -c`.
- No se compila el bash ni se reemplaza. La app es un **segundo producto** en el mismo repo.
- Su autoactualización por `VERSION` y su `install.sh` siguen igual.

## Por qué la app no puede llamar al script

| Opción | Problema |
|---|---|
| Tauri ejecuta `remo` por debajo | En Windows exige Git Bash, wget, grep con `-P`, jq, fzf y python. Deja de ser un ejecutable nativo. Además el script está hecho para una persona (menús de fzf, preguntas con `read`), no para que otro programa lo controle |
| **Reescribir la lógica en Rust dentro de la app** (elegida) | Hay que traducir el scraper. A cambio, la app funciona sola, sin bash ni herramientas externas salvo las que ella misma incluye |

Consecuencia: habrá **dos implementaciones del scraper** (bash y Rust). Ver
"Reglas compartidas" para reducir el coste de mantener las dos.

## Estructura del repo

```
remo/
├── remo                   script de bash (sin cambios)
├── install.sh / uninstall.sh
├── excepciones.json
├── scraper-rules.json     NUEVO: patrones y URLs que comparten bash y app (fase 3)
├── docs/app-tauri.md      este documento
└── app/                   NUEVO
    ├── package.json       interfaz: React + TypeScript + Vite (pnpm)
    ├── src/               pantallas y componentes
    └── src-tauri/
        ├── Cargo.toml
        ├── tauri.conf.json
        ├── binaries/      yt-dlp y ffmpeg por plataforma (descargados en CI, no versionados)
        └── src/
            ├── main.rs        arranque de Tauri
            ├── lib.rs         registro de comandos (finos; la lógica vive en los módulos)
            ├── jkanime/       el scraper (módulo aislado)
            │   ├── search.rs      búsqueda y paginación
            │   ├── anime.rs       ficha: tipo, nº de episodios, API de episodios
            │   ├── episode.rs     cadena de fuentes de vídeo
            ├── pelisforte/    películas: búsqueda, ficha, opciones y resolución (Vidara, Okhd, Byse)
            ├── thugtv/        películas y series: API TMDB, Falcon, proveedores directos y resolución
            │   ├── mod.rs        API de ThugTV, códigos de idioma y subtítulos
            │   ├── search.rs     búsqueda TMDB
            │   ├── detail.rs     ficha de película/serie, temporadas y episodios
            │   ├── hls.rs        máster HLS (alturas, audio) y duración
            │   ├── falcon.rs     embed de Falcon y emparejamiento de audio/subtítulos
            │   ├── poka.rs       descifrado AES-256-GCM y alturas desde la URL
            │   ├── direct.rs     Citadel, Prime, Knight y Velvet
            │   └── resolve.rs    servidores, opciones, descarga y VTT→SRT
            ├── youtube.rs     búsqueda y ficha con yt-dlp (vídeos, listas, MP4 o audio)
            ├── download.rs    cola de descargas con yt-dlp
            ├── webdl.rs       ventana integrada para Byse y enlaces de PelisForte
            ├── catalog.rs     índice y lectura de la biblioteca
            ├── library.rs     rutas y nombres estilo Jellyfin
            └── settings.rs    ajustes de la app
```

## Correspondencia script → módulos de Rust

| En el script (bash) | En la app (Rust) | Notas |
|---|---|---|
| Búsqueda: `wget -p .../buscar/<query>/` + `grep '<h5><a ...>'` | `jkanime::search` | `reqwest` + parser HTML (`scraper`) en vez de regex sobre archivos. Paginación `.../buscar/<q>/<n>/` |
| `excepciones.json` remoto (Zhuchii) | *No hace falta* | El script adivina la URL a partir del título y corrige los fallos con esa lista. La app usa el enlace real de cada resultado de búsqueda |
| Ficha: token CSRF + `ajax/episodes/<id>` → `total` | `jkanime::anime` | Cookie jar de `reqwest`; POST con `X-CSRF-TOKEN`. La API pagina de 16 en 16 con la página **en la ruta** (`.../ajax/episodes/<id>/<página>`; `?p=` se ignora). Tipo desde `<span>Tipo:</span>` |
| `scrape_episode`: jkplayer → jk.php → `var servers` (Mediafire) | `jkanime::episode` | Misma cadena y mismo orden. La URL `atob(...)` se decodifica en base64 |
| `download_episode` / `download_season` con `yt-dlp --merge-output-format mp4` | `download` | yt-dlp incluido como *sidecar*; progreso leído de su salida y enviado a la interfaz por eventos; cola con N descargas simultáneas |
| `ffprobe` para saltar episodios ya descargados | `download` | ffprobe incluido junto a ffmpeg |
| `sanitize_filename`, `Season 01`, `Nombre - S01E01.mp4` | `library` | Mismas reglas, para que el script y la app produzcan rutas idénticas |
| `~/remo/history.json` | `history` | **Mismo archivo y formato**: lo visto en la terminal aparece en la app y al revés |
| `ANIME_DOWNLOAD_DIR`, por defecto `<Vídeos>/Anime` | `settings` | La app usa la variable si existe; si no, su propio ajuste, con el mismo valor por defecto |
| Reproducción con `mpv` | Ver "Reproducción" | |

## Pantallas

1. **Buscar**: caja de búsqueda y resultados en cuadrícula, con póster si la página lo trae y paginación.
2. **Anime**: póster, tipo, número de episodios, último visto (del historial compartido) y lista de episodios con botones *Reproducir* / *Descargar*, más *Descargar temporada*.
3. **Descargas**: cola con progreso, velocidad, tiempo restante, pausar/cancelar, y el resumen final que ya da el script (descargados / ya existentes / fallidos).
4. **Ajustes**: carpeta de descargas, descargas simultáneas, reproductor (mpv externo o integrado), idioma y comprobación de actualizaciones.
5. **Película (PelisForte)**: póster, idioma, opción (servidor) y calidad real; Vidara y Okhd van a la cola con la opción resuelta en cada intento. Byse (marcado como servicio externo, no oficial) y los enlaces de la tabla (Megaup, 1fichier…) se descargan en una ventana integrada de Remo: la página pide allí su verificación y cuenta atrás, y lo descargado se guarda en la biblioteca. La tabla de enlaces conserva el botón «Abrir» en el navegador. Esa ventana no tiene permisos de la interfaz y se cierra sin pasar por la bandeja.
6. **YouTube**: vídeo o lista, MP4 (hasta una altura) o solo audio (MP3/M4A).
7. **ThugTV (película o serie)**: póster, géneros, sinopsis, nota y duración; selector de servidor (Falcon por defecto) con el estado de cada uno, y listas de checkboxes para elegir uno o varios audios y subtítulos, más la calidad (desplegable único) ofrecidos por el servidor para el episodio elegido. Por defecto se marca el audio original (o el que lo indique, si no el español y si no el primero) y ningún subtítulo; si no queda ningún audio marcado se avisa y se deshabilita la descarga. Las calidades disponibles son la unión descendente de las alturas de los audios marcados, conservando la elegida si sigue existiendo. En series hay selector de temporada (sin especiales), lista de episodios con marcas de los ya descargados y selección para descargar toda la temporada o episodios sueltos. Cada episodio se resuelve por separado en su descarga; si un servidor falla, su mensaje se muestra sin ocultar los demás. Las selecciones se reinician al cambiar de servidor, temporada o episodio.

Mensajes de error claros con el mismo criterio que el script v1.5:
"jkanime no responde" frente a "la web cambió, actualiza la app".

## ThugTV

- La búsqueda y las fichas salen de la API JSON de ThugTV (`https://thugtv.cc/api/v-dsbetnwz`, con
  `thugtv.st` como alternativa), que envuelve datos de TMDB. El secreto de la API y la clave estática
  de Poka viven solo en `thugtv/`.
- Falcon se lee del embed HTML y de su máster HLS (alturas de `EXT-X-STREAM-INF`, idiomas de
  `EXT-X-MEDIA:TYPE=AUDIO`). Citadel, Prime y Knight usan los endpoints directos de streaming;
  Velvet se resuelve con los endpoints de origen del sitio (`knight.thugtvrelay.icu/vc/src/...`,
  `media2.thugtv.st/api/stream/source/...` y `media.thugtv.cc/api/stream/source/...`, en ese orden de
  reserva) porque el antiguo `/stream/direct/moviebox` quedó obsoleto. Poka descifra con AES-256-GCM
  cada URL y solo acepta los hosts permitidos. Los estados «sin copia», «entrega no disponible» o
  «error del proveedor» se muestran como mensaje del servidor, no como caída de red.
- El máster HLS de Velvet anuncia cada idioma como una rendición de audio aparte (`EXT-X-MEDIA`
  con `URI`), así que sus audios no se pueden elegir con el selector combinado de `yt-dlp` sobre el
  máster. Para Velvet se descarga el vídeo solo del máster (`bv*[height<=H]/bv*`) y cada audio desde
  su propia lista de reproducción (`ba/b`), y después se unen con `ffmpeg`.
- Los subtítulos de Velvet salen de las rendiciones `EXT-X-MEDIA:TYPE=SUBTITLES` del mismo máster
  (etiqueta e idioma del `NAME`/`LANGUAGE`). Cada una es una lista HLS que apunta a un segmento
  WebVTT; solo se descargan los subtítulos elegidos: al bajar cada uno se resuelve la lista, se
  concatena el VTT y se convierte a SRT, igual que los subtítulos directos de otros proveedores.
- La URL de vídeo se resuelve de nuevo en cada intento de descarga (y para cada episodio), porque las
  fichas y tickets caducan. La descarga usa `yt-dlp` (con `--referer` cuando el servidor lo necesita).
- Si se eligen varios audios, el primero (en el orden del servidor) se descarga con el vídeo y los
  demás solo como audio; en Velvet el vídeo va aparte (`video.%(ext)s`). Todo pasa por
  `<datos de la app>/tmp/thugtv-<id>/` (`primary.%(ext)s`, `audio-1.%(ext)s`…).
  Las etapas ya completas se reutilizan al reintentar o reanudar; al terminar se unen con
  `ffmpeg -c copy` en `<archivo>.mp4.part` y solo entonces se renombra al MP4 final, con metadatos
  `language` (ISO 639-2/T: `spa`, `eng`…) y `title` por pista. El progreso de yt-dlp se escala entre
  las etapas (1 + audios extra, o 2 + audios extra en Velvet) y la carpeta temporal se borra al
  completar el trabajo. Si falta ffmpeg o falla la unión, el fallo es permanente y se borra el
  `.mp4.part`.
- Los subtítulos elegidos se convierten a SRT y se guardan junto al vídeo
  (`<archivo>.<lang>.srt`); si dos comparten idioma se añaden sufijos (`-2`, `-3`…).
- Las colas antiguas con `audio` / `subtitle` sueltos (o `null`) se cargan y se guardan ya como
  `audios` / `subtitles`; `enqueue_thugtv_downloads` recibe ambas listas.
- `tools::ffmpeg()` localiza ffmpeg con el mismo `locate` que `ffprobe` (copia gestionada de la app o
  binario del sistema) y se usa para unir las pistas.
- Películas: `<biblioteca>/<Título (Año)>/<Título (Año)>.mp4`; series: formato Jellyfin
  `<biblioteca>/<Serie>/Season NN/<Serie> - SxxEyy.mp4` o simple `<biblioteca>/<Serie>/<Serie> - NN.mp4`.
- Riesgos conocidos: Citadel/Poka pueden devolver 403 en sus hosts; los endpoints de origen de Velvet
  pueden cambiar o caducar sus másters firmados (se resuelven en cada intento); Prime, Knight y Poka no
  están probados de extremo a extremo; Knight anuncia SAMPLE-AES en su máster; no se automatizan
  captchas. Ante un 404 o HTML inesperado se devuelve `SiteChanged`. En Falcon, dos pistas con el
  mismo código de idioma no se distinguen con `ba[language=xx]` (podría bajarse la misma dos veces);
  en proveedores directos sin rendición solo-audio, `ba/b` puede bajar también vídeo para un audio
  extra (la unión usa solo su pista de audio); la unión con `-c copy` exige códecs compatibles con
  MP4 (normalmente AAC) y falla de forma permanente si no lo son. Tras un cierre brusco pueden quedar
  carpetas huérfanas en `tmp/` (inofensivas).
- Tests sin red en `src-tauri/tests/thugtv.rs` y `downloads.rs` con fixtures guardadas
  (`tests/fixtures/thugtv-*.json/html/m3u8/vtt/srt`), más pruebas puras de `audio_language_tag`,
  `audio_only_download_args`, `video_only_download_args`, `merge_audio_args`,
  `merge_video_audio_args`, `subtitle_paths` y `staged_file`, y de migración de colas antiguas.

## Reproducción

Los episodios son streams HLS (`.m3u8`):

- **Reproductor integrado** (por defecto): el webview de Tauri reproduce HLS con `hls.js`.
  No requiere nada instalado. Guarda la posición en el historial compartido.
- **mpv externo** (opcional, en Ajustes): si el usuario tiene mpv, la app lo lanza como el
  script, con mejor calidad de escalado y sus propios atajos.

Pendiente de verificar: si los servidores de vídeo exigen cabeceras (`Referer`) que el
reproductor integrado no pueda enviar. Si es así, la app haría de proxy local del stream.

## Empaquetado y dependencias incluidas

| Plataforma | Formatos (Tauri bundler) | Incluye |
|---|---|---|
| Windows | `.msi` y `.exe` (NSIS) | yt-dlp.exe, ffmpeg.exe, ffprobe.exe |
| Linux | AppImage, `.deb`, `.rpm` | yt-dlp; ffmpeg del sistema en `.deb`/`.rpm` (dependencia), incluido en AppImage |

- yt-dlp (Unlicense) y ffmpeg (builds LGPL) se descargan en CI y no se versionan en git.
- yt-dlp cambia a menudo para seguir a las webs: la app lo actualiza sola (`yt-dlp -U`
  sobre su copia) o al menos avisa.

## Publicación (GitHub Actions)

Workflow `release-app.yml`, al crear una etiqueta `app-vX.Y.Z`:

1. Matriz `windows-latest` y `ubuntu-22.04`.
2. Descarga de yt-dlp y ffmpeg por plataforma en `src-tauri/binaries/`.
3. `tauri-apps/tauri-action` compila y adjunta los instaladores a una Release.
4. Genera el `latest.json` del **updater de Tauri**, firmado con una clave guardada en
   los *secrets* del repo, para que la app se actualice sola desde Releases.

Etiquetas separadas: `vX.Y.Z` para el script y `app-vX.Y.Z` para la app, para que sus
versiones evolucionen por separado.

## Reglas compartidas (fase 3)

Lo que más cambia cuando jkanime modifica su web son los **patrones**: el selector del
título en la búsqueda, la URL de la API de episodios, el marcador de jkplayer, etc.
Moverlos a `scraper-rules.json`, publicado con GitHub Pages como `excepciones.json`,
permite arreglar ambos productos cambiando un archivo, sin publicar versión.
Primero se hace la app con los patrones en código; esto se añade cuando funcione.

## Fases

| Fase | Entregable | Criterio de "hecho" |
|---|---|---|
| 0 | Andamiaje Tauri en `app/`, CI que compila en Windows y Linux | Un "hola mundo" instalable desde una Release de prueba |
| 1 | Núcleo Rust: búsqueda, ficha, episodios, fuentes de vídeo | Tests contra páginas HTML guardadas (sin red) y una prueba real con un anime |
| 2 | Interfaz de buscar/anime + **descargas** con yt-dlp incluido, cola y resumen | Descarga una temporada a la estructura de Jellyfin desde la app |
| 3 | Releases con updater, ajustes, pulido | Instalación limpia en un Windows sin nada previo |
| 4 | Reproducción (integrada con hls.js y/o mpv) + historial compartido | Se puede ver un episodio y el historial coincide con el del script |
| 5 | `scraper-rules.json` compartido | Un cambio de patrón arregla bash y app a la vez |

## Riesgos

- **jkanime cambia o cae**: es el riesgo principal del proyecto, igual que hoy. El módulo
  aislado y las reglas compartidas lo mitigan; los tests con HTML guardado avisan antes.
- **Distribución**: Flathub y Microsoft Store probablemente rechacen la app por su función.
  Se distribuye solo por GitHub Releases.
- **Firma**: sin certificado, Windows SmartScreen y macOS Gatekeeper avisarán al instalar.
- **Mantener dos scrapers** (bash y Rust): mitigado en la fase 5.

## Decisiones tomadas

1. Plataformas: **Windows y Linux**. macOS queda fuera por ahora.
2. Interfaz: **Fluent UI React v9** en ambas. Más adelante, opcionalmente, un tema al estilo
   libadwaita en Linux (Parabolic usa GTK4/libadwaita en Linux y WinUI en Windows).
3. Orden: primero núcleo y **descargas**; la reproducción pasa a la fase 4.
4. Nombre: **Remo**, igual que el script.
