// Tipos y llamadas al núcleo en Rust (comandos de Tauri).
import { invoke } from "@tauri-apps/api/core";

/** Sitios que sabe leer el núcleo (jkanime y hentaijk son la misma plataforma). */
export type Site = "jkanime" | "hentaijk" | "youtube" | "pelisforte" | "thugtv";
export const SITES: { id: Site; name: string; adult: boolean }[] = [
  { id: "jkanime", name: "jkanime", adult: false },
  { id: "hentaijk", name: "HentaiJK", adult: true },
  { id: "youtube", name: "YouTube", adult: false },
  { id: "pelisforte", name: "PelisForte", adult: false },
  { id: "thugtv", name: "ThugTV", adult: false },
];
export const siteName = (s: Site) => SITES.find((x) => x.id === s)?.name ?? s;
/** Sitio de una URL de ficha o episodio (las descargas solo guardan la URL). */
export const siteFromUrl = (url: string): Site =>
  /^https?:\/\/(www\.|m\.|music\.)?(youtube\.com|youtu\.be)\//i.test(url)
    ? "youtube"
    : /^https?:\/\/(www\.)?hentaijk\.com\//i.test(url)
      ? "hentaijk"
      : /^https?:\/\/([a-z0-9-]+\.)?pelisforte\.se\//i.test(url)
        ? "pelisforte"
        : /^https?:\/\/(www\.)?thugtv\.(cc|st)(\/|$)/i.test(url)
          ? "thugtv"
          : "jkanime";

export type SearchResult = {
  source: Site;
  title: string;
  url: string;
  image: string | null;
  kind: string | null;
  status: string | null;
};

export type Episode = { number: number; title: string };

export type AnimeInfo = {
  source: Site;
  url: string;
  title: string;
  image: string | null;
  kind: string | null;
  quality: string | null;
  is_movie: boolean;
  episodes: Episode[];
};

export type SourceSettings = { enabled: boolean; library_dir: string; jellyfin_layout: boolean };
export type Settings = { concurrent_downloads: number; sources: Record<Site, SourceSettings> };

/** Cómo se descarga un vídeo de YouTube: MP4 o solo audio (MP3/M4A). */
export type YtFormat =
  | { kind: "video"; max_height: number | null }
  | { kind: "audio"; codec: "mp3" | "m4a" };
/** Un vídeo concreto de YouTube. `index` es su posición en la playlist. */
export type YtItem = { url: string; title: string; index?: number | null };

export type YtEntry = {
  index: number;
  id: string;
  title: string;
  url: string;
  duration: number | null;
};

export type YtInfo = {
  url: string;
  title: string;
  image: string | null;
  channel: string | null;
  duration: number | null;
  is_playlist: boolean;
  /** Los vídeos de la playlist o, si es uno suelto, ese único vídeo. */
  entries: YtEntry[];
};

export type YtOnDisk = { url: string; path: string };

/** Servidor de una opción de PelisForte (Vidara y Okhd con yt-dlp; Byse en ventana integrada). */
export type PelisServerKind = "vidara" | "okhd" | "byse" | "content" | "other";
export type PelisOption = {
  number: number;
  language: string;
  server: string;
  kind: PelisServerKind;
  url: string;
};
export type PelisDownload = { server: string; language: string; quality: string; url: string };
/** Calidad real de una opción (el máster HLS ya no trae "Auto"). */
export type PelisQuality = { label: string; height: number };
export type PelisOptionInfo = { qualities: PelisQuality[] };
export type PelisInfo = {
  url: string;
  title: string;
  year: number | null;
  image: string | null;
  tmdb: number | null;
  duration: string | null;
  /** Id del vídeo de YouTube del tráiler. */
  trailer: string | null;
  options: PelisOption[];
  downloads: PelisDownload[];
};
/** Datos de una descarga de PelisForte: la opción se vuelve a resolver en cada intento. */
export type PelisJob = {
  option_url: string;
  language: string;
  server: string;
  height: number;
};
/** Cómo se descarga una película de PelisForte en la ventana integrada. */
export type PelisWebKind = "byse" | "link";
/** Datos de una descarga de PelisForte en la ventana integrada (Byse o enlace externo). */
export type PelisWebJob = {
  source_url: string;
  server: string;
  language: string;
  quality: string | null;
  kind: PelisWebKind;
};

