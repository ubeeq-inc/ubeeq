// Compare isolated copies of synthetic records. Keep addresses, tokens and
// delivery text inside the test process and its private subprocess pipes.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { fileURLToPath } from "node:url";
import { isDeepStrictEqual } from "node:util";
import {
  MailingListService,
  FreeOfferService,
  InMemoryMailingRepository,
  SessionPhotographyService,
  InMemoryPhotographyRepository,
  mailingInitial,
  photographyInitial,
  validateAudienceEmail,
  exportSubscribersToCsv,
} from "../packages/audience/dist/index.js";

const cases = [];
const add = (label, input, want) =>
  cases.push({
    label,
    input: structuredClone(input),
    want: structuredClone(want),
  });
const creator = "guest + one",
  origin = "https://app.example.test/other",
  ip = "192.0.2.23";
const now = 1_800_000_000_000,
  address = "client@example.test",
  hour = 3_600_000;
const hash = (s) => createHash("sha256").update(s).digest("hex");
const error = (e) => {
  if (!Number.isInteger(e.status))
    throw new Error("Unexpected reference failure");
  return [e.status, e.message];
};
const evaluate = async (fn) => {
  try {
    return await fn();
  } catch (e) {
    return { error: error(e) };
  }
};
add("defaults", { op: "defaults" }, [mailingInitial(), photographyInitial()]);
for (const input of [
  null,
  true,
  17,
  {},
  [],
  address,
  " name@a.b ",
  "\uFEFFÜ@A.B\u00a0",
  "a@.test",
  "a@b..",
  "a@c.d.",
  "a.b@.c.d",
  "@b.c",
  "a@@b.c",
  "a @b.c",
  "a@b.c d",
  "ü\u0085@a.b",
  "a".repeat(250) + "@b.c",
  "a".repeat(251) + "@b.c",
  "😀".repeat(125) + "@a.b",
  "😀".repeat(126) + "@a.b",
]) {
  add(
    "email",
    { op: "email", input },
    await evaluate(() => validateAudienceEmail(input)),
  );
}

const profile = {
  ...mailingInitial(),
  enabled: true,
  revision: 1,
  senderName: "A & B",
  offers: [
    {
      id: "one",
      enabled: true,
      title: "Winter",
      description: "Prints",
      assetIds: ["a"],
      assetWorkIds: { a: "work" },
    },
  ],
};
const disabled = { ...profile, enabled: false };
const revoked = {
  ...profile,
  offers: [{ ...profile.offers[0], enabled: false }],
};
const id = hash(address),
  rateId = hash(ip) + "." + Math.floor(now / hour);
const signup = {
  email: " Client@EXAMPLE.TEST ",
  consent: true,
  offerId: "one",
};
async function mailing(label, op, changes = {}) {
  const test = {
    op,
    creator,
    origin,
    ip,
    now,
    profile,
    input: signup,
    id,
    ...changes,
  };
  const repo = new InMemoryMailingRepository();
  let notice = null;
  const service = new MailingListService(
    repo,
    async (...params) => {
      notice = params;
      if (test.fail) throw new Error("simulated mail rejection");
    },
    test.origin,
    () => test.now,
  );
  for (const [kind, row] of [
    ["profile", test.profile],
    ["subscriber", test.previous],
    ["rate", test.rate],
    ["grant", test.grant],
  ]) {
    if (row) await repo.save(creator, kind, row, 0);
  }
  const response = await evaluate(async () => {
    switch (op) {
      case "subscribe":
        return { reply: await service.subscribe(creator, test.input, ip) };
      case "confirm":
        return { reply: await service.confirm(creator, test.id, test.secret) };
      case "unsubscribe":
        return {
          reply: await service.unsubscribe(creator, test.id, test.secret),
        };
      case "grant":
        return service.grant(creator, test.id, test.secret);
      case "offer":
        return new FreeOfferService(repo, () => test.now).verifyGrantDownload(
          creator,
          test.id,
          test.secret,
        );
      default:
        throw new Error("unknown operation");
    }
  });
  if (op === "subscribe") {
    const rate = await repo.get(creator, "rate", rateId);
    if (rate?.revision !== test.rate?.revision) response.rate = rate;
  }
  if (response.reply || (test.fail && op === "subscribe")) {
    response.record = await repo.get(creator, "subscriber", id);
    if (op === "confirm")
      response.grant = (await repo.list(creator, "grant")).items[0] ?? null;
    if (op !== "unsubscribe") response.notice = notice;
  }
  add(label, test, response);
  return response;
}

