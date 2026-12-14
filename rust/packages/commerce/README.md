# Commerce access transactions

This crate implements the database transaction in `CommerceService.myAccess`
and the customer update in `attachAccountCustomer`. See the
[local adapter](../../adapters/local-commerce) for a SQLite implementation.

## Caller responsibilities

Resolve the current, active member and their Commerce subject through a
trusted account service. Attach an email only after verifying the association
between that user, address and subject. Never accept those values directly
from request parameters. Account discovery, member profile creation and
authentication remain host responsibilities.

For deployments with dynamic collection preparation, run the collection
refresh before the access transaction. The transaction reads the latest
persisted contents using the original billing class, owner and environment.
It does not call a content provider.

## Storage contract

Use one isolated deployment transaction with read-your-writes semantics.
Return rows in ID order. Preserve the property order of stored benefit
objects when decoding JSON because grant identifiers hash the original
JSON representation. Inserts enforce record and secondary key uniqueness.
Reject changes of owner, deployment or environment. Roll back every change
on failure and expose results only after a successful commit.

Access can claim pending gifts, create packages, enqueue delivery jobs
and append claim audits. A retry after commit observes claimed gifts and
does not repeat their effects. The host must authorize each requested
resource against the returned grants. The asset projection omits private
object identifiers and source metadata.