/** Tipo de título en ThugTV (TMDB). */
export type ThugtvMediaType = "movie" | "tv";
/** Temporada de una serie de ThugTV (sin especiales). */
export type ThugtvSeason = {
  season_number: number;
  name: string;
  episode_count: number;
  air_date: string | null;
};
/** Episodio de una temporada de ThugTV. */
export type ThugtvEpisode = {
  episode_number: number;
  title: string;
  overview: string;
  air_date: string | null;
  runtime: number | null;
  image: string | null;
  rating: number | null;
};
/** Ficha de una película o serie de ThugTV. */
export type ThugtvInfo = {
  tmdb_id: number;
  media_type: ThugtvMediaType;
  title: string;
  year: number | null;
  synopsis: string;
  poster: string | null;
  backdrop: string | null;
  rating: number | null;
  /** Minutos de duración (media por episodio en series). */
  duration: number | null;
  genres: string[];
  original_language: string | null;
  imdb_id: string | null;
  seasons: ThugtvSeason[];
};
/** Servidores de ThugTV (Falcon y el resto de proveedores directos). */
export type ThugtvServer = "falcon" | "citadel" | "prime" | "poka" | "knight" | "velvet";
/** Pista de audio de un servidor y las calidades disponibles para ella. */
export type ThugtvAudio = { lang: string; label: string; heights: number[] };
/** Subtítulo de un servidor. */
export type ThugtvSubtitle = { lang: string; label: string };
/** Lo que ofrece un servidor para una película o episodio. */
export type ThugtvServerOptions = {
  server: ThugtvServer;
  audios: ThugtvAudio[];
  subtitles: ThugtvSubtitle[];
  /** Mensaje del proveedor cuando no tiene copia; `null` si todo fue bien. */
  error: string | null;
};
/** Servidores de ThugTV en el orden en que se muestran. */
export const THUGTV_SERVERS: { id: ThugtvServer; name: string }[] = [
  { id: "falcon", name: "Falcon" },
  { id: "citadel", name: "Citadel" },
  { id: "prime", name: "Prime" },
  { id: "poka", name: "Poka" },
  { id: "knight", name: "Knight" },
  { id: "velvet", name: "Velvet" },
];
export const thugtvServerName = (s: ThugtvServer) =>
  THUGTV_SERVERS.find((x) => x.id === s)?.name ?? s;
/** Datos de una descarga de ThugTV: la fuente se vuelve a resolver en cada intento. */
export type ThugtvJob = {
  url: string;
  server: ThugtvServer;
  audios: string[];
  subtitles: ThugtvSubtitle[];
  height: number;
};

/** Sitios activos en los ajustes (jkanime siempre lo está; YouTube, PelisForte y ThugTV por defecto). */
export const enabledSites = (s: Settings | null): Site[] =>
  SITES.filter((x) =>
    x.id === "jkanime"
      ? true
      : (s?.sources[x.id]?.enabled ??
        (x.id === "youtube" || x.id === "pelisforte" || x.id === "thugtv")),
  ).map((x) => x.id);

/** Un anime encontrado en la carpeta de la biblioteca de una fuente. */
export type LibraryAnime = {
  source: Site;
  name: string;
  path: string;
  seasons: number[];
  episodes: number;
  partial: number;
  bytes: number;
  modified: number;
  title: string | null;
  url: string | null;
  image: string | null;
};

export type AppInfo = { version: string; os: string; arch: string };

export type ToolSource = "app" | "system" | "missing";
export type ToolStatus = { source: ToolSource; version: string | null };
export type ToolsStatus = { ytdlp: ToolStatus; ffmpeg: ToolStatus; can_install_ffmpeg: boolean };
export type ToolsProgress = { tool: string; downloaded: number; total: number | null; done: boolean };