const original = await mailing("subscribe with offer", "subscribe");
const secret = original.notice[2].split("#")[1].split("\n")[0];
const pending = original.record;
const confirmed = await mailing("welcome", "confirm", {
  previous: pending,
  secret,
});
const unsubscribe = confirmed.record.unsubscribeToken;
const day = 24 * hour,
  late = now - day;
const rate = { id: rateId, revision: 2, count: 20 };
for (const [label, change] of Object.entries({
  disabled: { profile: disabled },
  consent: { input: { ...signup, consent: "yes" } },
  invalid: { input: { ...signup, email: 1 } },
  "disabled offer": { profile: revoked },
  "without offer": { input: { ...signup, offerId: null } },
  "existing active": {
    previous: {
      ...confirmed.record,
      lastRequestedAt: late,
      requestTimes: [late],
    },
  },
  "IP limited": { rate },
  "last per IP": { rate: { ...rate, count: 19 } },
  "per-email limited": { previous: pending },
  minute: { previous: { ...pending, lastRequestedAt: now - 60_000 } },
  "hourly limit": {
    previous: {
      ...pending,
      lastRequestedAt: now - 90_000,
      requestTimes: Array(5).fill(now - 90_000),
    },
  },
  "hour boundary": {
    previous: {
      ...pending,
      lastRequestedAt: now - hour,
      requestTimes: Array(5).fill(now - hour),
    },
  },
  "failed delivery": { fail: true },
}))
  await mailing(label, "subscribe", change);
for (const [label, change] of Object.entries({
  missing: { previous: null },
  disabled: { profile: disabled },
  expired: { now: now + day },
  "before expiry": { now: now + day - 1 },
  wrong: { secret: "invalid" },
  replay: { previous: confirmed.record },
  "offer removed": { profile: revoked },
  "settings changed": { profile: { ...profile, title: "Changed title" } },
  "no pending offer": {
    previous: {
      ...pending,
      pending: { ...pending.pending, offerId: undefined },
    },
  },
  "failed welcome": { fail: true },
  "reuse cancellation link": {
    previous: { ...pending, unsubscribeToken: unsubscribe },
  },
}))
  await mailing(label, "confirm", { previous: pending, secret, ...change });
for (const [label, change] of Object.entries({
  valid: {},
  missing: { previous: null },
  wrong: { secret: "wrong" },
  "disabled list": { profile: disabled },
  "pending cleared": {
    previous: { ...confirmed.record, pending: pending.pending },
  },
}))
  await mailing(label, "unsubscribe", {
    previous: confirmed.record,
    secret: unsubscribe,
    ...change,
  });
for (const op of ["grant", "offer"]) {
  for (const [label, change] of Object.entries({
    valid: {},
    missing: { grant: null },
    wrong: { secret: "wrong" },
    "disabled offer": { profile: revoked },
    "disabled list": { profile: disabled },
    expired: { now: confirmed.grant.expiresAt },
    "before expiry": { now: confirmed.grant.expiresAt - 1 },
  }))
    await mailing(label, op, {
      grant: confirmed.grant,
      id: confirmed.grant.id,
      secret: confirmed.reply.token,
      ...change,
    });
}
const rows = [
  pending,
  confirmed.record,
  { ...confirmed.record, status: "unsubscribed" },
  ...[
    "=1",
    "+name",
    "@text",
    "-1",
    " \t=1",
    'Quoted "notice"\nNext line',
    "\uFEFF@formula",
  ].map((consentText) => ({ ...confirmed.record, consentText })),
];
add(
  "active only, quoted and formula protected",
  { op: "csv", input: rows },
  exportSubscribersToCsv(rows),
);

