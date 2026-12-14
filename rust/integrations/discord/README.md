# Discord commerce delivery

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
