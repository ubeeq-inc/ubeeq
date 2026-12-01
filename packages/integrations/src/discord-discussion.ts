import { createHash } from 'node:crypto';
import { gzipSync, gunzipSync } from 'node:zlib';

type DiscussionScope = {
  tenantId: string;
  creatorIdentityId: string;
  communityDeliveryId: string;
  discordPublication?: { threadId?: string; batches: readonly { messageId?: string }[] };
};
type BackupRecord = { objectKey: string; checksum: string; messageCount: number; reactionCount: number; capturedAt: string; threadId: string };

const numeric=(id:unknown):id is string=>typeof id==='string'&&/^\d{15,22}$/.test(id);
const digest=(body:Buffer)=>createHash('sha256').update(body).digest('hex');
const prefix=(row:DiscussionScope)=>`works/${encodeURIComponent(row.tenantId)}/${encodeURIComponent(row.creatorIdentityId)}/discord-history/${encodeURIComponent(row.communityDeliveryId)}/`;
export async function readSharedDiscussionBackup<B extends BackupRecord>(
  row: DiscussionScope, backup: B, read: (backup: B) => Promise<Buffer>
) {
 if(backup.threadId!==row.discordPublication?.threadId||!/^([a-f0-9]{64})$/.test(backup.checksum)||backup.objectKey!==`${prefix(row)}${backup.checksum}.json.gz`)throw Error('The discussion copy does not belong to this publication.');
 const bytes=await read(backup);if(digest(bytes)!==backup.checksum)throw Error('The saved discussion checksum did not match.');
 const data=JSON.parse(gunzipSync(bytes,{maxOutputLength:100*1024*1024}).toString());
 if(data.tenantId!==row.tenantId||data.creatorId!==row.creatorIdentityId||data.deliveryId!==row.communityDeliveryId||data.thread.id!==backup.threadId||data.messages.length!==backup.messageCount)throw Error('The saved discussion does not match this publication.');
 return data;
}
/** Metadata URLs can receive new signatures without changing their message. */
const messageHash = (messages: any[], fingerprint: (value: unknown) => string) => fingerprint(messages.map(message=>JSON.parse(JSON.stringify(message,(_key,value)=>typeof value==='string'&&/^https:\/\/(?:cdn\.discordapp\.com|media\.discordapp\.net)\//.test(value)?value.split('?')[0]:value))));
export async function captureSharedDiscordDiscussion<B extends BackupRecord>(
  row: DiscussionScope, thread: { id: string }, applicationId: string | undefined,
  read: (route: string) => Promise<any>,
  writeBackup: (body: Buffer, backup: BackupRecord) => Promise<B>,
  readBackup: (backup: B) => Promise<Buffer>,
  fingerprint: (value: unknown) => string,
) {
 const bot=await read('/users/@me'),application=await read('/oauth2/applications/@me');
 if(bot.bot!==true||application.id!==applicationId)throw Error('The discussion-copy bot identity could not be verified.');
 const contentAccess=Boolean(Number(application.flags)&((1<<18)|(1<<19)));
 const messages=await readMessages();
 async function readMessages(){
  const all:any[]=[],seen=new Set<string>();let before:string|undefined,totalBytes=0;
  for(let page=0;page<1000;page++){
   const batch=await read(`/channels/${thread.id}/messages?limit=100${before?`&before=${before}`:''}`);
   if(!Array.isArray(batch)||batch.length>100)throw Error('Discord did not return a complete discussion page.');
   for(const message of batch){if(!numeric(message.id)||message.channel_id!==thread.id||seen.has(message.id)||before&&BigInt(message.id)>=BigInt(before))throw Error('Discord repeated or returned a different discussion page.');seen.add(message.id);
    if(!message.author||!contentAccess&&message.author.id!==bot.id&&[0,19].includes(message.type??0)&&!message.mentions?.some((user:any)=>user.id===bot.id))throw Error('Enable Message Content Intent for this bot before copying all comments. The previous post has not been deleted.');
    totalBytes+=Buffer.byteLength(JSON.stringify(message));if(totalBytes>100*1024*1024)throw Error('The discussion exceeds the automatic copy size limit.');all.push(message);
   }
   if(batch.length<100)return all;
   const next=batch.reduce((lowest:any,message:any)=>BigInt(message.id)<BigInt(lowest)?message.id:lowest,batch[0].id);if(next===before)throw Error('Discussion pagination did not advance.');before=next;
  }
  throw Error('The discussion exceeds the automatic copy limit. No deletion was attempted.');
 }
 if(row.discordPublication?.batches.some(batch=>!messages.some(message=>message.id===batch.messageId)))throw Error('The discussion copy is missing a published message.');
 let reactionCount=0;const records:any[]=[];
 for(const message of messages){
  const reactions:any[]=[];
  for(const reaction of message.reactions??[]){
   const emoji=reaction.emoji;if(typeof emoji?.name!=='string'||!Number.isSafeInteger(reaction.count)||reaction.count<0)throw Error('Discord returned incomplete reaction data.');
   const counts=reaction.count_details??{normal:reaction.count,burst:0};
   if(!Number.isSafeInteger(counts.normal)||!Number.isSafeInteger(counts.burst)||counts.normal<0||counts.burst<0||counts.normal+counts.burst!==reaction.count)throw Error('Discord reaction totals could not be verified.');
   if(reactionCount+reaction.count>100000)throw Error('The discussion exceeds the automatic reactor-copy limit.');
   const usersByType:any[]=[];
   for(const [type,count]of [[0,counts.normal],[1,counts.burst]]){
    const users:any[]=[],seen=new Set<string>();let after:string|undefined;
    while(users.length<count){
     const batch=await read(`/channels/${thread.id}/messages/${message.id}/reactions/${encodeURIComponent(emoji.id?`${emoji.name}:${emoji.id}`:emoji.name)}?limit=100&type=${type}${after?`&after=${after}`:''}`);
     if(!Array.isArray(batch)||!batch.length||batch.length>100)throw Error('The reaction-user copy is incomplete.');
     for(const user of batch){if(!numeric(user.id)||seen.has(user.id)||after&&BigInt(user.id)<=BigInt(after))throw Error('Discord repeated a reaction-user page.');seen.add(user.id);users.push(user);}
     after=batch.reduce((highest:any,user:any)=>BigInt(user.id)>BigInt(highest)?user.id:highest,batch[0].id);
    }
    if(users.length!==count)throw Error('Reactions changed while copying. Retry before deleting.');
    usersByType.push({type,count,users});reactionCount+=users.length;
   }
   reactions.push({emoji,...counts,usersByType});
  }
  records.push({message,reactions});
 }
 const data={version:1,provider:'discord',tenantId:row.tenantId,creatorId:row.creatorIdentityId,deliveryId:row.communityDeliveryId,capturedAt:new Date().toISOString(),thread,messages:records,attachmentContent:'metadata-and-source-references',reactionCount};
 const json=Buffer.from(JSON.stringify(data));if(json.length>100*1024*1024)throw Error('The discussion exceeds the automatic copy size limit.');
 const body=gzipSync(json),checksum=digest(body),objectKey=`${prefix(row)}${checksum}.json.gz`;
 const backup = await writeBackup(body, { objectKey, checksum, messageCount: records.length, reactionCount, capturedAt: data.capturedAt, threadId: thread.id });
 await readSharedDiscussionBackup(row, backup, readBackup);
 if(messageHash(await readMessages(), fingerprint)!==messageHash(messages, fingerprint))throw Error('The discussion changed while copying. The previous post has not been deleted.');
 return backup;
}

export async function loadDiscordDiscussionBackup<
  Backup extends BackupRecord,
  Row extends DiscussionScope & { communityDestinationId: string; replacesForumDeliveryId?: string },
>(
  tenantId: string,
  deliveryId: string,
  host: {
    getDelivery(id: string): Promise<(Row & {
      forumReplacement?: { deliveryId: string; discussionBackup?: Backup };
    }) | null | undefined>;
    actorAllowed(creatorId: string): Promise<boolean>;
  },
) {
  const row = await host.getDelivery(deliveryId);
  if (!row || row.tenantId !== tenantId || !await host.actorAllowed(row.creatorIdentityId) || !row.replacesForumDeliveryId) {
    throw Object.assign(Error('Replacement publication unavailable.'), { status: 404 });
  }
  const original = await host.getDelivery(row.replacesForumDeliveryId);
  const replacement = original?.forumReplacement;
  if (!original || !replacement?.discussionBackup || original.tenantId !== row.tenantId ||
      original.creatorIdentityId !== row.creatorIdentityId || original.communityDestinationId !== row.communityDestinationId ||
      replacement.deliveryId !== row.communityDeliveryId) {
    throw Error('No saved discussion is available.');
  }
  return { original, backup: replacement.discussionBackup };
}

export function createDiscordDiscussionReader(
  request: (route: string, init: RequestInit) => Promise<{ json(): Promise<unknown> }>,
  botToken: string | undefined,
) {
  return async (route: string) => {
    const response = await request(route, { headers: { authorization: `Bot ${botToken}` } });
    return response.json();
  };
}
