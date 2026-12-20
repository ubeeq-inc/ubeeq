# Vimeo uploads

The host owns consent, source authorization, durable progress and recovery.
The Rust clients perform individual requests. They do not schedule work.

1. Claim one upload attempt durably. Call `UploadClient::create_private_ticket`
   with the reviewed title, optional description and exact byte length. A
   ticket requires a numeric video URI, an admitted HTTPS Vimeo upload URL,
   private visibility and disabled downloads. Store the upload capability
   encrypted. Keep tokens and upload links out of events and logs.
2. On resume, recheck the connection and call `UploadClient::verify_private`
   with the saved video URI. Stop if the provider cannot establish the
   expected identity and privacy. Read the current offset with
   `TusClient::offset` before sending bytes. A provider offset behind an
   acknowledged checkpoint requires reconciliation.
3. Read only the required range from a pinned source, then call
   `TusClient::append`. Persist the acknowledged offset under the current
   lease. After a lost reply, read the provider offset before sending
   more data.
4. Once the transfer is complete, recheck the approved audience, embeds and
   download setting. Fence one `UploadClient::configure` call. Observe the
   provider result before retrying an uncertain write. Transfer completion
   does not establish publication.

Both clients disable redirects and automatic retries. `with_builder`
accepts a trusted host configuration for TLS and DNS. Never derive that
configuration from an upload request.

Provider errors can be inspected with
`error.downcast_ref::<ubeeq_vimeo::outcome::UploadFailure>()`. HTTP failure,
transport loss, an invalid offset, a malformed ticket and unverified privacy
are distinct. A malformed response can follow a successful remote write.
`is_transient()` alone never authorizes creating another video. Keep the
original claim until its outcome is known. Other errors include invalid
local input.

Run `cargo test --locked --manifest-path rust/integrations/vimeo/Cargo.toml`
from the repository root. The tests use synthetic data and no live account.
