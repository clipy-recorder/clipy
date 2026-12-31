// Posts the Clipy Open-Source Contributor certificate on a person's first
// merged pull request, with a one-tap Add to LinkedIn link. Run by
// .github/workflows/contributor-certificate.yml in two modes:
//
//   merge     a pull request was just merged: comment on it if it is the
//             author's first merged pull request.
//   backfill  run once by hand: comment on the first merged pull request of
//             everyone merged before the bot existed. DRY_RUN=true only lists.
//
// Every comment carries MARKER, so neither mode ever posts twice for a person.
// The certificate itself lives on clipy.online and reads GitHub directly
// (lib/openSource/contributors.ts in the monorepo). The values here (name,
// LinkedIn company id, credential id, URL) must match that file.

export const MARKER = "<!-- clipy-contributor-certificate -->";
export const CERTIFICATE_NAME = "Clipy Open-Source Contributor";
export const LINKEDIN_ORGANIZATION_ID = "117115107"; // linkedin.com/company/clipyonline
export const X_HANDLE = "clipyhq"; // x.com/clipyhq
const SITE = "https://clipy.online/contributors";
const TEAM = new Set(["OWNER", "MEMBER"]);

/** A merged pull request from a person outside the Clipy team. */
export function isContributorPull(pull) {
  return Boolean(
    pull?.merged_at &&
      pull.user &&
      pull.user.type !== "Bot" &&
      !pull.user.login.endsWith("[bot]") &&
      !TEAM.has(pull.author_association),
  );
}

const byMerge = (a, b) => a.merged_at.localeCompare(b.merged_at) || a.number - b.number;

/** Each contributor's first merged pull request, keyed by lower-case login. */
export function firstMergedPulls(pulls) {
  const first = new Map();
  for (const pull of pulls.filter(isContributorPull).sort(byMerge)) {
    const key = pull.user.login.toLowerCase();
    if (!first.has(key)) first.set(key, pull);
  }
  return [...first.values()];
}

export function linkedInUrl(login, firstPull) {
  const merged = new Date(firstPull.merged_at);
  const params = new URLSearchParams({
    startTask: "CERTIFICATION_NAME",
    name: CERTIFICATE_NAME,
    organizationId: LINKEDIN_ORGANIZATION_ID,
    issueYear: String(merged.getUTCFullYear()),
    issueMonth: String(merged.getUTCMonth() + 1),
    certUrl: `${SITE}/${login}`,
    certId: `CLIPY-OSS-${firstPull.number}`,
  });
  return `https://www.linkedin.com/profile/add?${params}`;
}

export function shareOnXUrl(login) {
  const params = new URLSearchParams({
    text: `I'm a Clipy Open-Source Contributor, with my first pull request merged into @${X_HANDLE}, the AI-native screen recorder.`,
    url: `${SITE}/${login}`,
  });
  return `https://x.com/intent/post?${params}`;
}

export function commentBody(login, firstPull, { backfill = false } = {}) {
  const opening = backfill
    ? `Thank you again for this pull request, @${login}. It was your first one merged into Clipy, and that makes you a **${CERTIFICATE_NAME}**.`
    : `Merged, thank you @${login}! That makes you a **${CERTIFICATE_NAME}**.`;
  const timing = backfill ? "" : " (a new one can take up to an hour to show)";
  return [
    MARKER,
    opening,
    "",
    `**[Add the certificate to LinkedIn](${linkedInUrl(login, firstPull)})** · [Share it on X](${shareOnXUrl(login)}) · [View your certificate](${SITE}/${login})`,
    "",
    `LinkedIn adds it under Licenses & certifications on your profile, issued by Clipy. Your certificate page counts every pull request of yours we merge${timing}.`,
    "",
    `As a thank you, sign in to Clipy on your certificate page to claim a free year of Clipy Pro and your own Clipy affiliate link.`,
    "",
    `Everyone who has shipped code to Clipy: ${SITE}`,
  ].join("\n");
}

// ---------------------------------------------------------------- GitHub I/O

