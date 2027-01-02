# Discord integration

This adapter implements the bot side of the commerce role worker. OAuth,
guild setup and the schedule trigger are separate host responsibilities.

Use a blocking task on a multithreaded Tokio runtime with time and I/O enabled.
Obtain the repository and locks together from the same deployment using
`Store::storage_repository` with the AWS commerce `management` feature.
Pass the locks, runtime handle, bot user ID and secret bot token to
`Bot::new`. Keep the token out of job records, logs and client responses.

Call `ubeeq_commerce::discord::schedule` in a transaction with a UTC timestamp
and a positive batch size. Drain additional batches if the limit was reached.
Call `ubeeq_commerce::discord::tick` with the paired repository, bot, worker
ID and a fresh UTC clock for each job. The worker stores retry times and
returns an outcome. A storage error may leave a lease outstanding. Allow the
lease to expire before recovery.

Each comparison reads current membership. The bot checks its permissions,
role ordering and lock ownership before adding or removing a role. A missing
member needs to join the server. A failed write can have an unknown outcome,
so subsequent attempts inspect membership again. Changes to grants during a
write trigger a fresh comparison when necessary.

The transport tests use a loopback HTTP server with synthetic responses.
The local commerce adapter tests compare records and lock identifiers with
the existing JavaScript implementation. The DynamoDB Local fixture checks
that both implementations contend for the same lock.

## Account linking and creator setup

Use the async `oauth::Client` with the deployment's Discord client ID,
client secret, HTTPS callback URL, bot user ID and bot token. Its callback
exchanges a code once, reads the current Discord user and returns an identity
to the host. Never serialize that identity or send its access token to a
browser. The client pages through guilds, checks management rights and bot
hierarchy, and confirms that an invitation belongs to the chosen guild.

The host supplies the authenticated session and a private credential vault.
See [commerce](../../packages/commerce) for transaction ordering.

## Inspecting an incoming webhook

Use `webhook::Incoming::parse` on an explicitly supplied channel webhook.
It accepts only the HTTPS Discord origin and the standard or v10 webhook
path. Keep `secret_url()` in encrypted storage. Never send the saved URL
back to the browser. A label change should retain the credential unless
the caller explicitly replaces it.

