import { useEffect, useId, useState } from "react";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { open } from "@tauri-apps/plugin-shell";
import { useTranslations } from "use-intl";
import {
  getAuthState,
  getProblemReportFacts,
  onAuthStateChanged,
  sendProblemReport,
  type DesktopUser,
} from "../../lib/bridge";
import { LOCAL_EDITION } from "../../lib/edition";
import {
  MAX_MESSAGE_CHARS,
  SUPPORT_EMAIL,
  buildReport,
  looksLikeEmail,
  publicIssueUrl,
  reportBody,
  reportText,
  type ReportFactsDto,
  type ReportItem,
} from "../../lib/problemReport";
import { deviceName } from "../../lib/platform";
import { Notice, SectionTitle, SettingRow, Switch } from "./ui";

/** What Rust answers when a report did not go; anything else is "failed". */
const SEND_ERRORS = ["sign_in", "busy", "offline", "unconfirmed", "failed"] as const;
type SendError = (typeof SEND_ERRORS)[number];

/** Kept while the window is open, so another tab or a failed send loses nothing. */
let draft: { message: string; email: string; on: Record<ReportItem, boolean> } | null = null;

// The log starts off: it goes only after a clear choice.
const DEFAULT_ON: Record<ReportItem, boolean> = { account: true, app: true, system: true, log: false };

const FIELD =
  "w-full rounded-xl border border-subtle bg-row px-3 py-2 text-[14px] text-ink-text placeholder:text-ink-muted focus:outline-none focus-visible:ring-2 focus-visible:ring-flash-500/50";
const SOLID = "rounded-full bg-flash-500 px-5 py-2 text-[14px] font-semibold text-white hover:bg-flash-600 disabled:opacity-50";
const PILL = "rounded-full border border-strong px-4 py-2 text-[13px] font-semibold text-ink-text hover:bg-row disabled:opacity-50";
const TEXT_BOX =
  "select-text overflow-auto whitespace-pre-wrap rounded-xl border border-subtle bg-row p-3 font-mono text-[11px] leading-[1.5] text-ink-text [overflow-wrap:anywhere] focus:outline-none focus-visible:ring-2 focus-visible:ring-flash-500/50";

/**
 * Settings → Report a problem (also in the tray menu). The person writes what
 * went wrong, sees every item that would go with it, switches off what they
 * want to keep, and sends. Clipy Local has no server to send to: it copies
 * the report, or opens the public repository's issue form.
 *
 * It asks for the account itself instead of taking it from the sheet, because
 * it is also shown when the popover cannot provide Settings (signed out, or
 * broken, which is when a report matters most).
 */
