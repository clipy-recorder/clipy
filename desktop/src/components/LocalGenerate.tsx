import { convertFileSrc } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-shell";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { useEffect, useMemo, useState, type MouseEvent, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { useFormatter, useTranslations } from "use-intl";
import { Icon, type IconName } from "./recorder/ui";
import {
  LOCAL_DOC_TYPES,
  generateLocalDocument,
  printLocalDocument,
  readLocalDocuments,
  saveLocalDocumentDocx,
  type LocalDocType,
  type LocalDocumentDto,
  type SavedFileDto,
} from "../lib/bridge";
import { deviceName } from "../lib/platform";

const TYPE_ICON: Record<LocalDocType, IconName> = {
  sop: "notes",
  how_to_guide: "lines",
  bug_report: "bug",
  qa_steps: "check",
  pr_description: "code",
  code_doc: "code",
};

/**
 * Points each frame image at the file in this recording's
 * folder. The HTML comes sanitized from the app (frames only, web links only,
 * raw HTML as text); this only swaps image sources.
 */
export function withFrameSources(html: string, directory: string, toUrl: (path: string) => string = convertFileSrc): string {
  const doc = new DOMParser().parseFromString(html, "text/html");
  const windowsPath = directory.includes("\\");
  for (const img of Array.from(doc.querySelectorAll("img"))) {
    // Saved documents name frames from `documents/`: `../frames/<name>.jpg`.
    const src = (img.getAttribute("src") ?? "").replace(/^\.\.\//, "");
    if (!/^frames\/[A-Za-z0-9_-]+\.jpg$/.test(src)) {
      img.remove();
      continue;
    }
    const path = windowsPath ? `${directory}\\${src.replace("/", "\\")}` : `${directory}/${src}`;
    img.setAttribute("src", toUrl(path));
    img.setAttribute("loading", "lazy");
  }
  return doc.body.innerHTML;
}

type Props = {
  id: string;
  directory: string;
  /** The file name the save dialog suggests (title and date). */
  baseName: string;
  onSaved: (file: SavedFileDto) => void;
  onError: (message: string) => void;
};

export function LocalGenerate({ id, directory, baseName, onSaved, onError }: Props) {
  const t = useTranslations("desktop.library.generate");
  const format = useFormatter();
  const [docs, setDocs] = useState<Partial<Record<LocalDocType, LocalDocumentDto>>>({});
  const [selected, setSelected] = useState<LocalDocType>("sop");
  const [generating, setGenerating] = useState<LocalDocType | null>(null);
  const [failure, setFailure] = useState<string | null>(null);
  const [busy, setBusy] = useState<"word" | "pdf" | null>(null);
  const [copied, setCopied] = useState(false);

  useEffect(() => {
    let active = true;
    setDocs({});
    setFailure(null);
    readLocalDocuments(id)
      .then((list) => {
        if (!active) return;
        setDocs(Object.fromEntries(list.map((doc) => [doc.docType, doc])));
        if (list[0]) setSelected(list[0].docType);
      })
      .catch(() => {});
    return () => {
      active = false;
    };
  }, [id]);

  const doc = docs[selected];
  const label = t(`types.${selected}.label`);
  const html = useMemo(() => (doc ? withFrameSources(doc.html, directory) : ""), [doc, directory]);

  const generate = async (docType: LocalDocType) => {
    setGenerating(docType);
    setFailure(null);
    try {
      const fresh = await generateLocalDocument(id, docType);
      setDocs((current) => ({ ...current, [docType]: fresh }));
    } catch (err) {
      setFailure(String(err));
    } finally {
      setGenerating(null);
    }
  };

  const copy = async () => {
    if (!doc) return;
    try {
      await writeText(doc.markdown);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1600);
    } catch (err) {
      onError(String(err));
    }
  };

  const saveWord = async () => {
    setBusy("word");
    try {
      const saved = await saveLocalDocumentDocx(id, selected, `${baseName} - ${label}`);
      if (saved) onSaved(saved);
    } catch (err) {
      onError(String(err));
    } finally {
      setBusy(null);
    }
  };

  // The print dialog shows only `#clipy-print-root`, which stays mounted while
  // a document is shown: printing runs after this call returns.
  const savePdf = async () => {
    setBusy("pdf");
    try {
      await printLocalDocument();
    } catch (err) {
      onError(String(err));
    } finally {
      setBusy(null);
    }
  };

  const openLink = (event: MouseEvent<HTMLDivElement>) => {
    const anchor = (event.target as HTMLElement).closest("a");
    if (!anchor) return;
    // A link must never navigate the library window itself.
    event.preventDefault();
    const href = anchor.getAttribute("href") ?? "";
    if (/^https?:\/\//i.test(href)) void open(href).catch(() => {});
  };

  const isGenerating = generating === selected;

  return (
    <section className="mt-5 overflow-hidden rounded-2xl border border-subtle bg-surface">
      <div className="flex flex-wrap items-center justify-between gap-3 border-b border-subtle px-4 py-3">
        <div>
          <h3 className="text-[12px] font-semibold uppercase tracking-[0.08em] text-ink-muted">{t("title")}</h3>
          <p className="mt-0.5 text-[12.5px] text-ink-secondary">{t("subtitle")}</p>
        </div>
        <div className="flex flex-wrap gap-1.5" role="tablist" aria-label={t("title")}>
          {LOCAL_DOC_TYPES.map((docType) => (
            <button
              key={docType}
              type="button"
              role="tab"
              aria-selected={docType === selected}
              onClick={() => {
                setSelected(docType);
                setFailure(null);
              }}
              className={`flex items-center gap-1.5 rounded-full px-3 py-1.5 text-[12.5px] font-semibold transition-colors ${
                docType === selected ? "bg-ink-text text-surface" : "bg-row text-ink-secondary hover:bg-row-hover hover:text-ink-text"
              }`}
            >
              <Icon name={TYPE_ICON[docType]} size={14} />
              {t(`types.${docType}.label`)}
              {docs[docType] && docType !== selected && <span className="h-1.5 w-1.5 rounded-full bg-emerald-500" aria-hidden />}
            </button>
          ))}
        </div>
      </div>

      {doc && !isGenerating ? (
        <>
          <div className="flex flex-wrap items-center gap-2 border-b border-subtle px-4 py-2.5">
            <span className="mr-auto text-[12px] text-ink-muted">
              {t("generatedAt", { time: format.relativeTime(new Date(doc.generatedAtMs)) })}
            </span>
            <ToolbarButton icon={copied ? "check" : "copy"} onClick={() => void copy()}>
              {copied ? t("copied") : t("copy")}
            </ToolbarButton>
            <ToolbarButton icon="notes" onClick={() => void saveWord()} disabled={busy !== null}>
              {busy === "word" ? t("saving") : t("saveWord")}
            </ToolbarButton>
            <ToolbarButton icon="external" onClick={() => void savePdf()} disabled={busy !== null}>
              {t("savePdf")}
            </ToolbarButton>
            <ToolbarButton icon="sparkle" onClick={() => void generate(selected)} disabled={generating !== null}>
              {t("regenerate")}
            </ToolbarButton>
          </div>
          {failure && <Failure message={failure} />}
          <div
            className="local-doc max-h-[640px] overflow-y-auto px-6 py-5"
            onClick={openLink}
            dangerouslySetInnerHTML={{ __html: html }}
          />
        </>
      ) : (
        <div className="px-4 py-5">
          <p className="max-w-[640px] text-[13.5px] leading-relaxed text-ink-secondary">{t(`types.${selected}.description`)}</p>
          {failure && <Failure message={failure} />}
          <div className="mt-4 flex flex-wrap items-center gap-3">
            <button
              type="button"
              onClick={() => void generate(selected)}
              disabled={generating !== null}
              className="flex items-center gap-2 rounded-full bg-flash-500 px-4 py-2 text-[13px] font-semibold text-white shadow-sm hover:bg-flash-600 disabled:opacity-60"
            >
              {isGenerating ? (
                <span className="h-3.5 w-3.5 animate-spin rounded-full border-2 border-white/40 border-t-white" aria-hidden />
              ) : (
                <Icon name="sparkle" size={15} />
              )}
              {isGenerating ? t("generating", { label }) : t("generate", { label })}
            </button>
          </div>
          <p className="mt-3 max-w-[640px] text-[11.5px] leading-relaxed text-ink-muted">{t("disclosure", { device: deviceName })}</p>
        </div>
      )}

      {doc &&
        createPortal(<div id="clipy-print-root" className="local-doc" dangerouslySetInnerHTML={{ __html: html }} />, document.body)}
    </section>
  );
}

function Failure({ message }: { message: string }) {
  return (
    <div className="mx-4 mt-3 rounded-xl border border-status-warn-line bg-status-warn-soft px-4 py-2.5 text-[13px] leading-relaxed text-status-warn">
      {message}
    </div>
  );
}

function ToolbarButton({
  icon,
  onClick,
  disabled,
  children,
}: {
  icon: IconName;
  onClick: () => void;
  disabled?: boolean;
  children: ReactNode;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      disabled={disabled}
      className="flex items-center gap-1.5 rounded-full px-2.5 py-1 text-[12px] font-semibold text-ink-secondary hover:bg-row hover:text-ink-text disabled:opacity-50"
    >
      <Icon name={icon} size={14} />
      {children}
    </button>
  );
}
