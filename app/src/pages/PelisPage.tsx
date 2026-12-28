import { useEffect, useMemo, useState } from "react";
import {
  Badge,
  Button,
  Dropdown,
  Field,
  MessageBar,
  MessageBarBody,
  Option,
  Radio,
  RadioGroup,
  Subtitle2,
  Table,
  TableBody,
  TableCell,
  TableHeader,
  TableHeaderCell,
  TableRow,
  Text,
  Title2,
  makeStyles,
  tokens,
} from "@fluentui/react-components";
import {
  ArrowDownloadRegular,
  ArrowLeftRegular,
  FolderOpenRegular,
  OpenRegular,
  PlayRegular,
} from "@fluentui/react-icons";
import { openUrl, revealItemInDir } from "@tauri-apps/plugin-opener";
import {
  api,
  errorMessage,
  isFinished,
  type Job,
  type PelisDownload,
  type PelisInfo,
  type PelisOption,
  type PelisQuality,
  type SearchResult,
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
  links: { display: "flex", flexDirection: "column", gap: tokens.spacingVerticalS, maxWidth: "820px" },
});

// Vidara y Okhd se descargan con yt-dlp; Byse abre su página en la ventana integrada.
const ytdlp = (kind: PelisOption["kind"]) => kind === "vidara" || kind === "okhd";
const supported = (kind: PelisOption["kind"]) => ytdlp(kind) || kind === "byse";

const optionLabel = (o: PelisOption) =>
  `Opción ${o.number} · ${o.server}${
    supported(o.kind) ? (o.kind === "byse" ? " · no oficial" : "") : " · no disponible"
  }`;

/** Primera opción descargable del idioma; si no hay, la primera que haya. */
function firstOption(options: PelisOption[], language: string): PelisOption | undefined {
  const same = options.filter((o) => o.language === language);
  return same.find((o) => supported(o.kind)) ?? same[0];
}

