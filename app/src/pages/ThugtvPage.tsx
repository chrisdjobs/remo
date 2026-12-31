import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Badge,
  Button,
  Checkbox,
  Dropdown,
  Field,
  MessageBar,
  MessageBarBody,
  Option,
  ProgressBar,
  Text,
  Title2,
  makeStyles,
  tokens,
} from "@fluentui/react-components";
import {
  ArrowDownloadRegular,
  ArrowLeftRegular,
  CheckmarkCircleRegular,
  FolderOpenRegular,
} from "@fluentui/react-icons";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import {
  THUGTV_SERVERS,
  api,
  errorMessage,
  isFinished,
  thugtvServerName,
  type Job,
  type SearchResult,
  type ThugtvAudio,
  type ThugtvEpisode,
  type ThugtvInfo,
  type ThugtvSeason,
  type ThugtvServer,
  type ThugtvServerOptions,
  type ThugtvSubtitle,
} from "../api";
import Loading from "../Loading";

const useStyles = makeStyles({
  header: { display: "flex", gap: tokens.spacingHorizontalXL, alignItems: "flex-start", flexWrap: "wrap" },
  poster: {
    width: "clamp(160px, 22vw, 240px)",
    flexShrink: 0,
    aspectRatio: "2 / 3",
    objectFit: "cover",
    borderRadius: tokens.borderRadiusMedium,
    backgroundColor: tokens.colorNeutralBackground3,
  },
  meta: { display: "flex", flexDirection: "column", gap: tokens.spacingVerticalS, minWidth: 0, flex: 1 },
  actions: { display: "flex", gap: tokens.spacingHorizontalS, flexWrap: "wrap", alignItems: "end" },
  hint: { color: tokens.colorNeutralForeground3, maxWidth: "70ch" },
  synopsis: { maxWidth: "78ch", whiteSpace: "pre-line" },
  episodes: { display: "flex", flexDirection: "column", gap: tokens.spacingVerticalS, maxWidth: "820px" },
  episode: { display: "flex", flexDirection: "column", gap: tokens.spacingVerticalXXS },
  done: { color: tokens.colorPaletteGreenForeground1, display: "inline-flex", alignItems: "center", gap: tokens.spacingHorizontalXS },
  error: { color: tokens.colorPaletteRedForeground1 },
  warning: { color: tokens.colorPaletteDarkOrangeForeground1 },
  checks: {
    display: "flex",
    flexDirection: "column",
    gap: tokens.spacingVerticalXXS,
    minWidth: "190px",
    maxHeight: "180px",
    overflowY: "auto",
  },
});

type OptionsEntry =
  | { state: "loading" }
  | { state: "ready"; options: ThugtvServerOptions }
  | { state: "error"; message: string };

const audioKeyOf = (a: ThugtvAudio) => `${a.lang}::${a.label}`;
const subtitleKeyOf = (s: ThugtvSubtitle) => `${s.lang}::${s.label}`;

/** Audio por defecto: el original del título, si no español y, si no, el primero. */
function defaultAudio(audios: ThugtvAudio[], original: string | null): ThugtvAudio | null {
  if (audios.length === 0) return null;
  const lang = original?.trim().toLowerCase();
  return (
    (lang ? audios.find((a) => a.lang.toLowerCase() === lang) : undefined) ??
    audios.find((a) => /original/i.test(a.label)) ??
    audios.find((a) => a.lang.toLowerCase() === "es") ??
    audios[0]
  );
}