/** Falta algo que la app puede instalar sola. */
export const toolsMissing = (t: ToolsStatus) =>
  t.ytdlp.source === "missing" || (t.can_install_ffmpeg && t.ffmpeg.source === "missing");

export type JobStatus =
  | { state: "queued" }
  | { state: "resolving" }
  | {
      state: "downloading";
      percent: number | null;
      speed: number | null;
      eta: number | null;
      /** Tamaño total en bytes, si se conoce (en HLS suele ser una estimación). */
      size: number | null;
    }
  | { state: "paused" }
  | { state: "waiting"; attempt: number; retry_at: number; message: string }
  | { state: "done" }
  | { state: "skipped" }
  | { state: "failed"; message: string }
  | { state: "cancelled" };

export type Job = {
  id: number;
  anime: string;
  anime_url: string;
  is_movie: boolean;
  season: number;
  episode: number;
  output: string;
  status: JobStatus;
  attempts: number;
  /** YouTube: URL del vídeo concreto y su título. */
  video_url?: string | null;
  video_title?: string | null;
  yt_format?: YtFormat | null;
  /** PelisForte: opción y calidad elegidas. */
  pelis?: PelisJob | null;
  /** PelisForte: descarga en la ventana integrada (Byse o enlace externo). */
  pelis_web?: PelisWebJob | null;
  /** ThugTV: servidor, audio, subtítulo y calidad elegidos. */
  thugtv?: ThugtvJob | null;
};

// Error del scraper tal como lo serializa Rust (JkError)
type JkError = { kind: "Unavailable" | "NotFound" | "SiteChanged" | "Unsupported"; detail: string };

/** Mensaje claro para el usuario a partir de un error del núcleo. */
export function errorMessage(e: unknown, site: Site): string {
  const err = e as Partial<JkError>;
  const name = siteName(site);
  switch (err?.kind) {
    case "Unavailable":
      return `${name} no responde. Comprueba tu conexión o vuelve a intentarlo en un rato.`;
    case "NotFound":
      return `No se encontró la página en ${name}.`;
    case "SiteChanged":
      return `La web de ${name} parece haber cambiado y Remo necesita una actualización.`;
    case "Unsupported":
      return err.detail ?? `Esta opción de ${name} no está soportada todavía.`;
    default:
      return typeof e === "string" ? e : "Error inesperado.";
  }
}

