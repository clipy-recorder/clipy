/**
 * "Report a problem": builds the report. What the page shows is what goes:
 * `sendProblemReport` gets the same string the page prints, and Rust passes
 * it on as it is (`src-tauri/src/problem_report.rs`).
 */
import { LOCAL_PROJECT_URL } from "./edition";

/** What this computer can say about the app. The log is already cleaned. */
export interface ReportFactsDto {
  /** "Clipy 1.1.124" */
  app: string;
  /** "macOS 15.2 (aarch64)" */
  system: string;
  log: string;
}

/** The items that can be switched off. */
export type ReportItem = "account" | "app" | "system" | "log";

/** The body of the request, item by item. Left out means not sent. */
export interface ProblemReport {
  message: string;
  /** Only without an account. */
  email?: string;
  app?: string;
  system?: string;
  log?: string;
}

/** Where to write by hand when a report does not go. */
export const SUPPORT_EMAIL = "support@clipy.online";

/** The server refuses more. */
export const MAX_MESSAGE_CHARS = 5000;

export function buildReport(input: {
  message: string;
  email: string;
  facts: ReportFactsDto | null;
  on: Record<ReportItem, boolean>;
  /** The report goes in under the signed-in account. */
  withAccount: boolean;
}): ProblemReport {
  const { facts, on } = input;
  const email = input.email.trim();
  return {
    message: input.message.trim(),
    ...(!input.withAccount && email ? { email } : {}),
    ...(on.app && facts?.app ? { app: facts.app } : {}),
    ...(on.system && facts?.system ? { system: facts.system } : {}),
    ...(on.log && facts?.log ? { log: facts.log } : {}),
  };
}

/** The request body: shown under "The exact report" and sent as this string. */
export function reportBody(report: ProblemReport): string {
  return JSON.stringify(report, null, 2);
}

/** The same items as plain text, for Copy. */
export function reportText(report: ProblemReport): string {
  return [
    report.message,
    [report.email, report.app, report.system].filter(Boolean).join("\n"),
    report.log && `Log (UTC)\n${report.log}`,
  ]
    .filter(Boolean)
    .join("\n\n");
}

export function looksLikeEmail(value: string): boolean {
  return /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(value.trim());
}

/**
 * The public repository's bug form with the version and the system filled in,
 * where they are switched on, and nothing else: the page is public. The names are the form's field ids
 * (`.github/ISSUE_TEMPLATE/bug_report.yml`).
 */
export function publicIssueUrl({ app, system }: Pick<ProblemReport, "app" | "system">): string {
  const query = new URLSearchParams({ template: "bug_report.yml" });
  if (system) query.set("os", system);
  if (app) query.set("commit", app);
  return `${LOCAL_PROJECT_URL}/issues/new?${query}`;
}