// Igual que `library::sanitize_filename` del núcleo: sin caracteres inválidos ni espacios/puntos finales.
function safeName(name: string): string {
  return name.replace(/[<>:"/\\|?*]/g, "").replace(/[\s.]+$/, "");
}

// Igual que `library::movie_name` del núcleo: "Título (Año)" sin caracteres inválidos.
function movieName(title: string, year: number | null): string {
  const raw = year != null ? `${title.trim()} (${year})` : title.trim();
  return safeName(raw);
}

function durationText(minutes: number | null): string | null {
  if (minutes == null || minutes <= 0) return null;
  const hours = Math.floor(minutes / 60);
  const rest = minutes % 60;
  if (hours === 0) return `${rest} min`;
  return rest === 0 ? `${hours} h` : `${hours} h ${rest} min`;
}

function ratingText(rating: number | null): string | null {
  if (rating == null || rating <= 0) return null;
  return `${rating.toFixed(1)}/10`;
}

function seasonLabel(s: ThugtvSeason): string {
  return s.name.trim() || `Temporada ${s.season_number}`;
}

function episodeLabel(e: ThugtvEpisode): string {
  return `Episodio ${e.episode_number}${e.title.trim() ? ` · ${e.title.trim()}` : ""}`;
}

type Props = { result: SearchResult; jobs: Job[]; onBack: () => void; onQueued: () => void };

export default function ThugtvPage({ result, jobs, onBack, onQueued }: Props) {
  const styles = useStyles();
  const [info, setInfo] = useState<ThugtvInfo | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [server, setServer] = useState<ThugtvServer>("falcon");
  const [entries, setEntries] = useState<Partial<Record<ThugtvServer, OptionsEntry>>>({});
  const cacheRef = useRef<Record<string, ThugtvServerOptions>>({});
  const [retry, setRetry] = useState(0);
  // `null` significa «aún sin tocar»: se marca el audio por defecto.
  const [audioKeys, setAudioKeys] = useState<Set<string> | null>(null);
  const [subtitleKeys, setSubtitleKeys] = useState<Set<string>>(new Set());
  const [height, setHeight] = useState<number | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  // Series: temporada elegida, episodios cargados, episodio cuyas opciones se consultan
  const [season, setSeason] = useState(1);
  const [episodes, setEpisodes] = useState<ThugtvEpisode[] | null>(null);
  const [episodesError, setEpisodesError] = useState<string | null>(null);
  const [loadingEpisodes, setLoadingEpisodes] = useState(false);
  const [episodeRetry, setEpisodeRetry] = useState(0);
  const [optionEpisode, setOptionEpisode] = useState<number | null>(null);
  const [selected, setSelected] = useState<Set<number>>(new Set());
  const [onDisk, setOnDisk] = useState<Set<number>>(new Set());
  const [seasonsOnDisk, setSeasonsOnDisk] = useState<number[]>([]);

  const isMovie = info?.media_type === "movie";
  const isSeries = info?.media_type === "tv";

  useEffect(() => {
    let cancelled = false;
    setInfo(null);
    setError(null);
    setServer("falcon");
    setEntries({});
    cacheRef.current = {};
    setAudioKeys(null);
    setSubtitleKeys(new Set());
    setHeight(null);
    setActionError(null);
    setSeason(1);
    setEpisodes(null);
    setEpisodesError(null);
    setLoadingEpisodes(false);
    setOptionEpisode(null);
    setSelected(new Set());
    setOnDisk(new Set());
    setSeasonsOnDisk([]);
    api
      .thugtvInfo(result.url)
      .then((i) => {
        if (cancelled) return;
        setInfo(i);
        if (i.media_type === "tv") setSeason(i.seasons[0]?.season_number ?? 1);
      })
      .catch((e) => {
        if (!cancelled) setError(errorMessage(e, "thugtv"));
      });
    return () => {
      cancelled = true;
    };
  }, [result.url]);

  // Temporada de una serie: carga los episodios (los especiales no vienen).
  useEffect(() => {
    if (!info || info.media_type !== "tv") return;
    if (info.seasons.length === 0) {
      setEpisodes([]);
      setLoadingEpisodes(false);
      return;
    }
    let cancelled = false;
    setEpisodes(null);
    setEpisodesError(null);
    setLoadingEpisodes(true);
    setOptionEpisode(null);
    setSelected(new Set());
    setOnDisk(new Set());
    api
      .thugtvSeason(result.url, season)
      .then((eps) => {
        if (cancelled) return;
        setEpisodes(eps);
        setOptionEpisode(eps[0]?.episode_number ?? null);
      })
      .catch((e) => {
        if (!cancelled) setEpisodesError(errorMessage(e, "thugtv"));
      })
      .finally(() => {
        if (!cancelled) setLoadingEpisodes(false);
      });
    return () => {
      cancelled = true;
    };
  }, [info, season, episodeRetry, result.url]);

  // Al cambiar de servidor se eligen de nuevo audio, subtítulos y calidad por defecto.
  useEffect(() => {
    setAudioKeys(null);
    setSubtitleKeys(new Set());
    setHeight(null);
    setActionError(null);
  }, [server]);

  // Las opciones dependen de la temporada y del episodio en una serie.
  useEffect(() => {
    if (!info || info.media_type !== "tv") return;
    setEntries({});
    cacheRef.current = {};
    setAudioKeys(null);
    setSubtitleKeys(new Set());
    setHeight(null);
    setActionError(null);
  }, [info, season, optionEpisode]);

  // Las opciones de cada servidor se piden solo la primera vez que se elige.
  useEffect(() => {
    if (!info) return;
    if (info.media_type === "tv" && (episodes == null || optionEpisode == null)) return;
    const key = info.media_type === "movie" ? server : `${server}:${season}:${optionEpisode}`;
    const cached = cacheRef.current[key];
    if (cached) {
      setEntries((prev) => ({ ...prev, [server]: { state: "ready", options: cached } }));
      return;
    }
    let cancelled = false;
    setEntries((prev) => ({ ...prev, [server]: { state: "loading" } }));
    api
      .thugtvOptions(
        result.url,
        info.media_type === "tv" ? season : null,
        info.media_type === "tv" ? optionEpisode : null,
        server,
      )
      .then((options) => {
        if (cancelled) return;
        cacheRef.current[key] = options;
        setEntries((prev) => ({ ...prev, [server]: { state: "ready", options } }));
      })
      .catch((e) => {
        if (cancelled) return;
        setEntries((prev) => ({
          ...prev,
          [server]: { state: "error", message: errorMessage(e, "thugtv") },
        }));
      });
    return () => {
      cancelled = true;
    };
  }, [info, episodes, optionEpisode, season, server, retry, result.url]);

  const folder = info == null ? "" : isMovie ? movieName(info.title, info.year) : safeName(info.title);
  const numbers = useMemo(() => episodes?.map((e) => e.episode_number) ?? [], [episodes]);

  // Qué episodios ya están en la biblioteca (se recalcula al terminar descargas).
  const finishedCount = jobs.filter(
    (j) => j.thugtv != null && j.anime === folder && j.status.state === "done",
  ).length;
  const refreshDisk = useCallback(() => {
    if (!info || !folder || info.media_type !== "tv") return;
    api.episodesOnDisk("thugtv", folder, false, season, numbers).then((n) => setOnDisk(new Set(n)));
    api.seasonsOnDisk("thugtv", folder).then(setSeasonsOnDisk);
  }, [info, folder, season, numbers]);
  useEffect(refreshDisk, [refreshDisk, finishedCount]);

  if (error)
    return (
      <>
        <Button icon={<ArrowLeftRegular />} appearance="subtle" onClick={onBack}>
          Volver
        </Button>
        <MessageBar intent="error">
          <MessageBarBody>{error}</MessageBarBody>
        </MessageBar>
      </>
    );
  if (!info) return <Loading label={`Cargando ${result.title}…`} />;

  const entry = entries[server];
  const serverReady = entry?.state === "ready" && entry.options.error == null ? entry.options : null;
  const audios = serverReady?.audios ?? [];
  const subtitles = serverReady?.subtitles ?? [];
  const defaultAudioOption = defaultAudio(audios, info.original_language);
  const defaultAudioKey = defaultAudioOption ? audioKeyOf(defaultAudioOption) : null;
  const selectedAudioKeys: Set<string> =
    audioKeys ?? new Set<string>(defaultAudioKey ? [defaultAudioKey] : []);
  const selectedAudios = audios.filter((a) => selectedAudioKeys.has(audioKeyOf(a)));
  const heights = [...new Set(selectedAudios.flatMap((a) => a.heights))].sort((a, b) => b - a);
  const chosenHeight = height != null && heights.includes(height) ? height : (heights[0] ?? null);
  const chosenSubtitles = subtitles.filter((s) => subtitleKeys.has(subtitleKeyOf(s)));

  const urlMatches = (j: Job) =>
    j.thugtv != null && (j.anime_url === result.url || j.thugtv.url === result.url);

  const movieJobs = jobs.filter((j) => urlMatches(j) && j.is_movie);
  const queued = movieJobs.some((j) => !isFinished(j));
  const doneJob = movieJobs.find((j) => j.status.state === "done" || j.status.state === "skipped");

  const meta = [
    info.year != null ? String(info.year) : null,
    durationText(info.duration),
    ratingText(info.rating),
  ]
    .filter(Boolean)
    .join(" · ");

  const name = isMovie ? movieName(info.title, info.year) : safeName(info.title);
  const seasonEpisodes = episodes ?? [];
  const pending = numbers.filter((n) => !onDisk.has(n));
  const seriesJobs = jobs.filter(
    (j) => urlMatches(j) && !j.is_movie && j.season === season,
  );
  const jobFor = (n: number): Job | null => {
    const list = seriesJobs.filter((j) => j.episode === n);
    return [...list].reverse().find((j) => !isFinished(j)) ?? list[list.length - 1] ?? null;
  };
  const seriesInLibrary =
    onDisk.size > 0 ||
    seriesJobs.some((j) => j.status.state === "done" || j.status.state === "skipped");

  const optionsReady = serverReady != null && selectedAudios.length > 0 && chosenHeight != null;
  const canMovieDownload =
    isMovie && optionsReady && !queued && doneJob == null;
  const canSeriesDownload = isSeries && optionsReady && optionEpisode != null;

  const currentSeason = info.seasons.find((s) => s.season_number === season);
  const currentSeasonLabel = currentSeason ? seasonLabel(currentSeason) : `Temporada ${season}`;

  const serverStatus = (id: ThugtvServer): string | null => {
    const e = entries[id];
    if (!e) return null;
    if (e.state === "loading") return "cargando…";
    if (e.state === "error") return "error";
    return e.options.error ? "sin copia" : "disponible";
  };

  async function downloadMovie() {
    if (!info || selectedAudios.length === 0 || chosenHeight == null) return;
    setActionError(null);
    try {
      await api.enqueueThugtvDownloads({
        url: result.url,
        title: info.title,
        year: info.year,
        image: info.poster,
        isMovie: true,
        season: 1,
        episodes: [1],
        server,
        audios: selectedAudios.map((a) => a.label),
        subtitles: chosenSubtitles,
        height: chosenHeight,
      });
      onQueued();
    } catch (e) {
      setActionError(errorMessage(e, "thugtv"));
    }
  }

  async function downloadEpisodes(list: number[]) {
    if (!info || list.length === 0 || selectedAudios.length === 0 || chosenHeight == null) return;
    setActionError(null);
    try {
      await api.enqueueThugtvDownloads({
        url: result.url,
        title: info.title,
        year: info.year,
        image: info.poster,
        isMovie: false,
        season,
        episodes: list,
        server,
        audios: selectedAudios.map((a) => a.label),
        subtitles: chosenSubtitles,
        height: chosenHeight,
      });
      setSelected(new Set());
      onQueued();
    } catch (e) {
      setActionError(errorMessage(e, "thugtv"));
    }
  }

  async function openFolder() {
    if (isMovie && doneJob) {
      await revealItemInDir(doneJob.output);
      return;
    }
    await revealItemInDir(await api.animeFolder("thugtv", folder));
  }

  const toggle = (n: number, on: boolean) => {
    const s = new Set(selected);
    if (on) s.add(n);
    else s.delete(n);
    setSelected(s);
  };

  const toggleAudio = (key: string, on: boolean) => {
    setAudioKeys((prev) => {
      const next = new Set(prev ?? selectedAudioKeys);
      if (on) next.add(key);
      else next.delete(key);
      return next;
    });
  };

  const toggleSubtitle = (key: string, on: boolean) => {
    setSubtitleKeys((prev) => {
      const next = new Set(prev);
      if (on) next.add(key);
      else next.delete(key);
      return next;
    });
  };

  return (
    <>
      <Button icon={<ArrowLeftRegular />} appearance="subtle" onClick={onBack} style={{ alignSelf: "flex-start" }}>
        Volver
      </Button>

      <div className={styles.header}>
        {info.poster && <img className={styles.poster} src={info.poster} alt="" />}
        <div className={styles.meta}>
          <Title2>{info.title}</Title2>
          <Text>
            <Badge appearance="tint">{isMovie ? "Película" : "Serie"}</Badge>
            {meta && ` · ${meta}`}
          </Text>
          {info.genres.length > 0 && (
            <Text size={200} className={styles.hint}>
              {info.genres.join(" · ")}
            </Text>
          )}
          {info.synopsis && <Text className={styles.synopsis}>{info.synopsis}</Text>}

          {isSeries && (
            <div className={styles.actions}>
              <Field label="Temporada">
                <Dropdown
                  style={{ minWidth: "210px" }}
                  disabled={info.seasons.length === 0}
                  value={currentSeasonLabel}
                  selectedOptions={[String(season)]}
                  onOptionSelect={(_, d) => d.optionValue && setSeason(Number(d.optionValue))}
                >
                  {info.seasons.map((s) => {
                    const label = seasonLabel(s);
                    return (
                      <Option key={s.season_number} value={String(s.season_number)} text={label}>
                        {label}
                      </Option>
                    );
                  })}
                </Dropdown>
              </Field>
              {episodes != null && episodes.length > 0 && (
                <Field label="Opciones del episodio">
                  <Dropdown
                    style={{ minWidth: "210px" }}
                    value={optionEpisode != null ? `Episodio ${optionEpisode}` : "—"}
                    selectedOptions={optionEpisode != null ? [String(optionEpisode)] : []}
                    onOptionSelect={(_, d) => d.optionValue && setOptionEpisode(Number(d.optionValue))}
                  >
                    {episodes.map((e) => (
                      <Option
                        key={e.episode_number}
                        value={String(e.episode_number)}
                        text={`Episodio ${e.episode_number}`}
                      >
                        Episodio {e.episode_number}
                      </Option>
                    ))}
                  </Dropdown>
                </Field>
              )}
            </div>
          )}

          <div className={styles.actions}>
            <Field label="Servidor">
              <Dropdown
                style={{ minWidth: "190px" }}
                value={thugtvServerName(server)}
                selectedOptions={[server]}
                onOptionSelect={(_, d) => d.optionValue && setServer(d.optionValue as ThugtvServer)}
              >
                {THUGTV_SERVERS.map(({ id, name: label }) => {
                  const status = serverStatus(id);
                  const text = status ? `${label} · ${status}` : label;
                  return (
                    <Option key={id} value={id} text={text}>
                      {text}
                    </Option>
                  );
                })}
              </Dropdown>
            </Field>
          </div>

          {isSeries && loadingEpisodes && (
            <Loading size={16} label="Cargando episodios…" />
          )}
          {isSeries && episodesError && (
            <MessageBar intent="error">
              <MessageBarBody>
                {episodesError}{" "}
                <Button size="small" appearance="transparent" onClick={() => setEpisodeRetry((n) => n + 1)}>
                  Reintentar
                </Button>
              </MessageBarBody>
            </MessageBar>
          )}
          {entry?.state === "loading" && (
            <Loading size={16} label={`Consultando ${thugtvServerName(server)}…`} />
          )}
          {entry?.state === "error" && (
            <MessageBar intent="error">
              <MessageBarBody>
                {entry.message}{" "}
                <Button size="small" appearance="transparent" onClick={() => setRetry((n) => n + 1)}>
                  Reintentar
                </Button>
              </MessageBarBody>
            </MessageBar>
          )}
          {entry?.state === "ready" && entry.options.error && (
            <MessageBar intent="warning">
              <MessageBarBody>
                {thugtvServerName(server)} no tiene copia: {entry.options.error}
              </MessageBarBody>
            </MessageBar>
          )}

          {serverReady && (
            <div className={styles.actions}>
              {audios.length > 0 && (
                <Field label="Audio">
                  <div className={styles.checks}>
                    {audios.map((a) => {
                      const key = audioKeyOf(a);
                      return (
                        <Checkbox
                          key={key}
                          label={a.label}
                          checked={selectedAudioKeys.has(key)}
                          onChange={(_, d) => toggleAudio(key, !!d.checked)}
                        />
                      );
                    })}
                  </div>
                </Field>
              )}
              <Field label="Subtítulos">
                {subtitles.length > 0 ? (
                  <div className={styles.checks}>
                    {subtitles.map((s) => {
                      const key = subtitleKeyOf(s);
                      return (
                        <Checkbox
                          key={key}
                          label={s.label}
                          checked={subtitleKeys.has(key)}
                          onChange={(_, d) => toggleSubtitle(key, !!d.checked)}
                        />
                      );
                    })}
                  </div>
                ) : (
                  <Text size={200} className={styles.hint}>
                    No hay subtítulos disponibles.
                  </Text>
                )}
              </Field>
              <Field label="Calidad">
                <Dropdown
                  style={{ minWidth: "110px" }}
                  disabled={selectedAudios.length === 0 || heights.length === 0}
                  value={chosenHeight != null ? `${chosenHeight}p` : "—"}
                  selectedOptions={chosenHeight != null ? [String(chosenHeight)] : []}
                  onOptionSelect={(_, d) => d.optionValue && setHeight(Number(d.optionValue))}
                >
                  {heights.map((h) => (
                    <Option key={h} value={String(h)} text={`${h}p`}>
                      {`${h}p`}
                    </Option>
                  ))}
                </Dropdown>
              </Field>
            </div>
          )}
          {serverReady && audios.length === 0 && (
            <MessageBar intent="warning">
              <MessageBarBody>{thugtvServerName(server)} no ofrece pistas de audio.</MessageBarBody>
            </MessageBar>
          )}
          {serverReady && audios.length > 0 && selectedAudios.length === 0 && (
            <MessageBar intent="warning">
              <MessageBarBody>Selecciona al menos un audio para poder descargar.</MessageBarBody>
            </MessageBar>
          )}

          {isSeries && onDisk.size === 0 && seasonsOnDisk.some((n) => n !== season) && (
            <MessageBar intent="info">
              <MessageBarBody>
                Ya tienes episodios de «{name}» en la temporada{" "}
                {seasonsOnDisk
                  .filter((n) => n !== season)
                  .map((n, i) => (
                    <span key={n}>
                      {i > 0 && ", "}
                      <Button appearance="transparent" size="small" onClick={() => setSeason(n)}>
                        {n}
                      </Button>
                    </span>
                  ))}
              </MessageBarBody>
            </MessageBar>
          )}

          <Text size={200} className={styles.hint}>
            {isMovie ? (
              <>
                Se guarda en la carpeta de ThugTV como{" "}
                <strong>
                  {name}/{name}.mp4
                </strong>
                .
              </>
            ) : (
              <>
                Se guarda en la carpeta de ThugTV dentro de <strong>{name}</strong>. El formato Jellyfin
                (carpetas Season NN) se elige en Ajustes.
              </>
            )}
          </Text>

          <div className={styles.actions}>
            {isMovie ? (
              <>
                <Button
                  appearance="primary"
                  icon={<ArrowDownloadRegular />}
                  disabled={!canMovieDownload}
                  onClick={downloadMovie}
                >
                  {queued ? "En cola" : doneJob ? "Ya descargado" : "Descargar película"}
                </Button>
                {doneJob && (
                  <Button icon={<FolderOpenRegular />} appearance="subtle" onClick={openFolder}>
                    Abrir carpeta
                  </Button>
                )}
              </>
            ) : (
              <>
                <Button
                  appearance="primary"
                  icon={<ArrowDownloadRegular />}
                  disabled={!canSeriesDownload || pending.length === 0}
                  onClick={() => downloadEpisodes(pending)}
                >
                  Descargar temporada ({pending.length})
                </Button>
                <Button
                  icon={<ArrowDownloadRegular />}
                  disabled={!canSeriesDownload || selected.size === 0}
                  onClick={() => downloadEpisodes([...selected])}
                >
                  Descargar episodios ({selected.size})
                </Button>
                <Button
                  icon={<FolderOpenRegular />}
                  appearance="subtle"
                  disabled={!seriesInLibrary}
                  onClick={openFolder}
                >
                  Abrir carpeta
                </Button>
              </>
            )}
          </div>

          {actionError && (
            <MessageBar intent="error">
              <MessageBarBody>{actionError}</MessageBarBody>
            </MessageBar>
          )}

          {isSeries && seasonEpisodes.length > 0 && (
            <div className={styles.episodes}>
              {seasonEpisodes.map((e) => {
                const n = e.episode_number;
                const j = jobFor(n);
                const status = j?.status;
                const active =
                  status != null &&
                  !["done", "skipped", "failed", "cancelled"].includes(status.state);
                const failedMsg = status?.state === "failed" ? status.message : null;
                const waitingMsg = status?.state === "waiting" ? status.message : null;
                const percent = status?.state === "downloading" ? status.percent : null;
                const inLibrary =
                  onDisk.has(n) || status?.state === "done" || status?.state === "skipped";
                const suffix =
                  status == null || inLibrary
                    ? ""
                    : failedMsg != null
                      ? " · error"
                      : status.state === "downloading"
                        ? ` · ${percent != null ? `${percent.toFixed(0)} %` : "descargando"}`
                        : status.state === "resolving"
                          ? " · preparando"
                          : status.state === "waiting"
                            ? " · reintentando"
                            : status.state === "queued"
                              ? " · en cola"
                              : "";
                return (
                  <div key={n} className={styles.episode}>
                    {inLibrary ? (
                      <Text className={styles.done}>
                        <CheckmarkCircleRegular /> {episodeLabel(e)}
                      </Text>
                    ) : (
                      <Checkbox
                        label={`${episodeLabel(e)}${suffix}`}
                        checked={selected.has(n)}
                        disabled={active}
                        onChange={(_, d) => toggle(n, !!d.checked)}
                      />
                    )}
                    {status?.state === "downloading" && (
                      <ProgressBar
                        value={percent != null ? percent / 100 : undefined}
                        thickness="medium"
                      />
                    )}
                    {failedMsg != null && (
                      <Text size={200} className={styles.error}>
                        Error: {failedMsg}
                      </Text>
                    )}
                    {waitingMsg != null && (
                      <Text size={200} className={styles.warning}>
                        Reintentando: {waitingMsg}
                      </Text>
                    )}
                  </div>
                );
              })}
            </div>
          )}
        </div>
      </div>
    </>
  );
}