const slot = {
  id: "s",
  packageId: "pkg",
  startsAt: new Date(now + hour).toISOString(),
  endsAt: new Date(now + 2 * hour).toISOString(),
  location: "Room",
};
const gallery = {
  id: "winter",
  title: "Winter",
  emails: [address],
  assetIds: ["a"],
  assetWorkIds: { a: "work" },
  downloads: false,
  active: true,
};
const studio = {
  ...photographyInitial(),
  enabled: true,
  revision: 5,
  galleries: [gallery],
  slots: [slot],
};
async function photo(label, op, state, changes = {}) {
  const test = {
    op,
    state,
    input: address,
    id: "winter",
    ip,
    scope: "winter",
    now,
    ...changes,
  };
  const repo = new InMemoryPhotographyRepository();
  await repo.save(creator, state, 0);
  let notice = null;
  const service = new SessionPhotographyService(
    repo,
    async (...args) => {
      if (test.fail) throw new Error("simulated delivery failure");
      notice = args;
    },
    () => test.now,
  );
  const expected = await evaluate(async () => {
    switch (op) {
      case "request":
        return {
          reply: await service.requestCode(creator, test.input, test.scope, ip),
        };
      case "verify":
        return {
          reply: await service.verifyCode(creator, test.id, test.secret),
        };
      case "gallery":
        return service.gallery(creator, test.id, test.secret);
      case "session":
        return service.session(state, test.secret, test.scope);
      case "book":
        return { reply: await service.book(creator, test.secret, test.input) };
      case "logout":
        await service.logout(creator, test.secret);
        return { reply: null };
      default:
        throw new Error("unknown operation");
    }
  });
  const saved = await repo.get(creator);
  if (saved.revision !== state.revision) {
    expected.state = saved;
    if (op !== "verify" && !expected.error) expected.notice = notice;
  }
  add(label, test, expected);
  return expected;
}
const recent = { emailHash: hash(address), ipHash: hash(ip), at: now - 60_000 };
for (const [label, changes] of Object.entries({
  booking: { scope: "booking" },
  gallery: {},
  list: { scope: "client-list" },
  other: { input: "none@example.test" },
  missing: { scope: "summer" },
  invalid: { input: 42 },
  failure: { fail: true },
}))
  await photo(label, "request", studio, changes);
for (const [label, changes] of Object.entries({
  disabled: { enabled: false },
  inactive: { galleries: [{ ...gallery, active: false }] },
  expired: {
    galleries: [{ ...gallery, expiresAt: new Date(now).toISOString() }],
  },
  cooldown: { requests: [{ ...recent, at: now - 59999 }] },
  minute: { requests: [recent] },
  hour: { requests: Array(5).fill({ ...recent, at: now - hour }) },
  limited: { requests: Array(5).fill(recent) },
  ip: { requests: Array(20).fill({ ...recent, emailHash: "other" }) },
}))
  await photo(label, "request", { ...studio, ...changes });