`webhook::Inspector::inspect` reads the
[webhook](https://docs.discord.com/developers/resources/webhook#get-webhook-with-token)
without a bot header. The returned identity contains the matching webhook
ID, channel ID, optional guild ID, display name and avatar. When a bot is
available, `Inspector::channel` reads the
[channel](https://docs.discord.com/developers/resources/channel#get-channel)
separately and checks the channel and known guild. The result includes the
channel type, tag requirement and available tag names and IDs. The host
chooses supported types and governs access to the destination.

Both requests have a ten-second timeout, a 64 KiB response limit, no
redirects and no automatic retry. Errors omit URLs and bodies. Respect
the retry delay on a rate limit. Recheck the caller's current authority
and the stored connection revision before committing any change.
Inspection neither sends a message nor establishes permission to send.

## Bot identity and server inventory

Use `server::Directory::verify` on a bot token after checking the actor's
authority. It reads the [bot user](https://docs.discord.com/developers/resources/user#get-current-user)
and [application](https://docs.discord.com/developers/resources/application#get-current-application)
and returns a directory bound to those IDs. On later reads or rotation,
use `matches` with both saved IDs before using the result. Keep the token in
encrypted storage and discard the directory when the token changes.

`guild_page` reads up to 200 [guilds](https://docs.discord.com/developers/resources/user#get-current-user-guilds).
Continue a full page with its last ID. Bind cursors and deduplication to the
bot, credential revision and authorized scope. Recheck that scope before
showing a guild or using `guild`, `roles`, `channels` or `channel`. A bot can
belong to servers the current actor cannot manage. A
[server invitation](https://docs.discord.com/developers/topics/oauth2#bot-authorization-flow)
uses the host's requested permission bits and optionally locks the selected
guild. Verify the actual installation separately.

`permissions` reads the bot's membership and roles. For diagnostics, compare
`server()` and `effective(&channel)` with the bits each action requires.
The latter applies [channel overrides](https://docs.discord.com/developers/topics/permissions#permission-overwrites)
in order, including the combined role overrides before a member override.
A missing override list on a non-administrator channel means the result is
unknown. Check implicit permission dependencies and resource-specific
constraints separately. Never treat a past observation as approval to act.

Inventory reads do not send messages or modify grants. Requests have a
ten-second timeout and no automatic retries or redirects. Object responses
are limited to 256 KiB. Guild detail and list responses are limited to
4 MiB. Stop on a rate limit and respect the returned retry delay.

## Guild channel changes

A verified `Directory` can prepare a [new channel](https://docs.discord.com/developers/resources/guild#create-guild-channel),
an [edit](https://docs.discord.com/developers/resources/channel#modify-channel)
or a [deletion](https://docs.discord.com/developers/resources/channel#deleteclose-channel).
Authorize the actor, guild, channel, bot and credential revision before the
read. Obtain explicit user confirmation, including the audience and any
loss of access. A deletion can permanently remove the channel and its history.

- Use `prepare_create` with a name, kind and explicit visibility. Restricted
  access denies the default role, grants the selected ordinary roles and
  grants the verified bot. Guild administrators can still see the channel.
  A selected role must belong to that guild and cannot be managed or have
  administrator rights.
- Pass a reviewed `Channel` to `prepare_update` or `prepare_delete`.
  Both read the channel again. A changed observation requires a new review.
  A name-only edit omits permission data. A visibility change preserves
  unrelated permission bits. Selecting server defaults clears explicit
  visibility overrides, which can widen the audience.
- Preparation makes only reads. Before consuming `Prepared::execute`,
  check current authority again and durably reserve one operation in the
  host. Serialize edits to the same channel. Discord can change between
  the last observation and submission. The adapter cannot lock a guild.
- Save the returned channel as the receipt for the intended operation.
  Treat `DeliveryError::Unconfirmed`, loss of the process or a lost reply
  as a possible write. Retain any observed channel ID for reconciliation.
  Do not submit another create on the strength of a name match. An
  explicit [rate limit](https://docs.discord.com/developers/topics/rate-limits)
  is separate. Honor the delay, then reauthorize and prepare again.

The adapter sends at most one mutation per prepared value. It has no
automatic retry, background worker or authoritative operation store.

## Connection tests

`connection_test::Plan` prepares synthetic text, rich, promotional, gallery
and separate-message examples. The caller supplies a trusted application
label and example tag. Render the numbered samples locally. Only the
promotional example includes buttons and those point to example.com.

Bind the plan to a reviewed destination, actor, tenant, Creator and stable
request ID in the host. Before every step, check current permissions,
installation, channel and selected forum tags. Persist the attempt before
using the host transport. A forum opens once and all remaining steps use
the thread from the first confirmed receipt.

Use `observe` on the normalized message and any newly created thread ID.
Commit the receipt before preparing the following step. Supply `next`
with the ordered, confirmed prefix on recovery. An outstanding attempt
requires reconciliation before another send. An invalid receipt, timeout
or lost acknowledgement may indicate an actual delivery. Preserve the
evidence. A complete history returns the first message or thread link.

## Guild authorization with an installation grant

Use `server::authorization::Registration` to build a guild install
authorization URL. Supply a registered HTTPS callback, a fresh opaque
state, the reviewed permission mask and a guild ID for repairs. The host
must store the exact actor, scope, callback, app revision, permission
choices and return path against expiring single-use state. Claim that
state durably before calling `complete`. Never log the code or state.

Configure the [Discord authorization code grant](https://docs.discord.com/developers/topics/oauth2#advanced-bot-authorization)
for installations. The guild supplied in the redirect is only a hint.
The adapter requires an installation guild in the exchange response,
checks the user's current management permission for that guild and
confirms the bot belongs to the same application and server. It returns
the verified IDs and server summary. No user bearer token is exported.
After an interrupted exchange, require fresh authorization. Recheck
local access and any existing binding before saving the installation.
