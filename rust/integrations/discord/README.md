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