for (const scope of ["winter", "client-list", "booking"]) {
  const challenge = await photo(scope + " challenge", "request", studio, {
    scope,
  });
  const original = challenge.state,
    id = challenge.reply.challengeId;
  const code = challenge.notice[2].match(/\b\d{6}\b/)[0];
  const options = { secret: code, id };
  const verified = await photo(
    scope + " successful code",
    "verify",
    original,
    options,
  );
  const state = verified.state,
    secret = verified.reply.token;
  for (const [label, change] of Object.entries({
    incorrect: { secret: "invalid" },
    missing: { id: "other" },
    expired: { now: now + 600_000 },
    last: { now: now + 599_999 },
  }))
    await photo(scope + " " + label, "verify", original, {
      ...options,
      ...change,
    });
  for (const [label, change] of Object.entries({
    revoked: { galleries: [] },
    disabled: { enabled: false },
    exhausted: { challenges: [{ ...original.challenges[0], attempts: 5 }] },
    ineligible: {
      challenges: [{ ...original.challenges[0], eligible: false }],
    },
  }))
    await photo(
      scope + " " + label,
      "verify",
      { ...original, ...change },
      options,
    );
  await photo(scope + " replay", "verify", state, options);
  await photo(scope + " current", "session", state, { scope, secret });
  await photo(scope + " expired", "session", state, {
    scope,
    secret,
    now: now + hour,
  });
  await photo(scope + " logout", "logout", state, { secret });
  await photo(scope + " unknown logout", "logout", state, {
    secret: "unknown",
  });
  await photo(scope + " private", "gallery", state, { secret });
  await photo(
    scope + " disallowed",
    "gallery",
    { ...state, galleries: [{ ...gallery, emails: [] }] },
    { secret },
  );
  await photo(
    scope + " inactive",
    "gallery",
    { ...state, galleries: [{ ...gallery, active: false }] },
    { secret },
  );
  await photo(
    scope + " expiry",
    "gallery",
    {
      ...state,
      galleries: [{ ...gallery, expiresAt: new Date(now).toISOString() }],
    },
    { secret },
  );
  const input = {
    slotId: "s",
    name: "  Guest ",
    notes: "Note",
    email: "spoof@example.test",
  };
  const booking = await photo(scope + " booking", "book", state, {
    secret,
    input,
  });
  if (scope !== "booking") continue;
  const entry = booking.reply;
  for (const [label, edits] of Object.entries({
    duplicate: { bookings: [entry] },
    cancelled: { bookings: [{ ...entry, status: "cancelled" }] },
    past: { slots: [{ ...slot, startsAt: new Date(now).toISOString() }] },
    limit: { bookings: Array(10).fill({ ...entry, slotId: "other" }) },
    capacity: { bookings: Array(500).fill({ ...entry, status: "cancelled" }) },
  }))
    await photo(label, "book", { ...state, ...edits }, { secret, input });
  for (const [label, edits] of Object.entries({
    missing: { slotId: "unknown" },
    name: { name: "  " },
    unicode: { name: "😀".repeat(101) },
    notes: { notes: null },
    length: { notes: "a".repeat(2001) },
    empty: { notes: undefined },
  }))
    await photo(label, "book", state, {
      secret,
      input: { ...input, ...edits },
    });
}

