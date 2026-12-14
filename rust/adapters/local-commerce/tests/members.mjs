// Compare both directions using the original account service and SQLite codec.
import { createCustomerAccounts } from "../../../../packages/commerce-runtime/dist/index.js";
import { CommerceService } from "../../../../packages/commerce/dist/index.js";
import { SqliteCommerceStore } from "../../../../adapters/local/dist/index.js";
import { createHmac } from "node:crypto";
import { mkdtempSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";

const [mode, path] = process.argv.slice(2);
const key = "synthetic-member-fixture-for-local-tests";
const file =
  path ?? join(mkdtempSync(join(tmpdir(), "member-test-")), "test.sqlite");
const email = "reader@example.invalid";
const user = "user";
const at = "2024-01-31T12:34:56.789Z";
const Clock = Date;
globalThis.Date = class extends Clock {
  static now() { return Clock.parse(at); }
  constructor(...args) {
    super(...(args.length ? args : [at]));
  }
};
const unexpected = () => {
  throw Error("Unexpected identity provider operation");
};
const provider = {
  provider: mode === "custom" ? "cognito" : "local",
  verifyConfiguration: unexpected,
  findByEmail: unexpected,
  current: unexpected,
  provisionVerifiedEmail: unexpected,
  setInitialPassword: unexpected,
  verifyPassword: unexpected,
  changePassword: unexpected,
};
const subject = {
  id: user,
  email: mode === "session" ? email : " Reader@Example.invalid ",
  accountScope: mode === "custom" ? "creator_operator" : "customer_account",
  emailVerified: mode !== "unverified",
};
if (mode === "session") {
  subject.roles = ["operator"];
  subject.scopes = ["other"];
  provider.verifyConfiguration = async () => {};
  provider.current = async () => ({
    userId: user,
    account: { subjectId: user, status: "active" },
    accountScope: "customer_account",
    provider: "local",
    email,
    emailVerified: true,
    standardSignInRequired: false,
    passwordSetupRequired: false,
  });
}
async function run(store, reference) {
  const service = new CommerceService({
    store,
    publicBaseUrl: "http://localhost",
    tokenKey: key,
  });
  let profile,
    interrupted = false;
  const accounts = createCustomerAccounts(
    {
      tenantId: "tenant",
      ...(mode === "custom"
        ? {
            brand: {
              legacyCustomerAccountConfig: {
                ownerId: "members",
                idPrefix: "reader-",
                idHashNamespace: "reader:",
              },
            },
          }
        : {}),
      identityProvider: provider,
      identity: {
        customerAccounts: provider,
        getAccount: async () => ({ subjectId: user, status: "active" }),
        getAuthorizationSubject: async () => subject,
      },
      getUserProfile: async () => profile,
      createUserProfileIfAbsent: async (row) => {
        if (interrupted) throw Error("interrupted");
        return (profile ??= row);
      },
      ordinaryCustomer: mode === "session" ? async () => true : unexpected,
    },
    { service, store },
  );
  if (mode !== "custom") {
    for (const id of mode === "duplicate"
      ? ["previous", "another"]
      : ["previous"]) {
      const c = await service.customerProfile(id);
      await store.transaction((tx) =>
        tx.put("customer", { ...c, verifiedEmails: [email] }),
      );
    }
  }
  const resolve = () => accounts.commerceSubjectForAuth({ id: user });
  if (mode === "pending") {
    interrupted = true;
    try {
      await resolve();
      throw Error("missing interruption");
    } catch (e) {
      if (e.message !== "interrupted") throw e;
    }
    interrupted = false;
  }
  if (["existing", "lost", "legacy", "malformed"].includes(mode)) {
    await resolve();
    if (mode !== "existing") profile = undefined;
    if (mode === "legacy" || mode === "malformed") {
      await store.transaction((tx) => {
        const row = tx.list("memberAccount")[0];
        if (mode === "legacy") delete row.customerAccountLifecycle;
        else row.customerAccountLifecycle.profileBirth.userId = "different";
        tx.put("memberAccount", row);
      });
    }
  }
  if (mode === "session") {
    const id = await resolve();
    const { token } = await service.issueAccountSession(id, user);
    return { profile, token, auth: await accounts.resolveAuth(token), id };
  }
  if (!reference) return { profile };
  let result;
  try {
    result = await resolve();
    await resolve();
  } catch (e) {
    if (!e.code) throw e;
    result = e.code;
  }
  return { profile, result, ...(await inspect(store)) };
}
function inspect(store) {
  return store.transaction((tx) => ({
    members: tx.list("memberAccount"),
    customers: tx.list("customer"),
  }));
}
const store = new SqliteCommerceStore("tenant", file, key);
if (mode === "verify-issued") {
  const token = readFileSync(0, "utf8");
  const [id, secret] = token.split(".");
  const signature = createHmac("sha256", key)
    .update(JSON.stringify(["tenant", "session", id]))
    .digest("base64url");
  if (secret !== signature) throw Error("unexpected session signature");
  const service = new CommerceService({
    store,
    publicBaseUrl: "http://localhost",
    tokenKey: key,
  });
  console.log(JSON.stringify(await service.accountSession(token)));
} else if (path) {
  console.log(JSON.stringify(await inspect(store)));
} else {
  const other = new SqliteCommerceStore("tenant", ":memory:", key);
  const initial = await run(store, false);
  const expected = await run(other, true);
  console.log(JSON.stringify({ file, initial, expected, subject }));
  other.close();
}
store.close();
