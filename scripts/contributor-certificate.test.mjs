// Tests for .github/scripts/contributor-certificate.mjs: who gets a
// certificate comment, what it says, and that nobody is commented twice.
import { test } from "node:test";
import assert from "node:assert/strict";
import {
  MARKER,
  RECENT_MERGE_MS,
  backfill,
  commentBody,
  firstMergedPulls,
  linkedInUrl,
  onMerge,
  shareOnXUrl,
} from "../.github/scripts/contributor-certificate.mjs";

const pull = (number, login, merged_at, extra = {}) => ({
  number,
  merged_at,
  author_association: "CONTRIBUTOR",
  user: { login, type: "User" },
  ...extra,
});

function fakeGitHub({ closed = [], byAuthor = {}, comments = {} } = {}) {
  const posted = [];
  return {
    posted,
    mergedPullsBy: async (login) => byAuthor[login] ?? [],
    closedPulls: async () => closed,
    commentsOn: async (n) => comments[n] ?? [],
    issueNumbersWithMarker: async () =>
      new Set(Object.entries(comments).filter(([, cs]) => cs.some((c) => c.body.includes(MARKER))).map(([n]) => Number(n))),
    comment: async (number, body) => posted.push({ number, body }),
  };
}

test("first merged pull request per person, leaving out bots, the team and unmerged ones", () => {
  const firsts = firstMergedPulls([
    pull(9, "ana", "2026-12-03T00:00:00Z"),
    pull(4, "Ana", "2026-12-01T00:00:00Z"),
    pull(5, "ben", "2026-12-01T00:00:00Z"),
    pull(3, "ben", "2026-12-01T00:00:00Z"),
    pull(2, "cy", null),
    pull(6, "dependabot[bot]", "2026-11-01T00:00:00Z", { user: { login: "dependabot[bot]", type: "Bot" } }),
    pull(7, "owner", "2026-11-01T00:00:00Z", { author_association: "OWNER" }),
    pull(8, "teammate", "2026-11-01T00:00:00Z", { author_association: "MEMBER" }),
  ]);
  assert.deepEqual(firsts.map((p) => [p.user.login, p.number]), [["ben", 3], ["Ana", 4]]);
});

test("the LinkedIn link names Clipy's company page and matches the certificate page", () => {
  const url = new URL(linkedInUrl("ana", pull(42, "ana", "2026-11-28T09:00:00Z")));
  assert.deepEqual(Object.fromEntries(url.searchParams), {
    startTask: "CERTIFICATION_NAME",
    name: "Clipy Open-Source Contributor",
    organizationId: "117115107",
    issueYear: "2026",
    issueMonth: "11",
    certUrl: "https://clipy.online/contributors/ana",
    certId: "CLIPY-OSS-42",
  });
});

test("comment text carries the marker and the LinkedIn link, with no em dashes", () => {
  for (const backfillMode of [false, true]) {
    const body = commentBody("ana", pull(42, "ana", "2026-11-28T09:00:00Z"), { backfill: backfillMode });
    assert.ok(body.startsWith(MARKER));
    assert.match(body, /\[Add the certificate to LinkedIn\]\(https:\/\/www\.linkedin\.com\/profile\/add\?/);
    assert.match(body, /\[View your certificate\]\(https:\/\/clipy\.online\/contributors\/ana\)/);
    assert.ok(!body.includes("—"));
    assert.match(body, /free year of Clipy Pro/);
  }
});

test("on merge: comments on a first merged pull request only, and only once", async () => {
  const first = pull(10, "ana", "2026-12-09T10:00:00Z");
  let gh = fakeGitHub();
  await onMerge(gh, first);
  assert.equal(gh.posted.length, 1);
  assert.equal(gh.posted[0].number, 10);

  gh = fakeGitHub({ byAuthor: { ana: [pull(4, "ana", "2026-12-01T00:00:00Z")] } });
  await onMerge(gh, first);
  assert.equal(gh.posted.length, 0, "not the first merged pull request");

  gh = fakeGitHub({ comments: { 10: [{ body: `${MARKER}\nalready here` }] } });
  await onMerge(gh, first);
  assert.equal(gh.posted.length, 0, "a re-run does not post again");

  gh = fakeGitHub();
  await onMerge(gh, pull(11, "owner", "2026-12-09T10:00:00Z", { author_association: "OWNER" }));
  assert.equal(gh.posted.length, 0, "the team gets no certificate comment");
});

test("on merge: a batch merge at the same second comments on the lower number", async () => {
  const gh = fakeGitHub({ byAuthor: { ana: [pull(12, "ana", "2026-12-09T10:00:00Z")] } });
  await onMerge(gh, pull(13, "ana", "2026-12-09T10:00:00Z"));
  assert.equal(gh.posted.length, 0);
});

test("backfill: dry run posts nothing; a real run skips people already commented", async () => {
  const closed = [
    pull(4, "ana", "2026-12-01T00:00:00Z"),
    pull(9, "ana", "2026-12-03T00:00:00Z"),
    pull(5, "ben", "2026-12-02T00:00:00Z"),
    pull(6, "cy", "2026-12-02T00:00:00Z"),
  ];
  const comments = { 5: [{ body: `${MARKER} done` }] };
  let gh = fakeGitHub({ closed, comments });
  await backfill(gh, { dryRun: true });
  assert.equal(gh.posted.length, 0);

  gh = fakeGitHub({ closed, comments });
  await backfill(gh, { dryRun: false, pause: 0 });
  assert.deepEqual(gh.posted.map((p) => p.number), [4, 6]);
  assert.match(gh.posted[0].body, /It was your first one merged into Clipy/);
});

test("backfill: skips a pull request a merge run commented on after the scan", async () => {
  const closed = [pull(4, "ana", "2026-12-01T00:00:00Z"), pull(6, "cy", "2026-12-02T00:00:00Z")];
  const gh = fakeGitHub({ closed });
  // The scan sees nothing, then a merge run posts on #6 before the catch-up reaches it.
  gh.issueNumbersWithMarker = async () => new Set();
  gh.commentsOn = async (n) => (n === 6 ? [{ body: `${MARKER} from the merge run` }] : []);
  await backfill(gh, { dryRun: false, pause: 0 });
  assert.deepEqual(gh.posted.map((p) => p.number), [4]);
});

test("Share on X link: prefilled post tagging Clipy and the certificate page", () => {
  const url = new URL(shareOnXUrl("ana"));
  assert.equal(url.origin + url.pathname, "https://x.com/intent/post");
  assert.match(url.searchParams.get("text"), /@clipyhq/);
  assert.equal(url.searchParams.get("url"), "https://clipy.online/contributors/ana");
  assert.match(commentBody("ana", pull(42, "ana", "2026-11-28T09:00:00Z")), /\[Share it on X\]\(https:\/\/x\.com\/intent\/post\?/);
});

test("backfill: leaves a pull request merged in the last hour to its merge run", async () => {
  const now = Date.parse("2026-12-09T12:00:00Z");
  const closed = [
    pull(4, "ana", "2026-12-01T00:00:00Z"),
    pull(7, "dee", new Date(now - RECENT_MERGE_MS / 2).toISOString()),
  ];
  const gh = fakeGitHub({ closed });
  await backfill(gh, { dryRun: false, pause: 0, now });
  assert.deepEqual(gh.posted.map((p) => p.number), [4]);
});
