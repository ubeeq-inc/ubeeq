import assert from "node:assert/strict";
import http from "node:http";
import { once } from "node:events";
import { execFile, execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { createHash } from "node:crypto";
import { dirname, join, resolve } from "node:path";
import { createRequire } from "node:module";
import { pathToFileURL } from "node:url";

const nodeRoot = resolve(process.env.CURRENT_ACCOUNT_NODE_ROOT ?? ".");
const { CognitoIdentityProviderClient } = createRequire(
  resolve(nodeRoot, "package.json"),
)("@aws-sdk/client-cognito-identity-provider");
const { CognitoIdentity } = await import(
  pathToFileURL(resolve(nodeRoot, "adapters/aws/dist/index.js")).href
);

const hash = (b) => createHash("sha256").update(b).digest("hex");
const rustManifest = resolve(
  process.env.CURRENT_ACCOUNT_RUST_MANIFEST ??
    "rust/adapters/aws-identity/Cargo.toml",
);
const pool = "us-east-2_fixture",
  subjectId = "actor";
const attribute = (Name, Value) => ({ Name, Value });
const user = (fields = {}) => ({
  Username: "actor",
  UserAttributes: [attribute("sub", "actor")],
  Enabled: true,
  UserStatus: "CONFIRMED",
  ...fields,
});
const get = (body = user(), extra = {}) => ({
  operation: "AdminGetUser",
  input: { UserPoolId: pool, Username: subjectId },
  body,
  ...extra,
});
const listing = (body, extra = {}) => ({
  operation: "ListUsers",
  input: { UserPoolId: pool, Filter: 'sub = "actor"', Limit: 60 },
  body,
  ...extra,
});
const groups = (body = { Groups: [] }, extra = {}) => ({
  operation: "AdminListGroupsForUser",
  input: { UserPoolId: pool, Username: "actor", Limit: 60 },
  body,
  ...extra,
});
const missing = {
  status: 400,
  body: {
    __type: "UserNotFoundException",
    message: "Synthetic absent account",
  },
};
const cases = [];
function add(id, steps = [get()], extra = {}) {
  const c = {
    id,
    operation: "account",
    subjectId,
    mode: "canonical_sub",
    steps,
    ...extra,
  };
  assert.ok(!cases.some((c) => c.id === id));
  cases.push(c);
  return c;
}
add("canonical-confirmed");
add("default-legacy-confirmed", [get()], { mode: undefined });
add(
  "legacy-provider-username-mismatch",
  [get(user({ Username: "provider" }))],
  { mode: "legacy_username" },
);
add("canonical-provider-username", [get(user({ Username: "provider" }))]);
for (const status of [
  "UNCONFIRMED",
  "CONFIRMED",
  "ARCHIVED",
  "COMPROMISED",
  "RESET_REQUIRED",
  "FORCE_CHANGE_PASSWORD",
  "EXTERNAL_PROVIDER",
  "UNKNOWN",
  "unsupported",
  null,
  7,
])
  for (const enabled of [true, false])
    add("account-status-" + cases.length, [
      get(user({ UserStatus: status, Enabled: enabled })),
    ]);
for (const enabled of [undefined, null, "true", 1, {}, []])
  add("enabled-presence-" + cases.length, [get(user({ Enabled: enabled }))]);
for (const attributes of [
  [],
  null,
  {},
  [attribute("sub", "actor"), attribute("sub", "actor")],
  [attribute("sub", "")],
  [attribute("sub", 7)],
])
  add(
    "legacy-invalid-attributes-" + cases.length,
    [get(user({ UserAttributes: attributes }))],
    { mode: "legacy_username" },
  );
for (const attributes of [
  [null, attribute("sub", "actor")],
  [attribute("sub", "actor"), null],
])
  for (const mode of ["legacy_username", "canonical_sub"])
    add(
      "null-attribute-" + cases.length,
      [get(user({ UserAttributes: attributes }))],
      { mode },
    );
for (const fields of [
  { Username: "" },
  { Username: null },
  { Username: 7 },
  { Username: {} },
  { UserCreateDate: 0, UserLastModifiedDate: 1.004 },
  { UserCreateDate: -0.0005, UserLastModifiedDate: 0.0005 },
])
  add("evidence-" + cases.length, [get(user(fields))]);
for (const seconds of [
  null,
  "0.001",
  " 1 ",
  "",
  {},
  [],
  1e100,
  8640000000000,
  -8640000000000,
  253402300800,
  -62167219200,
  { tag: 1, value: "2" },
  { tag: 1, value: "bad" },
  { tag: 1 },
  { tag: 1, value: null },
  { tag: 1, value: [1] },
  { tag: 1, value: "0x10" },
  { tag: 1, value: { toString: 7 } },
])
  add("timestamp-" + cases.length, [get(user({ UserCreateDate: seconds }))]);
for (const id of [
  "",
  "a".repeat(129),
  " a",
  "a b",
  "a\u0000b",
  "a\u007fb",
  "a\u00a0b",
  "a\ufeffb",
  "a\u2007b",
  "a".repeat(127) + "😀",
])
  add("invalid-subject-" + cases.length, [], { subjectId: id });
for (const id of ["a".repeat(128), "a\u0085b", 'a"b\\c', "😀"])
  add(
    "exact-subject-" + cases.length,
    [
      {
        ...get(
          user({
            Username: "provider",
            UserAttributes: [attribute("sub", id)],
          }),
        ),
        input: { UserPoolId: pool, Username: id },
      },
    ],
    { subjectId: id },
  );
add("invalid-mode", [], { mode: "invalid" });
for (const body of [false, null, 0, "value", []])
  add("legacy-top-level-document-" + cases.length, [get(body)], {
    mode: "legacy_username",
  });
add("canonical-top-level-document-lookup", [
  get(false),
  listing({ Users: [] }),
]);
add("absent-canonical-subject", [
  get(undefined, missing),
  listing({ Users: [] }),
]);
add("legacy-not-found", [get(undefined, missing)], { mode: "legacy_username" });
add("canonical-direct-conflict-then-inventory", [
  get(user({ UserAttributes: [attribute("sub", "different")] })),
  listing({
    Users: [{ Username: "provider", Attributes: [attribute("sub", "actor")] }],
  }),
  {
    ...get(user({ Username: "provider" })),
    input: { UserPoolId: pool, Username: "provider" },
  },
]);
add("canonical-omitted-direct-fields-then-inventory", [
  get({}),
  listing({
    Users: [{ Username: "provider", Attributes: [attribute("sub", "actor")] }],
  }),
  {
    ...get(user({ Username: "provider" })),
    input: { UserPoolId: pool, Username: "provider" },
  },
]);
add("canonical-ambiguous-inventory", [
  get(undefined, missing),
  listing({
    Users: [
      { Username: "first", Attributes: [attribute("sub", "actor")] },
      { Username: "second", Attributes: [attribute("sub", "actor")] },
    ],
  }),
]);
add("canonical-conflicting-inventory-sub", [
  get(undefined, missing),
  listing({
    Users: [{ Username: "provider", Attributes: [attribute("sub", "other")] }],
  }),
]);
add("canonical-reread-changed-sub", [
  get(undefined, missing),
  listing({
    Users: [{ Username: "provider", Attributes: [attribute("sub", "actor")] }],
  }),
  {
    ...get(
      user({
        Username: "provider",
        UserAttributes: [attribute("sub", "other")],
      }),
    ),
    input: { UserPoolId: pool, Username: "provider" },
  },
]);
add("canonical-reread-not-found", [
  get(undefined, missing),
  listing({
    Users: [{ Username: "provider", Attributes: [attribute("sub", "actor")] }],
  }),
  {
    ...get(undefined, missing),
    input: { UserPoolId: pool, Username: "provider" },
  },
]);
for (const value of [
  undefined,
  null,
  {},
  [{ Username: "provider", Attributes: [] }],
  [null],
])
  add("canonical-invalid-inventory-" + cases.length, [
    get(undefined, missing),
    listing({ Users: value }),
  ]);
add("canonical-repeat-token", [
  get(undefined, missing),
  listing({ Users: [], PaginationToken: "same" }),
  listing(
    { Users: [], PaginationToken: "same" },
    {
      input: {
        UserPoolId: pool,
        Filter: 'sub = "actor"',
        Limit: 60,
        PaginationToken: "same",
      },
    },
  ),
]);
add("canonical-more-than-twenty-pages", [
  get(undefined, missing),
  ...Array.from({ length: 23 }, (_, i) =>
    listing(
      {
        Users: [
          { Username: "provider", Attributes: [attribute("sub", "actor")] },
        ],
        ...(i < 22 ? { PaginationToken: "page-" + i } : {}),
      },
      {
        input: {
          UserPoolId: pool,
          Filter: 'sub = "actor"',
          Limit: 60,
          ...(i ? { PaginationToken: "page-" + (i - 1) } : {}),
        },
      },
    ),
  ),
  {
    ...get(user({ Username: "provider" })),
    input: { UserPoolId: pool, Username: "provider" },
  },
]);
for (const status of [
  "CONFIRMED",
  "FORCE_CHANGE_PASSWORD",
  "ARCHIVED",
  "RESET_REQUIRED",
])
  for (const enabled of [true, false])
    add("customer-setup-" + cases.length, [
      get(
        user({
          Username: "customer-provider",
          Enabled: enabled,
          UserStatus: status,
          UserAttributes: [
            attribute("sub", "actor"),
            attribute("custom:account_scope", "customer_account"),
            attribute("email_verified", "true"),
          ],
        }),
      ),
    ]);
add(
  "subject-current-groups",
  [
    get(),
    groups({
      Groups: [
        { GroupName: "Admins" },
        { GroupName: "Creators" },
        { GroupName: "Admins" },
      ],
    }),
  ],
  { operation: "subject" },
);
add(
  "subject-provider-username-for-groups",
  [
    get(user({ Username: "provider" })),
    groups(
      { Groups: [] },
      { input: { UserPoolId: pool, Username: "provider", Limit: 60 } },
    ),
  ],
  { operation: "subject" },
);
add(
  "subject-email-and-scope",
  [
    get(
      user({
        UserAttributes: [
          attribute("sub", "actor"),
          attribute("email", "synthetic@example.invalid"),
          attribute("email_verified", "true"),
          attribute("custom:account_scope", "creator_operator"),
        ],
      }),
    ),
    groups(),
  ],
  { operation: "subject" },
);
add(
  "subject-customer-scope-and-groups",
  [
    get(
      user({
        UserAttributes: [
          attribute("sub", "actor"),
          attribute("custom:account_scope", "customer_account"),
        ],
      }),
    ),
    groups({
      Groups: [{ GroupName: "customer_account" }, { GroupName: "Admins" }],
    }),
  ],
  { operation: "subject" },
);
for (const status of ["ARCHIVED", "UNCONFIRMED", "COMPROMISED"])
  add("inactive-subject-" + status, [get(user({ UserStatus: status }))], {
    operation: "subject",
  });
for (const attrs of [
  [attribute("sub", "actor"), attribute("custom:account_scope", "invalid")],
  [
    attribute("sub", "actor"),
    attribute("custom:account_scope", "creator_operator"),
    attribute("custom:account_scope", "creator_operator"),
  ],
  [attribute("sub", "actor"), { Name: "opaque" }],
  [attribute("sub", "actor"), { Value: "opaque" }],
])
  add(
    "invalid-authorization-attributes-" + cases.length,
    [get(user({ UserAttributes: attrs }))],
    { operation: "subject" },
  );
add(
  "duplicate-email-after-groups",
  [
    get(
      user({
        UserAttributes: [
          attribute("sub", "actor"),
          attribute("email", "one"),
          attribute("email", "two"),
        ],
      }),
    ),
    groups(),
  ],
  { operation: "subject" },
);
for (const body of [
  {},
  { Groups: null },
  { Groups: [] },
  [],
  false,
  { Groups: {} },
  { Groups: [null] },
  { Groups: [{}] },
  { Groups: [{ GroupName: "" }] },
  { Groups: [{ GroupName: 9 }] },
  { Groups: [], NextToken: "" },
  { Groups: [], NextToken: 9 },
  { Groups: [{ GroupName: "Admins", CreationDate: { bad: true } }] },
])
  add("groups-shape-" + cases.length, [get(), groups(body)], {
    operation: "subject",
  });
add(
  "group-pages-order-and-dedup",
  [
    get(),
    groups({ Groups: [{ GroupName: "one" }], NextToken: "next" }),
    groups(
      { Groups: [{ GroupName: "two" }, { GroupName: "one" }] },
      {
        input: {
          UserPoolId: pool,
          Username: "actor",
          Limit: 60,
          NextToken: "next",
        },
      },
    ),
  ],
  { operation: "subject" },
);
add(
  "group-pages-no-arbitrary-cap",
  [
    get(),
    ...Array.from({ length: 23 }, (_, i) =>
      groups(
        {
          Groups: [{ GroupName: "group-" + i }],
          ...(i < 22 ? { NextToken: "page-" + i } : {}),
        },
        {
          input: {
            UserPoolId: pool,
            Username: "actor",
            Limit: 60,
            ...(i ? { NextToken: "page-" + (i - 1) } : {}),
          },
        },
      ),
    ),
  ],
  { operation: "subject" },
);
add(
  "groups-repeated-token",
  [
    get(),
    groups({ Groups: [], NextToken: "same" }),
    groups(
      { Groups: [], NextToken: "same" },
      {
        input: {
          UserPoolId: pool,
          Username: "actor",
          Limit: 60,
          NextToken: "same",
        },
      },
    ),
  ],
  { operation: "subject" },
);
for (const code of [
  "UserNotFoundException",
  "NotAuthorizedException",
  "InternalErrorException",
])
  add(
    "groups-provider-error-" + code,
    [
      get(),
      groups({ __type: code, message: "Synthetic status" }, { status: 400 }),
    ],
    { operation: "subject" },
  );
add(
  "canonical-omitted-fields-with-retries",
  [get({}), listing({ Users: [] })],
  { attempts: 3 },
);
add("legacy-malformed-enabled-with-retries", [get(user({ Enabled: "true" }))], {
  mode: "legacy_username",
  attempts: 3,
});
add("invalid-timestamp-with-retries", [get(user({ UserCreateDate: [] }))], {
  attempts: 3,
});
add(
  "invalid-groups-with-retries",
  [get(), groups({ Groups: [{ GroupName: 9 }] })],
  { operation: "subject", attempts: 3 },
);
add("invalid-json-with-retries", [get(undefined, { raw: "{" })], {
  attempts: 3,
});
add(
  "empty-document-with-retries",
  [get(undefined, { raw: "" }), listing({ Users: [] })],
  { attempts: 3 },
);
add("account-provider-unavailable", [
  get(
    { __type: "NotAuthorizedException", message: "Synthetic denied" },
    { status: 400 },
  ),
]);
add(
  "account-transient-retry",
  [
    get(
      { __type: "InternalErrorException", message: "Synthetic transient" },
      { status: 500 },
    ),
    get(),
  ],
  { attempts: 2 },
);
add(
  "subject-throttling-retry",
  [
    get(),
    groups(
      { __type: "TooManyRequestsException", message: "Synthetic throttle" },
      { status: 400 },
    ),
    groups({ Groups: [{ GroupName: "current" }] }),
  ],
  { operation: "subject", attempts: 2 },
);

// Older consumers can still run their original account-only driver.
const passwords = process.argv.includes("--passwords");
const customers = passwords || process.argv.includes("--customers");
if (customers) {
  const configuration = {
    operation: "DescribeUserPool",
    input: { UserPoolId: pool },
    body: { UserPool: {
      SchemaAttributes: [{Name:"custom:account_scope",AttributeDataType:"String"}],
      LambdaConfig: {PreTokenGenerationConfig:{LambdaVersion:"V2_0",LambdaArn:"fixture"}},
    }},
  };
  const clients = (id, token, next) => ({
    operation:"ListUserPoolClients",
    input:{UserPoolId:pool,MaxResults:60,...(token?{NextToken:token}:{})},
    body:{UserPoolClients:[{ClientId:id}],...(next?{NextToken:next}:{})},
  });
  const describe = (id, writes) => ({
    operation:"DescribeUserPoolClient",
    input:{UserPoolId:pool,ClientId:id},
    body:{UserPoolClient:writes?{WriteAttributes:writes}:{}},
  });
  const first=[configuration,clients("client",null,"page"),describe("client",["email"])];
  const all=[...first,clients("other","page"),describe("other",["name"])];
  const customer=(name,steps,extra={})=>add("customer-"+name,steps,{operation:"customer",...extra});
  customer("missing-trigger",[{...configuration,body:{UserPool:{SchemaAttributes:configuration.body.UserPool.SchemaAttributes}}}]);
  customer("missing-write-proof",[...first,clients("other","page"),describe("other")]);
  customer("writable-scope",[...first,clients("other","page"),describe("other",["custom:account_scope"])]);
  customer("repeated-client",[...first,clients("client","page")]);
  customer("repeated-page",[...first,clients("other","page","page"),describe("other",[])]);
  customer("absent-client",[configuration,clients("other"),describe("other",["email"])]);
  customer("absent-user",[...all,get(null,missing),listing({Users:[]})]);
  const attrs=[attribute("sub","actor"),attribute("email","Reader@example.test"),attribute("email_verified","true"),attribute("custom:account_scope","customer_account")];
  customer("ambiguous-email",[...all,get(user({UserAttributes:[...attrs,attrs[1]]}))]);
  for(const [name,fields,roles] of [
    ["confirmed",{},[]],
    ["initial",{UserStatus:"FORCE_CHANGE_PASSWORD"},[]],
    ["disabled",{Enabled:false},[]],
    ["mfa",{UserMFASettingList:["SOFTWARE_TOKEN_MFA"]},[]],
    ["privileged",{},["Artists"]],
    ["legacy",{},[]],
    ["unverified",{UserAttributes:attrs.map(a=>a.Name==="email_verified"?attribute(a.Name,"false"):a)},[]],
  ]){
    const read=get(user({UserAttributes:attrs,...fields}));
    customer(name,[...all,read,read,read,...(fields.Enabled===false?[]:[groups({Groups:roles.map(GroupName=>({GroupName}))})])],
      name==="legacy"?{mode:"legacy_username"}:{});
  }
  if(passwords){
    const next="Synthetic password 2!", prior="Synthetic password 1!";
    const auth={operation:"InitiateAuth",input:{ClientId:"client",AuthFlow:"USER_PASSWORD_AUTH",AuthParameters:{USERNAME:"actor",PASSWORD:prior}},body:{AuthenticationResult:{AccessToken:"fixture"}}};
    const live={operation:"GetUser",input:{AccessToken:"fixture"},body:{Username:"actor",UserAttributes:attrs}};
    const setup={operation:"AdminSetUserPassword",input:{UserPoolId:pool,Username:"actor",Password:next,Permanent:true},body:{}};
    const change={operation:"ChangePassword",input:{AccessToken:"fixture",PreviousPassword:prior,ProposedPassword:next},body:{}};
    const fail=(step,code,status=400)=>({...step,status,body:{__type:code}});
    const write=(name,initial,steps,extra={})=>{
      const read=get(user({UserAttributes:attrs,UserStatus:initial?"FORCE_CHANGE_PASSWORD":"CONFIRMED"}));
      add("password-"+name,[...all,read,read,read,groups(),...steps],{operation:"password",initial,...extra});
    };
    write("setup",true,[setup]);
    write("invalid",true,[fail(setup,"InvalidPasswordException")]);
    write("uncertain",true,[fail(setup,"InternalErrorException",500)]);
    write("change",false,[auth,live,change]);
    write("wrong-password",false,[fail(auth,"NotAuthorizedException")]);
    write("mfa",false,[{...auth,body:{ChallengeName:"SMS_MFA"}}]);
    write("invalid-token",false,[auth],{invalidToken:true});
    write("wrong-sub",false,[auth,{...live,body:{...live.body,UserAttributes:[attribute("sub","other"),attrs[3]]}}]);
    write("rejected",false,[auth,live,fail(change,"InvalidPasswordException")]);
    write("uncertain-change",false,[auth,live,fail(change,"InternalErrorException",500)]);
  }
}

let index = -1,
  language,
  position = 0,
  failures = [];
const traces = { node: [], rust: [] };
const server = http.createServer(async (req, res) => {
  try {
    const chunks = [];
    for await (const b of req) chunks.push(b);
    const body = JSON.parse(Buffer.concat(chunks).toString());
    if (req.url === "/__control") {
      assert.equal(
        position,
        cases[index]?.steps.length ?? 0,
        "All prior original operations must finish",
      );
      index = body.index;
      language = body.language;
      position = 0;
      traces[language][index] = [];
      res.setHeader("connection", "close");
      res.end("{}");
      return;
    }
    assert.equal(req.method, "POST");
    assert.equal(req.url, "/");
    const step = cases[index].steps[position++];
    assert.ok(step, "Unexpected additional SDK request: " + cases[index].id);
    if (["InitiateAuth", "GetUser", "ChangePassword"].includes(step.operation)) {
      assert.equal(req.headers.authorization, undefined);
    } else assert.match(
      req.headers.authorization,
      /^AWS4-HMAC-SHA256 Credential=SYNTHETIC\/\d{8}\/us-east-2\/cognito-idp\/aws4_request,/,
    );
    assert.equal(
      req.headers["x-amz-target"],
      "AWSCognitoIdentityProviderService." + step.operation,
    );
    assert.equal(req.headers["content-type"], "application/x-amz-json-1.1");
    assert.deepEqual(body, step.input);
    traces[language][index].push({
      operation: step.operation,
      input: body,
      status: step.status ?? 200,
    });
    res.writeHead(step.status ?? 200, {
      "content-type": "application/x-amz-json-1.1",
    });
    res.end(step.raw ?? JSON.stringify(step.body));
  } catch (error) {
    failures.push(error.stack);
    res.writeHead(500);
    res.end(
      JSON.stringify({
        __type: "InternalErrorException",
        message: "Synthetic protocol mismatch",
      }),
    );
  }
});
server.listen(0, "127.0.0.1");
await once(server, "listening");
const endpoint = `http://127.0.0.1:${server.address().port}/`;
try {
  const expected = [];
  for (const [i, c] of cases.entries()) {
    await fetch(endpoint + "__control", {
      method: "POST",
      body: JSON.stringify({ index: i, language: "node" }),
    });
    const client = new CognitoIdentityProviderClient({
      endpoint,
      region: "us-east-2",
      credentials: { accessKeyId: "SYNTHETIC", secretAccessKey: "SYNTHETIC" },
      maxAttempts: c.attempts ?? 1,
      retryMode: "standard",
    });
    try {
      const identity = new CognitoIdentity(client, pool, "client", {
        subjectIdMode: c.mode,
        ...(c.operation==="password"?{verifier:{async verify(token){
          if(c.invalidToken||token!=="fixture") throw Error("invalid fixture token");
          return {sub:"actor",username:"actor","custom:account_scope":"customer_account",exp:Date.now()/1000+600,iat:Date.now()/1000};
        }}}:{}),
      });
      let value;
      if(c.operation==="password"){
        const acceptance={operationId:"operation",accept:async()=>{}};
        try {
          value=c.initial
            ?await identity.customerAccounts.setInitialPassword(c.subjectId,"Synthetic password 2!",acceptance)
            :await identity.customerAccounts.changePassword(c.subjectId,"Synthetic password 1!","Synthetic password 2!",acceptance);
          assert.ok(Number.isFinite(Date.parse(value.appliedAt)));
          delete value.appliedAt;
        } catch(error) {
          if(error.name!=="CustomerIdentityError") throw error;
          value={failure:error.code};
        }
      } else if(c.operation==="customer"){
        await identity.customerAccounts.verifyConfiguration();
        value=await identity.customerAccounts.current(c.subjectId);
      } else value = await identity[
        c.operation === "subject" ? "getAuthorizationSubject" : "getAccount"
      ](c.subjectId);
      expected.push({
        ok: true,
        value: value === undefined ? null : JSON.parse(JSON.stringify(value)),
      });
    } catch (e) {
      expected.push({ ok: false, error: { name: e.name, message: e.message } });
    } finally {
      client.destroy();
    }
    assert.deepEqual(failures, []);
    assert.equal(position, c.steps.length, c.id);
  }
  const actual = await new Promise((resolve, reject) => {
    const child = execFile(
      "cargo",
      [
        "+1.100.0",
        "run",
        "--locked",
        "--offline",
        "--quiet",
        "--manifest-path",
        rustManifest,
        "--bin",
        "current-account-parity",
      ],
      { encoding: "utf8", maxBuffer: 32 * 1024 * 1024, timeout: 600000 },
      (e, out, err) => {
        if (e) reject(Error(err + "\n" + e.message));
        else {
          try {
            resolve(JSON.parse(out));
          } catch (e) {
            reject(e);
          }
        }
      },
    );
    child.stdin.end(JSON.stringify({ endpoint, cases }));
  });
  assert.deepEqual(failures, []);
  assert.equal(position, cases.at(-1).steps.length);
  assert.equal(actual.length, cases.length);
  for (let i = 0; i < cases.length; i++) {
    assert.deepEqual(
      actual[i],
      expected[i],
      "Original Cognito account/subject result: " + cases[i].id,
    );
    assert.deepEqual(
      traces.rust[i],
      traces.node[i],
      "Exact original SDK request sequence: " + cases[i].id,
    );
  }
  const metadata = JSON.parse(
    execFileSync(
      "cargo",
      [
        "+1.100.0",
        "metadata",
        "--locked",
        "--offline",
        "--format-version",
        "1",
        "--manifest-path",
        rustManifest,
      ],
      { encoding: "utf8", maxBuffer: 32 * 1024 * 1024 },
    ),
  );
  const libraries = metadata.packages.filter(
    (p) => p.name === "ubeeq-aws-identity",
  );
  assert.equal(libraries.length, 1);
  const library = libraries[0];
  const sdk = metadata.packages.find(
    (p) => p.name === "aws-sdk-cognitoidentityprovider",
  );
  assert.equal(sdk.version, "1.153.0");
  const receipt = {
    schemaVersion: 1,
    scope: "actual-cognito-current-account-and-subject-sdk",
    cases: cases.length,
    ids: cases.map((c) => c.id),
    fixtureSha256: hash(JSON.stringify(cases)),
    execution: {
      manifest: rustManifest,
      manifestSha256: hash(readFileSync(rustManifest)),
      lockSha256: hash(readFileSync(join(dirname(rustManifest), "Cargo.lock"))),
      librarySource: library.source,
      libraryFiles: Object.fromEntries(
        ["Cargo.toml", "src/lib.rs", "src/native.rs", ...(customers?["src/customer.rs"]:[]), ...(passwords?["src/passwords.rs"]:[])].map((path) => [
          path,
          hash(readFileSync(join(dirname(library.manifest_path), path))),
        ]),
      ),
      sdkVersion: sdk.version,
    },
    nodeSourceSha256: Object.fromEntries(
      [
        "package-lock.json",
        "adapters/aws/src/index.ts",
        "adapters/aws/src/cognito-subject.ts",
        "adapters/aws/src/customer-identities.ts",
        "adapters/aws/src/client-port.ts",
      ].map((path) => [path, hash(readFileSync(resolve(nodeRoot, path)))]),
    ),
    toolSourceSha256: Object.fromEntries(
      [
        "package-lock.json",
        "adapters/aws/src/index.ts",
        "adapters/aws/src/cognito-subject.ts",
        "adapters/aws/scripts/verify-current-account-rust-parity.mjs",
        "rust/adapters/aws-identity/Cargo.toml",
        "rust/adapters/aws-identity/Cargo.lock",
        "rust/adapters/aws-identity/src/lib.rs",
        "rust/adapters/aws-identity/src/native.rs",
        ...(customers?["rust/adapters/aws-identity/src/customer.rs"]:[]),
        ...(passwords?["rust/adapters/aws-identity/src/passwords.rs"]:[]),
        "rust/adapters/aws-identity/src/bin/current-account-parity.rs",
      ].map((path) => [path, hash(readFileSync(path))]),
    ),
    ports:
      "actual Node/Rust Cognito SDKs, signed requests and retries; loopback synthetic provider responses only; no repository/current-principal or configured factory qualification",
    platform: process.platform,
    architecture: process.arch,
  };
  if (process.env.CURRENT_ACCOUNT_RECEIPT)
    writeFileSync(
      process.env.CURRENT_ACCOUNT_RECEIPT,
      JSON.stringify(receipt, null, 2) + "\n",
    );
  console.log(
    JSON.stringify({
      cases: cases.length,
      fixtureSha256: receipt.fixtureSha256,
    }),
  );
} finally {
  server.closeAllConnections();
  await new Promise((resolve) => server.close(resolve));
}