export const api = {
  appInfo: () => invoke<AppInfo>("app_info"),
  search: (source: Site, query: string, page = 1) => invoke<SearchResult[]>("search", { source, query, page }),
  anime: (url: string) => invoke<AnimeInfo>("anime", { url }),
  pelisInfo: (url: string) => invoke<PelisInfo>("pelis_info", { url }),
  pelisOption: (optionUrl: string) => invoke<PelisOptionInfo>("pelis_option", { optionUrl }),
  getSettings: () => invoke<Settings>("get_settings"),
  setSettings: (settings: Settings) => invoke<Settings>("set_settings", { settings }),
  enqueueDownloads: (args: {
    anime: string;
    animeUrl: string;
    title?: string;
    image?: string | null;
    isMovie: boolean;
    season: number;
    episodes: number[];
  }) => invoke<number[]>("enqueue_downloads", { args }),
  youtubeInfo: (url: string) => invoke<YtInfo>("youtube_info", { url }),
  enqueueYoutubeDownloads: (args: {
    /** Playlist que da nombre a la carpeta; `null` si el vídeo va suelto. */
    folder: string | null;
    url: string;
    image: string | null;
    format: YtFormat;
    items: YtItem[];
  }) => invoke<number[]>("enqueue_youtube_downloads", { args }),
  youtubeItemsOnDisk: (args: { folder: string | null; format: YtFormat; items: YtItem[] }) =>
    invoke<YtOnDisk[]>("youtube_items_on_disk", { args }),
  enqueuePelisDownloads: (args: {
    url: string;
    title: string;
    year: number | null;
    image: string | null;
    option: PelisOption;
    height: number;
  }) => invoke<number[]>("enqueue_pelis_downloads", { args }),
  enqueuePelisWebDownload: (args: {
    url: string;
    title: string;
    year: number | null;
    image: string | null;
    sourceUrl: string;
    server: string;
    language: string;
    quality: string | null;
    kind: PelisWebKind;
  }) => invoke<number[]>("enqueue_pelis_web_download", { args }),
  thugtvInfo: (url: string) => invoke<ThugtvInfo>("thugtv_info", { url }),
  thugtvSeason: (url: string, season: number) =>
    invoke<ThugtvEpisode[]>("thugtv_season", { url, season }),
  thugtvOptions: (
    url: string,
    season: number | null,
    episode: number | null,
    server: ThugtvServer,
  ) => invoke<ThugtvServerOptions>("thugtv_options", { url, season, episode, server }),
  enqueueThugtvDownloads: (args: {
    url: string;
    title: string;
    year: number | null;
    image: string | null;
    isMovie: boolean;
    season: number;
    episodes: number[];
    server: ThugtvServer;
    audios: string[];
    subtitles: ThugtvSubtitle[];
    height: number;
  }) => invoke<number[]>("enqueue_thugtv_downloads", { args }),
  listDownloads: () => invoke<Job[]>("list_downloads"),
  cancelDownload: (id: number) => invoke<void>("cancel_download", { id }),
  pauseDownload: (id: number) => invoke<void>("pause_download", { id }),
  resumeDownload: (id: number) => invoke<void>("resume_download", { id }),
  pauseAll: () => invoke<void>("pause_all_downloads"),
  resumeAll: () => invoke<void>("resume_all_downloads"),
  clearFinished: () => invoke<void>("clear_finished_downloads"),
  episodesOnDisk: (source: Site, anime: string, isMovie: boolean, season: number, episodes: number[]) =>
    invoke<number[]>("episodes_on_disk", { source, anime, isMovie, season, episodes }),
  seasonsOnDisk: (source: Site, anime: string) => invoke<number[]>("seasons_on_disk", { source, anime }),
  splitSeason: (title: string) => invoke<[string, number]>("split_season", { title }),
  animeFolder: (source: Site, anime: string) => invoke<string>("anime_folder", { source, anime }),
  scanLibrary: () => invoke<LibraryAnime[]>("scan_library"),
  resolveLibraryAnime: (source: Site, name: string) =>
    invoke<{ title: string; url: string; image: string | null } | null>("resolve_library_anime", { source, name }),
  readLog: () => invoke<string>("read_log"),
  logFile: () => invoke<string>("log_file"),
  updateYtdlp: () => invoke<string>("update_ytdlp"),
  toolsStatus: () => invoke<ToolsStatus>("tools_status"),
  installTools: () => invoke<ToolsStatus>("install_tools"),
};

export function formatSpeed(bps: number | null): string {
  if (!bps || bps <= 0) return "";
  const units = ["B/s", "KB/s", "MB/s", "GB/s"];
  let v = bps;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v.toFixed(v < 10 ? 1 : 0)} ${units[i]}`;
}

export function formatSize(bytes: number | null): string {
  if (!bytes || bytes <= 0) return "";
  const units = ["B", "KB", "MB", "GB", "TB"];
  let v = bytes;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v.toFixed(i > 0 && v < 10 ? 1 : 0)} ${units[i]}`;
}

export function formatEta(s: number | null): string {
  if (s == null) return "";
  const m = Math.floor(s / 60);
  const sec = s % 60;
  return m >= 60 ? `${Math.floor(m / 60)} h ${m % 60} min` : m > 0 ? `${m} min ${sec} s` : `${sec} s`;
}

export const isFinished = (j: Job) =>
  ["done", "skipped", "failed", "cancelled"].includes(j.status.state);
