import { useEffect, useRef, useState } from "react";
import {
  Badge,
  Button,
  Dropdown,
  Field,
  MessageBar,
  MessageBarBody,
  Option,
  Text,
  Title2,
  makeStyles,
  tokens,
} from "@fluentui/react-components";
import { ArrowDownloadRegular, ArrowLeftRegular, FolderOpenRegular } from "@fluentui/react-icons";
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
  type ThugtvInfo,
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

// Igual que `library::movie_name` del núcleo: "Título (Año)" sin caracteres inválidos.
function movieName(title: string, year: number | null): string {
  const raw = year != null ? `${title.trim()} (${year})` : title.trim();
  return raw.replace(/[<>:"/\\|?*]/g, "").replace(/[\s.]+$/, "");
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

type Props = { result: SearchResult; jobs: Job[]; onBack: () => void; onQueued: () => void };

export default function ThugtvPage({ result, jobs, onBack, onQueued }: Props) {
  const styles = useStyles();
  const [info, setInfo] = useState<ThugtvInfo | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [server, setServer] = useState<ThugtvServer>("falcon");
  const [entries, setEntries] = useState<Partial<Record<ThugtvServer, OptionsEntry>>>({});
  const cacheRef = useRef<Partial<Record<ThugtvServer, ThugtvServerOptions>>>({});
  const [retry, setRetry] = useState(0);
  const [audioKey, setAudioKey] = useState<string | null>(null);
  const [subtitleKey, setSubtitleKey] = useState<string | null>(null);
  const [height, setHeight] = useState<number | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    setInfo(null);
    setError(null);
    setServer("falcon");
    setEntries({});
    cacheRef.current = {};
    setAudioKey(null);
    setSubtitleKey(null);
    setHeight(null);
    setActionError(null);
    api
      .thugtvInfo(result.url)
      .then((i) => {
        if (!cancelled) setInfo(i);
      })
      .catch((e) => {
        if (!cancelled) setError(errorMessage(e, "thugtv"));
      });
    return () => {
      cancelled = true;
    };
  }, [result.url]);

  // Al cambiar de servidor se eligen de nuevo audio, subtítulo y calidad por defecto.
  useEffect(() => {
    setAudioKey(null);
    setSubtitleKey(null);
    setHeight(null);
    setActionError(null);
  }, [server]);

  // Las opciones de cada servidor se piden solo la primera vez que se elige.
  useEffect(() => {
    if (!info || info.media_type !== "movie") return;
    const cached = cacheRef.current[server];
    if (cached) {
      setEntries((prev) => ({ ...prev, [server]: { state: "ready", options: cached } }));
      return;
    }
    let cancelled = false;
    setEntries((prev) => ({ ...prev, [server]: { state: "loading" } }));
    api
      .thugtvOptions(result.url, null, null, server)
      .then((options) => {
        if (cancelled) return;
        cacheRef.current[server] = options;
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
  }, [info, server, retry, result.url]);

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
  const audio =
    audios.find((a) => audioKeyOf(a) === audioKey) ?? defaultAudio(audios, info.original_language);
  const activeAudioKey = audio ? audioKeyOf(audio) : null;
  const heights = audio ? [...audio.heights].sort((a, b) => b - a) : [];
  const chosenHeight = height != null && heights.includes(height) ? height : (heights[0] ?? null);
  const chosenSubtitle = subtitles.find((s) => subtitleKeyOf(s) === subtitleKey) ?? null;

  const movieJobs = jobs.filter(
    (j) =>
      j.thugtv != null &&
      j.is_movie &&
      (j.anime_url === result.url || j.thugtv.url === result.url),
  );
  const queued = movieJobs.some((j) => !isFinished(j));
  const doneJob = movieJobs.find((j) => j.status.state === "done" || j.status.state === "skipped");

  const name = movieName(info.title, info.year);
  const meta = [
    info.year != null ? String(info.year) : null,
    durationText(info.duration),
    ratingText(info.rating),
  ]
    .filter(Boolean)
    .join(" · ");
  const isMovie = info.media_type === "movie";
  const canDownload =
    isMovie && serverReady != null && audio != null && chosenHeight != null && !queued && doneJob == null;

  const serverStatus = (id: ThugtvServer): string | null => {
    const e = entries[id];
    if (!e) return null;
    if (e.state === "loading") return "cargando…";
    if (e.state === "error") return "error";
    return e.options.error ? "sin copia" : "disponible";
  };

  async function download() {
    if (!info || !audio || chosenHeight == null) return;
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
        audio: audio.label,
        subtitle: chosenSubtitle,
        height: chosenHeight,
      });
      onQueued();
    } catch (e) {
      setActionError(errorMessage(e, "thugtv"));
    }
  }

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

          {isMovie ? (
            <>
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
                  <Field label="Audio">
                    <Dropdown
                      style={{ minWidth: "190px" }}
                      disabled={audios.length === 0}
                      value={audio?.label ?? "—"}
                      selectedOptions={activeAudioKey ? [activeAudioKey] : []}
                      onOptionSelect={(_, d) => {
                        setAudioKey(d.optionValue ?? null);
                        setHeight(null);
                      }}
                    >
                      {audios.map((a) => (
                        <Option key={audioKeyOf(a)} value={audioKeyOf(a)} text={a.label}>
                          {a.label}
                        </Option>
                      ))}
                    </Dropdown>
                  </Field>
                  <Field label="Subtítulos">
                    <Dropdown
                      style={{ minWidth: "190px" }}
                      value={chosenSubtitle?.label ?? "Ninguno"}
                      selectedOptions={[chosenSubtitle ? subtitleKeyOf(chosenSubtitle) : ""]}
                      onOptionSelect={(_, d) => setSubtitleKey(d.optionValue ? d.optionValue : null)}
                    >
                      <Option value="" text="Ninguno">
                        Ninguno
                      </Option>
                      {subtitles.map((s) => (
                        <Option key={subtitleKeyOf(s)} value={subtitleKeyOf(s)} text={s.label}>
                          {s.label}
                        </Option>
                      ))}
                    </Dropdown>
                  </Field>
                  <Field label="Calidad">
                    <Dropdown
                      style={{ minWidth: "110px" }}
                      disabled={!audio || heights.length === 0}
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

              <Text size={200} className={styles.hint}>
                Se guarda en la carpeta de ThugTV como{" "}
                <strong>
                  {name}/{name}.mp4
                </strong>
                .
              </Text>

              <div className={styles.actions}>
                <Button
                  appearance="primary"
                  icon={<ArrowDownloadRegular />}
                  disabled={!canDownload}
                  onClick={download}
                >
                  {queued ? "En cola" : doneJob ? "Ya descargado" : "Descargar película"}
                </Button>
                {doneJob && (
                  <Button
                    icon={<FolderOpenRegular />}
                    appearance="subtle"
                    onClick={() => revealItemInDir(doneJob.output)}
                  >
                    Abrir carpeta
                  </Button>
                )}
              </div>
              {actionError && (
                <MessageBar intent="error">
                  <MessageBarBody>{actionError}</MessageBarBody>
                </MessageBar>
              )}
            </>
          ) : (
            <MessageBar intent="info">
              <MessageBarBody>
                La descarga de episodios de series estará disponible en el siguiente paso.
              </MessageBarBody>
            </MessageBar>
          )}
        </div>
      </div>
    </>
  );
}