// Verify generated values before replacing just the nondeterministic parts.
function normalized(test, result) {
  const row = JSON.parse(JSON.stringify(result));
  if (!row?.notice && !row?.reply && !row?.error) return row;
  const key = (s) => assert(/^[a-zA-Z0-9_-]{43}$/.test(s));
  const uuid = (s) =>
    assert(
      /^[a-f0-9]{8}-[a-f0-9]{4}-4[a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}$/.test(
        s,
      ),
    );
  if (test.op === "subscribe" && row.notice) {
    const url = new URL(row.notice[2].split("\n")[2]);
    const secret = url.hash.slice(1);
    key(secret);
    assert(row.record.pending.hash === hash(secret));
    row.notice[2] = row.notice[2].replace(secret, "<secret>");
    row.record.pending.hash = "<digest>";
  }
  if (test.op === "confirm" && row.reply) {
    const reply = row.reply,
      token = row.record.unsubscribeToken;
    key(token);
    if (test.previous.unsubscribeToken)
      assert(token === test.previous.unsubscribeToken);
    assert(reply.unsubscribeUrl.endsWith("#" + token));
    assert(row.notice[2].endsWith(reply.unsubscribeUrl));
    row.record.unsubscribeToken = "<secret>";
    reply.unsubscribeUrl = reply.unsubscribeUrl.replace(token, "<secret>");
    row.notice[2] = row.notice[2].replace(token, "<secret>");
    if (row.grant) {
      key(reply.token);
      uuid(reply.grantId);
      assert(
        row.grant.id === reply.grantId && row.grant.hash === hash(reply.token),
      );
      assert(
        row.notice[2].includes(
          "/download/" + reply.grantId + "#" + reply.token,
        ),
      );
      row.notice[2] = row.notice[2]
        .replace(reply.token, "<secret>")
        .replace(reply.grantId, "<grant>");
      row.grant.id = reply.grantId = "<grant>";
      row.grant.hash = "<digest>";
      reply.token = "<secret>";
    }
  }
  if (test.op === "request" && row.reply) {
    const challenge = row.state.challenges.at(-1);
    uuid(challenge.id);
    assert(
      challenge.id === row.reply.challengeId &&
        /^[0-9a-f]{64}$/.test(challenge.digest),
    );
    assert(challenge.eligible === !!row.notice);
    if (row.notice) {
      const code = row.notice[2].match(/\b[1-9]\d{5}\b/)[0];
      assert(challenge.digest === hash(challenge.id + code));
      row.notice[2] = row.notice[2].replace(code, "<code>");
    }
    row.reply.challengeId = challenge.id = "<id>";
    challenge.digest = "<digest>";
  }
  if (test.op === "verify" && row.reply) {
    const session = row.state.sessions.at(-1);
    key(row.reply.token);
    assert(session.digest === hash(row.reply.token));
    session.digest = "<digest>";
    row.reply.token = "<secret>";
  }
  if (test.op === "book" && row.reply) {
    uuid(row.reply.id);
    assert(row.reply.id === row.state.bookings.at(-1).id);
    row.state.bookings.at(-1).id = row.reply.id = "<booking>";
  }
  return row;
}

const root = fileURLToPath(new URL("../", import.meta.url));
const build = spawnSync(
  "cargo",
  [
    "test",
    "--manifest-path",
    "rust/packages/audience/Cargo.toml",
    "--locked",
    "--offline",
    "--test",
    "retained",
    "--no-run",
    "--message-format=json",
  ],
  { cwd: root, encoding: "utf8", maxBuffer: 16 * 1024 * 1024 },
);
assert.equal(build.status, 0, build.stderr);
const exe = build.stdout
  .trim()
  .split("\n")
  .map((line) => JSON.parse(line))
  .find((row) => row.target?.name === "retained" && row.executable)?.executable;
assert(exe);
const compared = spawnSync(
  exe,
  ["compare_synthetic_cases", "--ignored", "--exact", "--nocapture"],
  {
    cwd: root,
    encoding: "utf8",
    maxBuffer: 16 * 1024 * 1024,
    input: JSON.stringify(cases.map((c) => c.input)),
  },
);
assert.equal(compared.status, 0, "Rust synthetic audience comparison failed");
const prefix = "AUDIENCE_RESULTS ";
const line = compared.stdout.split("\n").find((s) => s.startsWith(prefix));
assert(line);
const results = JSON.parse(line.slice(prefix.length));
assert.equal(results.length, cases.length);
const mismatches = [];
for (const [index, { label, input, want }] of cases.entries()) {
  const name = input.op + " " + label + " [" + index + "]";
  try {
    if (
      !isDeepStrictEqual(
        normalized(input, want),
        normalized(input, results[index]),
      )
    )
      mismatches.push(name);
  } catch {
    mismatches.push(name + " (generated values)");
  }
}
assert(!mismatches.length, "Mismatched cases: " + mismatches.join(", "));
console.log(
  "Verified",
  cases.length,
  "local audience comparisons across",
  new Set(cases.map((c) => c.input.op)).size,
  "operations.",
);
