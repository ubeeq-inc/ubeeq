import {createHash} from 'node:crypto';
export type InstagramRecoveryPlacement='IMAGE'|'CAROUSEL'|'REEL'|'STORY';
export interface InstagramRecoveryCommand {
 scope:{tenantId:string;creatorId:string;cellId:string};actorId:string;operationId:string;
 publication:{id:string;workId:string;accountId:string;revision:number;status:'unknown'|'publishing'|'live';publishingConfirmed:boolean;placement:InstagramRecoveryPlacement;captionSha256:string;remoteId?:string};
 remoteMediaId:string;confirmed:true;
}
export interface InstagramRecoveryMedia {id:string;caption?:string;mediaType:string;placement?:string;permalink?:string;timestamp?:string}
export interface InstagramRecoveryPort {
 /** Host must validate current scoped actor access and safety policy, not request claims. */
 authorize(command:InstagramRecoveryCommand):Promise<void>;
 /** Bound by the host to the publication's owned account and credentials. */
 listOwnedMedia(command:InstagramRecoveryCommand,cursor?:string):Promise<{ids:readonly string[];nextCursor?:string}>;
 getMedia(command:InstagramRecoveryCommand):Promise<InstagramRecoveryMedia>;
 /** Atomic revision/lease, current scope/permission/safety, idempotency and audit commit.
  * Ambiguous results must propagate for reconciliation; never retry a publication. */
 commit(command:InstagramRecoveryCommand,media:InstagramRecoveryMedia):Promise<void>;
}
const id=(value:unknown)=>typeof value==='string'&&value.length>0&&value.length<=512&&value===value.trim();
/** Read-only provider verification followed by a host-owned atomic adoption. */
export async function recoverInstagramPublication(port:InstagramRecoveryPort,input:InstagramRecoveryCommand) {
 const p=input?.publication;
 if(!input?.scope||![input.scope.tenantId,input.scope.creatorId,input.scope.cellId,input.actorId,input.operationId,p?.id,p?.workId,p?.accountId].every(id)||input.confirmed!==true||typeof input.remoteMediaId!=='string'||!/^\d{1,100}$/.test(input.remoteMediaId)||!p||!Number.isSafeInteger(p.revision)||p.revision<0||!['IMAGE','CAROUSEL','REEL','STORY'].includes(p.placement)||!['unknown','publishing','live'].includes(p.status)||!/^[a-f0-9]{64}$/.test(p.captionSha256))throw Error('Invalid scoped recovery command.');
 const command=structuredClone(input),publication=command.publication;
 await port.authorize(structuredClone(command));
 if(publication.status==='live') {
  if(publication.remoteId!==command.remoteMediaId)throw Error('REMOTE_ID_CONFLICT');
  return {remoteId:publication.remoteId,idempotent:true};
 }
 if(publication.publishingConfirmed!==true)throw Error('RECOVERY_NOT_REQUIRED');
 let cursor:string|undefined,owned=false;const seen=new Set<string>();
 for(let page=0;page<10;page++) {
  const result=await port.listOwnedMedia(structuredClone(command),cursor);
  if(!Array.isArray(result.ids)||result.ids.length>50||!result.ids.every(value=>typeof value==='string'&&/^\d{1,100}$/.test(value)))throw Error('REMOTE_OWNERSHIP_UNVERIFIED');
  if(result.ids.includes(command.remoteMediaId)){owned=true;break;}
  if(!result.nextCursor)break;
  if(!id(result.nextCursor)||seen.has(result.nextCursor))throw Error('REMOTE_OWNERSHIP_UNVERIFIED');
  seen.add(result.nextCursor);cursor=result.nextCursor;
 }
 if(!owned)throw Error('REMOTE_OWNERSHIP_UNVERIFIED');
 const media=await port.getMedia(structuredClone(command));
 const expected=command.publication;
 const shape=expected.placement==='CAROUSEL'?media.mediaType==='CAROUSEL_ALBUM':expected.placement==='IMAGE'?media.mediaType==='IMAGE':expected.placement==='REEL'?media.mediaType==='VIDEO'&&media.placement==='REELS':media.placement==='STORY';
 if(media.id!==command.remoteMediaId||!shape||typeof (media.caption??'')!=='string'||createHash('sha256').update(media.caption??'').digest('hex')!==expected.captionSha256)throw Error('REMOTE_INTENT_MISMATCH');
 await port.authorize(structuredClone(command));
 await port.commit(structuredClone(command),structuredClone(media));
 return {remoteId:media.id,idempotent:false};
}