export function ReportTab() {
  const t = useTranslations("desktop.settings.report");
  const id = useId();
  const [message, setMessage] = useState(draft?.message ?? "");
  const [email, setEmail] = useState(draft?.email ?? "");
  const [on, setOn] = useState(draft?.on ?? DEFAULT_ON);
  const [user, setUser] = useState<DesktopUser | null>(null);
  const [facts, setFacts] = useState<ReportFactsDto | null>(null);
  const [error, setError] = useState<SendError | "email" | null>(null);
  const [sending, setSending] = useState(false);
  const [copied, setCopied] = useState(false);
  const [sentTo, setSentTo] = useState<{ confirmed: string | null; typed: string | null } | null>(null);

  useEffect(() => {
    draft = { message, email, on };
  }, [message, email, on]);

  // Read once, and again only when asked: what is on screen must not change
  // under the person who is reading it.
  const readFacts = () => {
    getProblemReportFacts()
      .then(setFacts)
      .catch(() => setFacts(null));
  };
  useEffect(readFacts, []);

  useEffect(() => {
    if (LOCAL_EDITION) return;
    let active = true;
    const show = (state: { user: DesktopUser | null }) => {
      if (active) setUser(state.user);
    };
    void getAuthState().then(show).catch(() => {});
    const off = onAuthStateChanged(show);
    return () => {
      active = false;
      void off.then((stop) => stop()).catch(() => {});
    };
  }, []);

  const withAccount = Boolean(user) && on.account;
  const report = buildReport({ message, email, facts, on, withAccount });
  const body = reportBody(report);
  const empty = report.message === "";

  const send = async () => {
    if (report.email && !looksLikeEmail(report.email)) {
      setError("email");
      return;
    }
    setError(null);
    setSending(true);
    try {
      const { acknowledgedTo } = await sendProblemReport(body, withAccount);
      // Without a confirmation, the account's address is still in the report.
      setSentTo({ confirmed: acknowledgedTo, typed: (withAccount ? user?.email : report.email) ?? null });
      setMessage("");
      setOn(DEFAULT_ON);
    } catch (err) {
      const code = err instanceof Error ? err.message : String(err);
      setError(SEND_ERRORS.find((known) => known === code) ?? "failed");
    } finally {
      setSending(false);
    }
  };

  const copy = () => {
    void writeText(reportText(report))
      .then(() => {
        setCopied(true);
        window.setTimeout(() => setCopied(false), 2000);
      })
      .catch(() => {});
  };
  const copyButton = (className: string) => (
    <button type="button" onClick={copy} disabled={empty} className={className}>
      {copied ? t("copied") : t("copy")}
    </button>
  );

  if (sentTo) {
    return (
      <div className="px-5 pt-6">
        <div role="status">
          <h2 className="text-[19px] font-bold text-ink-text">{t("sent.title")}</h2>
          <p className="mt-1 text-[14px] leading-snug text-ink-secondary">
            {sentTo.confirmed
              ? t("sent.confirmed", { email: sentTo.confirmed })
              : sentTo.typed
                ? t("sent.typed", { email: sentTo.typed })
                : t("sent.noAnswer")}
          </p>
        </div>
        <button type="button" onClick={() => setSentTo(null)} className={`mt-4 ${PILL}`}>
          {t("sent.again")}
        </button>
      </div>
    );
  }

  const item = (name: "app" | "system") => (
    <SettingRow
      title={t(`items.${name}`)}
      subtitle={facts?.[name] ?? t("items.unknown")}
      trailing={
        <Switch
          checked={on[name] && facts !== null}
          disabled={facts === null}
          onChange={(value) => setOn({ ...on, [name]: value })}
          label={t(`items.${name}`)}
        />
      }
    />
  );

  return (
    <>
      <div className="px-5 pt-4">
        <p className="text-[13px] leading-snug text-ink-secondary">{LOCAL_EDITION ? t("introLocal") : t("intro", { device: deviceName })}</p>
        <label htmlFor={`${id}-message`} className="mb-1.5 mt-4 block text-[15px] font-semibold text-ink-text">
          {t("message.label")}
        </label>
        <textarea
          id={`${id}-message`}
          value={message}
          onChange={(event) => setMessage(event.target.value)}
          maxLength={MAX_MESSAGE_CHARS}
          rows={5}
          placeholder={t("message.placeholder")}
          className={`${FIELD} resize-y leading-snug`}
        />
        {!LOCAL_EDITION && !withAccount && (
          <>
            <label htmlFor={`${id}-email`} className="mb-1.5 mt-3 block text-[15px] font-semibold text-ink-text">
              {t("email.label")}
            </label>
            <input
              id={`${id}-email`}
              type="email"
              value={email}
              onChange={(event) => setEmail(event.target.value)}
              maxLength={200}
              aria-describedby={`${id}-email-help`}
              aria-invalid={error === "email" || undefined}
              className={FIELD}
            />
            <p id={`${id}-email-help`} className="mt-1 text-[12px] text-ink-secondary">{t("email.hint")}</p>
          </>
        )}
      </div>

      <SectionTitle>{t(LOCAL_EDITION ? "items.titleLocal" : "items.title")}</SectionTitle>
      <p className="px-5 text-[13px] leading-snug text-ink-secondary">{t("items.intro")}</p>
      {user && (
        <SettingRow
          title={t("items.account")}
          subtitle={user.email}
          trailing={<Switch checked={on.account} onChange={(value) => setOn({ ...on, account: value })} label={t("items.account")} />}
        />
      )}
      {item("app")}
      {item("system")}
      <SettingRow
        title={t("log.title")}
        subtitle={t("log.subtitle")}
        trailing={
          <Switch
            checked={on.log && Boolean(facts?.log)}
            disabled={!facts?.log}
            onChange={(value) => setOn({ ...on, log: value })}
            label={t("log.title")}
          />
        }
      >
        <pre tabIndex={0} aria-label={t("log.title")} className={`h-44 ${TEXT_BOX}`}>{facts?.log || t("log.empty")}</pre>
        <button type="button" onClick={readFacts} className="mt-2 text-[12px] font-medium text-sheet-link hover:underline">
          {t("log.refresh")}
        </button>
      </SettingRow>

      <div className="px-5 pt-4">
        <details>
          <summary className="cursor-pointer text-[13px] font-semibold text-ink-text">{t("exact")}</summary>
          <pre tabIndex={0} aria-label={t("exact")} data-testid="exact-report" className={`mt-2 max-h-60 ${TEXT_BOX}`}>
            {LOCAL_EDITION ? reportText(report) : body}
          </pre>
        </details>

        {error && (
          <div className="mt-4">
            <Notice tone="error">{t(`errors.${error}`, { support: SUPPORT_EMAIL })}</Notice>
          </div>
        )}
        {LOCAL_EDITION ? (
          <>
            <div className="mt-5 flex flex-wrap items-center gap-3">
              {copyButton(SOLID)}
              <button type="button" onClick={() => void open(publicIssueUrl(report)).catch(() => {})} className={PILL}>
                {t("openIssue")}
              </button>
            </div>
            <p className="mt-2 text-[12px] leading-snug text-ink-secondary">{t("publicNote")}</p>
          </>
        ) : (
          <div className="mt-5 flex flex-wrap items-center gap-3">
            <button type="button" onClick={() => void send()} disabled={empty || sending} className={SOLID}>
              {sending ? t("sending") : t("send")}
            </button>
            {copyButton(PILL)}
          </div>
        )}
      </div>
    </>
  );
}
