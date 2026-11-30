import { findDiscordManagementDestination } from './discord-editor-remote.js';

type ForumBackup = {
  objectKey: string; checksum: string; messageCount: number;
  reactionCount: number; capturedAt: string; threadId: string;
};

type ForumCleanupDelivery = {
  tenantId: string;
  creatorIdentityId: string;
  communityDestinationId: string;
  communityDeliveryId: string;
  replacesForumDeliveryId?: string;
  status: string;
  editRevision?: number;
  updatedAt: string;
  forumReplacement?: {
    deliveryId: string;
    fingerprint: string;
    cleanup?: 'archive' | 'delete';
    state: 'reserved' | 'archived' | 'archive_failed' | 'deleting' | 'deleted' | 'delete_failed';
    discussionBackup?: ForumBackup;
    error?: string;
  };
  discordPublication?: { threadId?: string; batches: readonly { status: string }[]; works: readonly { workId: string }[] };
};
type ForumCleanupStore<Row> = {
  getCommunityDelivery(id: string): Promise<Row | null | undefined>;
  claimCommunityDelivery(before: Row, after: Row): Promise<boolean>;
  checkpointExternalSyncState?(): Promise<unknown>;
};
type ForumThread = { id: string; parent_id?: string; guild_id?: string; type: number; thread_metadata?: { archived?: boolean; locked?: boolean } };
type ForumCleanupBindings<Row> = {
  retirePublications(old: Row, replacement: Row): Promise<void>;
  destination(old: Row): Promise<{
    remoteChannelId?: string;
    remoteGuildId?: string;
    getThread(id: string): Promise<ForumThread>;
    patchThread(id: string, patch: { archived: boolean; locked?: boolean }): Promise<unknown>;
    deleteThread(id: string): Promise<{ id: string }>;
    requireDeletion(old: Row): Promise<void>;
    isMissing(error: unknown): boolean;
    capture(old: Row, thread: ForumThread): Promise<ForumBackup>;
    readBackup(old: Row, backup: ForumBackup): Promise<unknown>;
  }>;
};

/** Only called after every replacement message was verified and checkpointed. Never republishes. */
export async function cleanupSharedDiscordForum<Row extends ForumCleanupDelivery>(
  store: ForumCleanupStore<Row>, tenantId: string, replacement: Row, bindings: ForumCleanupBindings<Row>
) {
 if(!replacement.replacesForumDeliveryId||replacement.status!=='sent'||!replacement.discordPublication?.threadId||!replacement.discordPublication.batches.length||replacement.discordPublication.batches.some(batch=>batch.status!=='sent'))return;
 let old=await store.getCommunityDelivery(replacement.replacesForumDeliveryId);
 if(!old||old.tenantId!==tenantId||old.tenantId!==replacement.tenantId||old.creatorIdentityId!==replacement.creatorIdentityId||old.communityDestinationId!==replacement.communityDestinationId||old.forumReplacement?.deliveryId!==replacement.communityDeliveryId||old.forumReplacement.state==='deleted'||old.forumReplacement.state==='archived'&&old.forumReplacement.cleanup!=='delete')return;
 try{
  await bindings.retirePublications(old, replacement);
  const destination = await bindings.destination(old);
  const { getThread, patchThread, deleteThread, isMissing, capture, readBackup } = destination;
  const threadId = old.discordPublication?.threadId;
  if(!threadId||threadId===replacement.discordPublication?.threadId)throw Error('The previous and replacement threads must be distinct.');
  const read = () => getThread(threadId);
  let thread:any;
  try{thread=await read();}catch(error){
   if(isMissing(error)&&old.forumReplacement.cleanup==='delete'&&old.forumReplacement.discussionBackup){await readBackup(old,old.forumReplacement.discussionBackup);await store.claimCommunityDelivery(old,{...old,editRevision:(old.editRevision??0)+1,forumReplacement:{...old.forumReplacement,state:'deleted',error:undefined},updatedAt:new Date().toISOString()});await store.checkpointExternalSyncState?.();return;}throw error;
  }
  if(thread.id!==threadId||thread.parent_id!==destination.remoteChannelId||thread.guild_id!==destination.remoteGuildId)throw Error('The previous thread no longer matches its saved forum.');
  if(old.forumReplacement.cleanup==='delete'){
   const verifyReplacement=async()=>{const current=await getThread(replacement.discordPublication!.threadId!);if(current.id!==replacement.discordPublication!.threadId||current.parent_id!==destination.remoteChannelId||current.guild_id!==destination.remoteGuildId||![10,11,12].includes(current.type))throw Error('The replacement post could not be verified in its expected forum.');};
   if(!old.discordPublication?.batches.length)throw Error('The previous publication has no message record to verify.');
   await verifyReplacement();
   if(!thread.thread_metadata?.locked||!thread.thread_metadata?.archived){
    if(thread.thread_metadata?.archived&&!thread.thread_metadata?.locked)await patchThread(threadId, { archived: false, locked: true });
    await patchThread(threadId, { archived: true, locked: true });thread=await read();
   }
   if(!thread.thread_metadata?.archived||!thread.thread_metadata?.locked)throw Error('The previous post could not be closed for a complete discussion copy.');
   const backup=await capture(old,thread);
   const next={...old,editRevision:(old.editRevision??0)+1,forumReplacement:{...old.forumReplacement,state:'deleting' as const,discussionBackup:backup,error:undefined},updatedAt:new Date().toISOString()};
   if(!await store.claimCommunityDelivery(old,next))throw Error('The previous publication changed before deletion.');old=next;await store.checkpointExternalSyncState?.();
   const currentThread=await read();if(currentThread.id!==threadId||currentThread.parent_id!==destination.remoteChannelId||currentThread.guild_id!==destination.remoteGuildId||!currentThread.thread_metadata?.archived||!currentThread.thread_metadata?.locked)throw Error('The previous post changed after its discussion copy.');
   await verifyReplacement();
   await destination.requireDeletion(old);
   const deleted = await deleteThread(threadId);
   if(deleted.id!==threadId)throw Error('Deletion could not be verified. Retry cleanup without publishing again.');
   try{await read();throw Error('The previous post still exists after deletion.');}catch(error){if(!(isMissing(error)))throw error;}
   await store.claimCommunityDelivery(old,{...old,editRevision:(old.editRevision??0)+1,forumReplacement:{...old.forumReplacement!,state:'deleted',error:undefined},updatedAt:new Date().toISOString()});await store.checkpointExternalSyncState?.();return;
  }
  if (!thread.thread_metadata?.archived) await patchThread(threadId, { archived: true });
  if(!(await read()).thread_metadata?.archived)throw Error('Archiving the previous post could not be verified.');
  await store.claimCommunityDelivery(old,{...old,editRevision:(old.editRevision??0)+1,forumReplacement:{...old.forumReplacement,state:'archived',error:undefined},updatedAt:new Date().toISOString()});
 }catch(error){await store.claimCommunityDelivery(old,{...old,editRevision:(old.editRevision??0)+1,forumReplacement:{...old.forumReplacement!,state:old.forumReplacement!.cleanup==='delete'?'delete_failed':'archive_failed',error:error instanceof Error?error.message:'The previous post cleanup could not be completed.'},updatedAt:new Date().toISOString()});}
}