function client(token, repo) {
  async function api(path, init = {}) {
    for (let attempt = 0; ; attempt++) {
      const res = await fetch(`https://api.github.com${path}`, {
        ...init,
        headers: {
          Accept: "application/vnd.github+json",
          Authorization: `Bearer ${token}`,
          "X-GitHub-Api-Version": "2022-11-28",
          ...(init.body ? { "Content-Type": "application/json" } : {}),
        },
      });
      // Secondary rate limits on bursts of comments: wait and retry.
      if ((res.status === 403 || res.status === 429) && attempt < 3) {
        const wait = Number(res.headers.get("retry-after") || 60);
        console.log(`GitHub asked us to slow down; waiting ${wait}s`);
        await new Promise((r) => setTimeout(r, wait * 1000));
        continue;
      }
      if (!res.ok) throw new Error(`${init.method || "GET"} ${path}: ${res.status} ${await res.text()}`);
      return res.json();
    }
  }
  async function all(path) {
    const items = [];
    for (let page = 1; page <= 200; page++) {
      const sep = path.includes("?") ? "&" : "?";
      const batch = await api(`${path}${sep}per_page=100&page=${page}`);
      items.push(...batch);
      if (batch.length < 100) break;
    }
    return items;
  }
  return {
    mergedPullsBy: async (login) => {
      const q = encodeURIComponent(`repo:${repo} is:pr is:merged author:${login}`);
      const found = await api(`/search/issues?q=${q}&per_page=100`);
      return found.items.map((i) => ({
        number: i.number,
        merged_at: i.pull_request?.merged_at,
        user: i.user,
        author_association: i.author_association,
      }));
    },
    closedPulls: () => all(`/repos/${repo}/pulls?state=closed&sort=created&direction=asc`),
    commentsOn: (number) => all(`/repos/${repo}/issues/${number}/comments`),
    issueNumbersWithMarker: async () => {
      const comments = await all(`/repos/${repo}/issues/comments?sort=created&direction=asc`);
      return new Set(
        comments.filter((c) => c.body?.includes(MARKER)).map((c) => Number(c.issue_url.split("/").pop())),
      );
    },
    comment: (number, body) =>
      api(`/repos/${repo}/issues/${number}/comments`, { method: "POST", body: JSON.stringify({ body }) }),
  };
}

export async function onMerge(gh, pull) {
  if (!isContributorPull(pull)) return console.log("Not a contributor pull request; nothing to do.");
  const login = pull.user.login;
  // Search can lag a fresh merge, so add this pull request in by hand.
  const others = (await gh.mergedPullsBy(login)).filter((p) => p.number !== pull.number && p.merged_at);
  const [first] = firstMergedPulls([...others, pull]);
  if (!first || first.number !== pull.number) {
    return console.log(`@${login} already has a certificate (first merged pull request #${first?.number}).`);
  }
  if ((await gh.commentsOn(pull.number)).some((c) => c.body?.includes(MARKER))) {
    return console.log("Certificate comment already posted.");
  }
  await gh.comment(pull.number, commentBody(login, pull));
  console.log(`Posted the certificate for @${login} on #${pull.number}.`);
}

// The catch-up leaves pull requests merged in the last hour to their own merge
// run. A merge run starts at once and times out after 30 minutes, so the two
// never handle the same pull request at the same time and cannot both post.
export const RECENT_MERGE_MS = 60 * 60 * 1000;

export async function backfill(gh, { dryRun, summary, pause = 3000, now = Date.now() }) {
  const firsts = firstMergedPulls(await gh.closedPulls()).filter(
    (p) => Date.parse(p.merged_at) <= now - RECENT_MERGE_MS,
  );
  const done = await gh.issueNumbersWithMarker();
  const todo = firsts.filter((p) => !done.has(p.number));
  const lines = [
    `## Contributor certificates${dryRun ? " (dry run, nothing posted)" : ""}`,
    "",
    `${firsts.length} contributors, ${firsts.length - todo.length} already have the comment, ${todo.length} to post.`,
    "",
  ];
  for (const pull of todo) {
    if (!dryRun) {
      // Belt and braces: skip it if a comment appeared since the scan above.
      if ((await gh.commentsOn(pull.number)).some((c) => c.body?.includes(MARKER))) continue;
      await gh.comment(pull.number, commentBody(pull.user.login, pull, { backfill: true }));
      await new Promise((r) => setTimeout(r, pause)); // stay well under GitHub's comment rate limit
    }
    lines.push(`- @${pull.user.login} on #${pull.number}`);
  }
  console.log(lines.join("\n"));
  if (summary) {
    const { appendFileSync } = await import("node:fs");
    appendFileSync(summary, lines.join("\n") + "\n");
  }
}

async function main() {
  const { GH_TOKEN, GITHUB_REPOSITORY, GITHUB_EVENT_NAME, GITHUB_EVENT_PATH, DRY_RUN, GITHUB_STEP_SUMMARY } =
    process.env;
  const gh = client(GH_TOKEN, GITHUB_REPOSITORY);
  if (GITHUB_EVENT_NAME === "workflow_dispatch") {
    await backfill(gh, { dryRun: DRY_RUN !== "false", summary: GITHUB_STEP_SUMMARY });
  } else {
    const { readFileSync } = await import("node:fs");
    const event = JSON.parse(readFileSync(GITHUB_EVENT_PATH, "utf8"));
    await onMerge(gh, event.pull_request);
  }
}

if (import.meta.url === `file://${process.argv[1]}`) {
  main().catch((error) => {
    console.error(error);
    process.exit(1);
  });
}
