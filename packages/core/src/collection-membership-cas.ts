/** Scope is established by the host from an authenticated session, never request claims. */
export interface CollectionMembershipScope {tenantId:string;creatorId:string;cellId:string}
export interface CollectionMembershipTarget {scope:CollectionMembershipScope;actorId:string;collectionId:string}
export interface CollectionMembershipSnapshot {revision:number;memberIds:readonly string[]}
export interface CollectionMembershipCommit extends CollectionMembershipTarget {
 operationId:string;
 expectedRevision:number;
 /** Original intent for a stable durable idempotency fingerprint across CAS retries. */
 addMemberIds:readonly string[];
 memberIds:readonly string[];
}
export type CollectionMembershipCommitResult={status:'conflict'}|{status:'committed'|'replayed';revision:number};
export interface CollectionMembershipPort {
 /** Reject before reading; recheck current authorization in compareAndSwap as well. */
 authorize(target:CollectionMembershipTarget):Promise<void>;
 read(target:CollectionMembershipTarget):Promise<CollectionMembershipSnapshot>;
 /** Atomically check revision, scope and current authorization; persist membership,
  * revision, operation idempotency and audit evidence together. The conflict result means only
  * an explicit revision conflict. Replays return their stored authoritative revision
  * and must reject a changed original intent for the same operation ID. Ambiguous commits must throw and be reconciled. */
 compareAndSwap(commit:CollectionMembershipCommit):Promise<CollectionMembershipCommitResult>;
}
const id=(value:unknown):value is string=>typeof value==='string'&&value.length>0&&value.length<=512&&value===value.trim();
const ids=(values:readonly string[])=>Array.isArray(values)&&values.length<=10000&&values.every(id)&&new Set(values).size===values.length;
/** Add only: concurrent unrelated memberships survive a revision conflict. */
export async function addScopedCollectionMembers(port:CollectionMembershipPort,input:CollectionMembershipTarget&{operationId:string;addMemberIds:readonly string[]}) {
 if(!input?.scope||![input.scope.tenantId,input.scope.creatorId,input.scope.cellId,input.actorId,input.collectionId,input.operationId].every(id)||!ids(input.addMemberIds))throw Error('Invalid scoped collection membership operation.');
 // Snapshot input before awaiting host I/O so callers cannot change its scope in flight.
 const command=structuredClone(input);
 const target={scope:command.scope,actorId:command.actorId,collectionId:command.collectionId};
 for(let attempt=0;attempt<3;attempt++) {
  await port.authorize(structuredClone(target));
  const snapshot=await port.read(structuredClone(target));
  if(!Number.isSafeInteger(snapshot.revision)||snapshot.revision<0||snapshot.revision===Number.MAX_SAFE_INTEGER||!ids(snapshot.memberIds))throw Error('Invalid collection membership snapshot.');
  const added=command.addMemberIds.filter(member=>!snapshot.memberIds.includes(member));
  const memberIds=[...snapshot.memberIds,...added];
  if(memberIds.length>10000)throw Error('Collection membership limit exceeded.');
  const result=await port.compareAndSwap({...structuredClone(target),operationId:command.operationId,expectedRevision:snapshot.revision,addMemberIds:[...command.addMemberIds],memberIds});
  if(result.status==='conflict')continue;
  if(!['committed','replayed'].includes(result.status)||!Number.isSafeInteger(result.revision)||result.revision<0||result.status==='committed'&&result.revision!==snapshot.revision+1)throw Error('Invalid collection membership receipt.');
  return {revision:result.revision,changed:result.status==='committed'&&added.length>0};
 }
 throw Error('Collection membership changed repeatedly; reload and retry.');
}