// Igual que `library::movie_name` del núcleo: "Título (Año)" sin caracteres inválidos.
function movieName(title: string, year: number | null): string {
  const raw = year != null ? `${title.trim()} (${year})` : title.trim();
  return raw.replace(/[<>:"/\\|?*]/g, "").replace(/[\s.]+$/, "");
}

type Props = { result: SearchResult; jobs: Job[]; onBack: () => void; onQueued: () => void };

export default function PelisPage({ result, jobs, onBack, onQueued }: Props) {
  const styles = useStyles();
  const [info, setInfo] = useState<PelisInfo | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [language, setLanguage] = useState("");
  const [optionUrl, setOptionUrl] = useState<string | null>(null);
  const [qualities, setQualities] = useState<PelisQuality[] | null>(null);
  const [qualityError, setQualityError] = useState<string | null>(null);
  const [loadingQualities, setLoadingQualities] = useState(false);
  const [height, setHeight] = useState<number | null>(null);

  useEffect(() => {
    let cancelled = false;
    setInfo(null);
    setError(null);
    setLanguage("");
    setOptionUrl(null);
    api
      .pelisInfo(result.url)
      .then((i) => {
        if (cancelled) return;
        setInfo(i);
        const lang = i.options[0]?.language ?? "";
        setLanguage(lang);
        setOptionUrl(firstOption(i.options, lang)?.url ?? null);
      })
      .catch((e) => {
        if (!cancelled) setError(errorMessage(e, "pelisforte"));
      });
    return () => {
      cancelled = true;
    };
  }, [result.url]);

  const options = useMemo(() => info?.options ?? [], [info]);
  const languages = useMemo(() => [...new Set(options.map((o) => o.language))], [options]);
  const current = options.filter((o) => o.language === language);
  const option = current.find((o) => o.url === optionUrl) ?? null;
  const canDownload = option != null && supported(option.kind);
  const webOption = option?.kind === "byse";

  // Calidades reales de la opción elegida (el máster no trae "Auto"); la mejor por defecto
  useEffect(() => {
    setQualities(null);
    setHeight(null);
    setQualityError(null);
    if (!option || !ytdlp(option.kind)) {
      setLoadingQualities(false);
      return;
    }
    let cancelled = false;
    setLoadingQualities(true);
    api
      .pelisOption(option.url)
      .then((res) => {
        if (cancelled) return;
        const sorted = [...res.qualities].sort((a, b) => b.height - a.height);
        setQualities(sorted);
        setHeight(sorted[0]?.height ?? null);
      })
      .catch((e) => {
        if (!cancelled) setQualityError(errorMessage(e, "pelisforte"));
      })
      .finally(() => {
        if (!cancelled) setLoadingQualities(false);
      });
    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [option?.url, option?.kind]);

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

  const name = movieName(info.title, info.year);
  // Idiomas que solo tienen enlaces externos (sin opción del reproductor)
  const linkOnlyLanguages = [...new Set(info.downloads.map((d) => d.language))].filter(
    (l) => !languages.includes(l),
  );
  const meta = [
    info.year != null ? String(info.year) : null,
    info.duration,
    info.tmdb != null ? `TMDB ${info.tmdb}` : null,
  ]
    .filter(Boolean)
    .join(" · ");
  const quality = qualities?.find((q) => q.height === height) ?? null;
  const movieJobs = jobs.filter(
    (j) => (j.pelis != null || j.pelis_web != null) && j.anime_url === info.url,
  );
  const queued = movieJobs.some((j) => !isFinished(j));
  const doneJob = movieJobs.find((j) => j.status.state === "done" || j.status.state === "skipped");

  function chooseLanguage(lang: string) {
    setLanguage(lang);
    setOptionUrl(firstOption(options, lang)?.url ?? null);
  }

  async function download() {
    if (!info || !option) return;
    if (option.kind === "byse") {
      await api.enqueuePelisWebDownload({
        url: info.url,
        title: info.title,
        year: info.year,
        image: info.image,
        sourceUrl: option.url,
        server: option.server,
        language: option.language,
        quality: null,
        kind: "byse",
      });
      onQueued();
      return;
    }
    if (!quality) return;
    await api.enqueuePelisDownloads({
      url: info.url,
      title: info.title,
      year: info.year,
      image: info.image,
      option,
      height: quality.height,
    });
    onQueued();
  }

  async function downloadLink(d: PelisDownload) {
    if (!info) return;
    await api.enqueuePelisWebDownload({
      url: info.url,
      title: info.title,
      year: info.year,
      image: info.image,
      sourceUrl: d.url,
      server: d.server,
      language: d.language,
      quality: d.quality,
      kind: "link",
    });
    onQueued();
  }

  return (
    <>
      <Button icon={<ArrowLeftRegular />} appearance="subtle" onClick={onBack} style={{ alignSelf: "flex-start" }}>
        Volver
      </Button>

      <div className={styles.header}>
        {info.image && <img className={styles.poster} src={info.image} alt="" />}
        <div className={styles.meta}>
          <Title2>{info.title}</Title2>
          <Text>
            <Badge appearance="tint">Película</Badge>
            {meta && ` · ${meta}`}
          </Text>

          {options.length === 0 ? (
            <MessageBar intent="warning">
              <MessageBarBody>Esta película no tiene opciones de reproducción.</MessageBarBody>
            </MessageBar>
          ) : (
            <>
              <div className={styles.actions}>
                <Field label="Idioma">
                  <RadioGroup layout="horizontal" value={language} onChange={(_, d) => chooseLanguage(d.value)}>
                    {languages.map((l) => (
                      <Radio key={l} value={l} label={l} />
                    ))}
                  </RadioGroup>
                </Field>
                <Field label="Opción">
                  <Dropdown
                    style={{ minWidth: "250px" }}
                    value={option ? optionLabel(option) : "—"}
                    selectedOptions={option ? [option.url] : []}
                    onOptionSelect={(_, d) => d.optionValue && setOptionUrl(d.optionValue)}
                  >
                    {current.map((o) => (
                      <Option key={o.url} value={o.url} text={optionLabel(o)} disabled={!supported(o.kind)}>
                        {optionLabel(o)}
                      </Option>
                    ))}
                  </Dropdown>
                </Field>
                {!webOption && (
                  <Field label="Calidad">
                    <Dropdown
                      style={{ minWidth: "120px" }}
                      disabled={!canDownload || loadingQualities || !qualities || qualities.length === 0}
                      value={
                        loadingQualities
                          ? "Cargando…"
                          : quality
                            ? quality.label
                            : option && !canDownload
                              ? "No disponible"
                              : "—"
                      }
                      selectedOptions={quality ? [String(quality.height)] : []}
                      onOptionSelect={(_, d) => d.optionValue && setHeight(Number(d.optionValue))}
                    >
                      {(qualities ?? []).map((q) => (
                        <Option key={q.height} value={String(q.height)} text={q.label}>
                          {q.label}
                        </Option>
                      ))}
                    </Dropdown>
                  </Field>
                )}
              </div>

              {webOption && (
                <MessageBar intent="info">
                  <MessageBarBody>
                    Byse es un servicio externo, no una opción oficial de PelisForte. Se abrirá en una ventana
                    integrada de Remo: completa allí la verificación y elige la calidad; la película se guardará
                    en tu biblioteca.
                  </MessageBarBody>
                </MessageBar>
              )}
              {option && !canDownload && (
                <MessageBar intent="info">
                  <MessageBarBody>
                    En {language} esta película solo tiene{" "}
                    {current.length === 1
                      ? `la opción ${option.server}`
                      : `las opciones ${current.map((o) => o.server).join(", ")}`}
                    , que Remo todavía no puede descargar: por ahora funcionan Vidara y Okhd (yt-dlp) y Byse
                    (ventana integrada).
                    {info.downloads.length > 0 &&
                      " Si hay enlaces en «Descargar enlaces» abajo, puedes descargarlos en una ventana integrada o abrirlos en tu navegador."}
                  </MessageBarBody>
                </MessageBar>
              )}
              {qualityError && (
                <MessageBar intent="error">
                  <MessageBarBody>{qualityError}</MessageBarBody>
                </MessageBar>
              )}
              {canDownload && !loadingQualities && !qualityError && qualities?.length === 0 && (
                <MessageBar intent="warning">
                  <MessageBarBody>Esta opción no tiene calidades disponibles.</MessageBarBody>
                </MessageBar>
              )}
              {linkOnlyLanguages.length > 0 && (
                <Text size={200} className={styles.hint}>
                  «{linkOnlyLanguages.join(", ")}» {linkOnlyLanguages.length === 1 ? "no tiene" : "no tienen"} opción
                  del reproductor; en «Descargar enlaces» (abajo) hay enlaces externos (no oficiales) que puedes
                  descargar en una ventana integrada de Remo.
                </Text>
              )}
            </>
          )}

          <Text size={200} className={styles.hint}>
            Se guarda en la carpeta de PelisForte como{" "}
            <strong>
              {name}/{name}.mp4
            </strong>
            .
          </Text>

          <div className={styles.actions}>
            <Button
              appearance="primary"
              icon={<ArrowDownloadRegular />}
              disabled={!canDownload || (!webOption && !quality) || queued || doneJob != null}
              onClick={download}
            >
              {queued ? "En cola" : doneJob ? "Ya descargado" : "Descargar película"}
            </Button>
            {info.trailer && (
              <Button
                icon={<PlayRegular />}
                appearance="subtle"
                onClick={() => openUrl(`https://www.youtube.com/watch?v=${info.trailer}`)}
              >
                Ver tráiler
              </Button>
            )}
            {doneJob && (
              <Button icon={<FolderOpenRegular />} appearance="subtle" onClick={() => revealItemInDir(doneJob.output)}>
                Abrir carpeta
              </Button>
            )}
          </div>
        </div>
      </div>

      {info.downloads.length > 0 && (
        <div className={styles.links}>
          <Subtitle2>Descargar enlaces</Subtitle2>
          <Text size={200} className={styles.hint}>
            Enlaces externos de la web (Megaup, 1fichier…), no opciones oficiales de PelisForte. «Descargar» abre
            la página en una ventana integrada de Remo y guarda el archivo en tu biblioteca; «Abrir» lo abre en
            tu navegador.
          </Text>
          <Table>
            <TableHeader>
              <TableRow>
                <TableHeaderCell>Servidor</TableHeaderCell>
                <TableHeaderCell>Idioma</TableHeaderCell>
                <TableHeaderCell>Calidad</TableHeaderCell>
                <TableHeaderCell>Enlace</TableHeaderCell>
              </TableRow>
            </TableHeader>
            <TableBody>
              {info.downloads.map((d, i) => (
                <TableRow key={`${d.url}-${i}`}>
                  <TableCell>{d.server}</TableCell>
                  <TableCell>{d.language}</TableCell>
                  <TableCell>{d.quality}</TableCell>
                  <TableCell>
                    <Button
                      icon={<ArrowDownloadRegular />}
                      appearance="subtle"
                      size="small"
                      disabled={queued || doneJob != null}
                      onClick={() => downloadLink(d)}
                    >
                      Descargar
                    </Button>
                    <Button icon={<OpenRegular />} appearance="subtle" size="small" onClick={() => openUrl(d.url)}>
                      Abrir
                    </Button>
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </div>
      )}
    </>
  );
}
