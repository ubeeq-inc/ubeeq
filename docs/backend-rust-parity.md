# Backend Rust parity and Node retirement

A Rust binary, unit-test count, health response, or configuration-denial response
is not evidence that the application's Node behavior has been replaced. Inventory
all exported Lambda entry points and selected shared handler factories in
`migration/backend-parity.json`. Hash backend sources and compatibility inputs so
changes invalidate prior qualification. Keep frontend, build and local tooling
requirements separate from Lambda runtime readiness.

`node scripts/backend-parity.mjs` checks inventory completeness and the integrity
of evidence. `--require-parity` fails while any backend entry remains blocked.
A `local-parity` entry requires a command that executes both implementations on the
same fixtures, hashes of those fixtures and Rust production sources, and explicit
coverage of success, invalid input, authorization, replay, partial failures and
ambiguous outcomes. Inapplicable behavior requires an explanation. The inventory
check does not execute those commands; CI must run them independently.

The retained entry baseline also detects a source export deleted together with its
current inventory row; retiring that baseline is an explicit reviewed change.
The guard deliberately rejects removal of an inventoried Node export even after
local parity. Retirement is a subsequent reviewed change: verify the application
routes, durable stores, worker triggers and packaged bootstrap before deleting the
old entry and recording its replacement. A strict all-backend check is a readiness
report, not an instruction to deploy. Deployment remains a separate explicit action.

Private consumers may pin this verification tool independently from their runtime
library pins. Such a tool pin must identify an exact reviewed source commit. No
private application pins are changed from this public repository.
