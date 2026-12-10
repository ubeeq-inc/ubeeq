# Creator-job recovery

Provider-neutral factual repair and settlement outbox orchestration. The caller
supplies actual scoped `Store`, `Quota` and `Artifacts` ports. The engine first
resolves the original reservation and physical outcome, then writes terminal job
closure and its settlement intent together. It delivers pending financial facts
before acknowledging their outboxes. Unknown physical outcomes never imply
released capacity, missing bytes or refunded processing work.

A server-owned `ProcessingPolicy` decides whether the original held processing
amount should be consumed for a retained outcome. Byte quantities, observation
times and operation identities come from the original stored job and recovered
artifact. Product pricing and retained host-specific choices stay in consumers.
If the stored original input cannot establish this decision, the policy returns
an error; the engine preserves the hold and does not close the job or create a
settlement. Policy decisions are not artifact, quota, actor or publication authority.

The engine retains complete records, pending intents, exact input fingerprints,
revision conflicts and deferred/completed audit actions. Before recording a
recovery failure, it re-reads the closed job and exact settled outbox in the same
transaction: a lost acknowledgement reply cannot create a new stale error marker. `Options` can select a
Creator/job and enable best-effort repair with persistent failure markers. The
store must make job/outbox/audit transactions durable and atomic under current
ownership conditions, provide complete authoritative inventories and retain
unknown fields. The quota port must replay the same owned receipt after admission
is revoked and must preserve financial/usage evidence. Artifact recovery must
resolve the actual original write and must not initiate a replacement effect.

This package implements no deployment, authentication, source access, media
rendering, accepting Native-authoring scope, provider transport or data-home
initialization. It is not a configured application or permission to delete a
Creator. A consumer must qualify the complete composed runtime and its error,
retry and lifetime behavior before removing its retained backend.

`repair_queue` first replays original durable queue intents and attaches their
actual queue IDs under the host transaction. It validates the configured queue
before classifying terminal or exhausted leases, fences unresolved artifacts
when recording a factual failure, then runs physical/financial recovery. Queue
type, retry choices and interruption codes remain injected server policy. A host
with Native authoring repair must follow this with its actual configured hook.
No render, actor/source authority or complete worker readiness is added here.
