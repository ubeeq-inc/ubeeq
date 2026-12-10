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

The additive `execution` module implements the original durable worker control
flow: repair before leasing, current actor/access/hold phases, running intent
before quota, current admission, artifact recovery before another render,
pre-dispatch execution checks, atomic accepted job/outbox/audit effects, ambiguous
commit readback, factual failure closure and settlement before acknowledgement.
It reuses the same original records, fingerprints and recovery ports. A failed
settlement or queue acknowledgement never enters the render/refund path.

`Runtime` supplies the actual current domain authority and source/render/Native
services. Native scopes must enlist their current evidence in the passed actual
host transaction, and the actual service must implement monitored file/custody
publication and import acceptance; an unavailable service cannot return a ready
receipt. Provider/source execution, lifecycle ownership and configured factories
are not supplied by this protocol. The constructor establishes no readiness.
Hosts must independently compare the complete real runtime before enabling it or
removing their retained backend. Existing recovery-only ports are unchanged.

The additive `sources` module captures original Asset/Work source snapshots and
reads their immutable bytes through injected `Store` and `Storage` ports. It
preserves complete storage references, original-storage nullish precedence,
current source fingerprints and image-only ownership constraints. Byte length,
SHA-256 and exact physical version must match the saved snapshot; provider
metadata does not replace saved integrity evidence. Repeated IDs retain the
first insertion order and the latest verified value. `Storage::get` receives an
explicit allocation ceiling equal to the captured byte count.

Snapshot capture grants no current principal/access authority. Hosts must bind
the store to actual owned repositories, recheck current access after source I/O,
and enlist source/Work guards in the same accepting transaction where required.
The module supplies neither those concrete stores nor complete tool execution.