type CleanupDestination = Parameters<typeof findDiscordManagementDestination>[0][number] & {
  creatorIdentityId: string;
  communityDestinationId: string;
  channelType?: number;
};

type CleanupAdmissionTarget = { type: 'creator' | 'publication' | 'integration_connection'; id: string };

export async function loadDiscordForumCleanupDestination<Row extends ForumCleanupDelivery, Destination extends CleanupDestination>(
  old: Row,
  host: {
    getDestination(id: string): Promise<Destination | null | undefined>;
    listCreatorDestinations(creatorId: string): Promise<readonly Destination[]>;
    admit(operation: 'delete_remote' | 'update_remote', targets: CleanupAdmissionTarget[]): Promise<unknown>;
  },
) {
  const destination = await host.getDestination(old.communityDestinationId);
  if (!destination || destination.channelType !== 15 || destination.creatorIdentityId !== old.creatorIdentityId) {
    throw Error('The previous forum destination is unavailable.');
  }

  const admission = async (row: Row, operation: 'delete_remote' | 'update_remote') => {
    await host.admit(operation, [
      { type: 'creator', id: row.creatorIdentityId },
      { type: 'publication', id: row.communityDeliveryId },
      { type: 'integration_connection', id: destination.communityDestinationId },
    ]);
  };
  await admission(old, old.forumReplacement?.cleanup === 'delete' ? 'delete_remote' : 'update_remote');
  const management = destination.deliveryMethod !== 'webhook' ? destination : findDiscordManagementDestination(
    await host.listCreatorDestinations(old.creatorIdentityId), destination.remoteGuildId,
  );
  if (!management) throw Error('Connect a bot with thread management permission to clean up the previous post.');
  return { destination, management, requireDeletion: (row: Row) => admission(row, 'delete_remote') };
}

export function createDiscordForumCleanupTransport(
  request: (route: string, init: RequestInit) => Promise<{ json(): Promise<unknown> }>,
  botToken: string | undefined,
  deleteAuditReason: string,
) {
  const authorization = `Bot ${botToken}`;
  return {
    async getThread(id: string) {
      const response = await request(`/channels/${id}`, { headers: { authorization } });
      return await response.json() as ForumThread;
    },
    patchThread(id: string, patch: { archived: boolean; locked?: boolean }) {
      return request(`/channels/${id}`, {
        method: 'PATCH', headers: { authorization, 'content-type': 'application/json' }, body: JSON.stringify(patch),
      });
    },
    async deleteThread(id: string) {
      const response = await request(`/channels/${id}`, {
        method: 'DELETE', headers: { authorization, 'x-audit-log-reason': deleteAuditReason },
      });
      return await response.json() as { id: string };
    },
  };
}
