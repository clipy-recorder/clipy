import { useEffect, useRef, useState } from "react";
import { useTranslations } from "use-intl";
import { actTaskClose, actTaskFill, actTaskSave, getActTaskForm, onActTaskForm, type ActTaskForm } from "../lib/bridge";
import { isImeComposing } from "../lib/hotkey";

function errorText(err: unknown): string {
  const text = err instanceof Error ? err.message : String(err);
  return text.replace(/^(Error:\s*)+/, "");
}

interface Text {
  field: string;
  text: string;
  /** Asked for each time, and not kept. */
  ask: boolean;
  /** It may never be kept. */
  secret: boolean;
}

/** What the form begins with. A text the run did not keep is asked for. */
export function textsOf(form: ActTaskForm): Text[] {
  if (form.kind === "fill") return form.fields.map((field) => ({ field, text: "", ask: true, secret: false }));
  return form.texts.map(({ field, text, secret }) => ({ field, text, ask: secret || !text, secret }));
}

/** What is saved for each text: null to ask for it each time. */
export function kept(texts: Text[]): Array<string | null> {
  return texts.map(({ ask, text }) => (ask || !text ? null : text));
}

/**
 * The window of a saved task (`act/saved.rs`): names one, or asks for the
 * texts that it is given anew each time.
 */
export default function ActTask() {
  const [form, setForm] = useState<ActTaskForm | null>(null);
  const [opened, setOpened] = useState(0);
  useEffect(() => {
    let disposed = false;
    let off: (() => void) | undefined;
    const show = (next: ActTaskForm | null) => {
      if (disposed || !next) return;
      setForm(next);
      setOpened((n) => n + 1);
    };
    void onActTaskForm(show).then(async (stop) => {
      if (disposed) return stop();
      off = stop;
      // The window can load after it was told.
      show(await getActTaskForm().catch(() => null));
    });
    return () => {
      disposed = true;
      off?.();
    };
  }, []);
  return form ? <Form key={opened} form={form} /> : null;
}

function Form({ form }: { form: ActTaskForm }) {
  const t = useTranslations("desktop.act.saved");
  const [name, setName] = useState(form.name);
  const [texts, setTexts] = useState(() => textsOf(form));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const first = useRef<HTMLInputElement | HTMLTextAreaElement | null>(null);
  const saving = form.kind === "save";
  useEffect(() => {
    first.current?.focus();
    first.current?.select();
  }, []);

  const change = (i: number, next: Partial<Text>) =>
    setTexts((all) => all.map((text, n) => (n === i ? { ...text, ...next } : text)));
  const ready = saving ? name.trim() !== "" && texts.every((x) => x.ask || x.text) : texts.every((x) => x.text);
  const submit = () => {
    if (!ready || busy) return;
    setBusy(true);
    setError(null);
    (saving ? actTaskSave(name, kept(texts)) : actTaskFill(texts.map((x) => x.text)))
      .catch((err) => setError(errorText(err)))
      .finally(() => setBusy(false));
  };

  return (
    <main className="h-full w-full bg-transparent p-2" onKeyDown={(event) => {
      if (event.key === "Escape" && !isImeComposing(event.nativeEvent)) void actTaskClose();
    }}>
      <form
        className="act-panel flex h-full flex-col gap-3 px-5 py-4"
        onSubmit={(event) => {
          event.preventDefault();
          submit();
        }}
      >
        <h1 className="truncate text-[15px] font-bold leading-5">{saving ? t("title") : form.name}</h1>
        <div className="flex min-h-0 flex-1 flex-col gap-3 overflow-auto">
          {saving && (
            <input ref={(element) => void (first.current = element)} type="text" maxLength={80} aria-label={t("name")} placeholder={t("name")} value={name} onChange={(event) => setName(event.target.value)} className="act-field" />
          )}
          {texts.map((text, i) => (
            <div key={i}>
              <label htmlFor={`text-${i}`} className="block truncate text-[12px] leading-5 text-white/70">{t("textFor", { field: text.field })}</label>
              <textarea
                id={`text-${i}`}
                ref={!saving && i === 0 ? (element) => void (first.current = element) : undefined}
                rows={1}
                maxLength={10000}
                disabled={saving && text.ask}
                placeholder={saving && text.ask ? t("asked") : t("textToType")}
                value={saving && text.ask ? "" : text.text}
                onChange={(event) => change(i, { text: event.target.value })}
                onKeyDown={(event) => {
                  // Shift adds a line.
                  if (event.key !== "Enter" || event.shiftKey || isImeComposing(event.nativeEvent)) return;
                  event.preventDefault();
                  submit();
                }}
                className="act-field resize-none"
              />
              {saving && (
                <span className="mt-1 flex items-center gap-2 text-[12px] leading-5 text-white/70">
                  <input
                    type="checkbox"
                    id={`ask-${i}`}
                    className="h-4 w-4 accent-flash-500"
                    checked={text.ask}
                    disabled={text.secret}
                    onChange={(event) => change(i, { ask: event.target.checked })}
                  />
                  <label htmlFor={`ask-${i}`}>{text.secret ? t("secret") : t("ask")}</label>
                </span>
              )}
            </div>
          ))}
        </div>
        {error ? (
          <p role="alert" className="text-[12px] leading-4 text-[#ffb199]">{error}</p>
        ) : (
          <p className="text-[11px] leading-4 text-white/60">{saving ? t("hint") : t("fillHint")}</p>
        )}
        <div className="flex justify-end gap-2">
          <button type="button" className="act-button" onClick={() => void actTaskClose()}>{t("cancel")}</button>
          <button type="submit" className="act-button" data-strong disabled={!ready || busy}>{saving ? t("save") : t("run")}</button>
        </div>
      </form>
    </main>
  );
}
