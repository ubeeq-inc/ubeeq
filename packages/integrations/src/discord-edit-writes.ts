import { buildDiscordEditRequest } from './discord-publishing.js';
import { discordMessageSnapshot, discordThreadSnapshot as threadSnapshot } from './discord-snapshots.js';

type Progress = { creating: boolean; attempted: boolean };
type Host<File> = {
  authorize(): Promise<void>;
  checkpoint(): Promise<void>;
  readMessage(id: string): Promise<any>;
  readFile(file: File): Promise<Uint8Array>;
  request(method: string, id: string | undefined, payload?: any, bytes?: Uint8Array[], uploads?: File[]): Promise<any>;
  updatePin(id: string, pinned: boolean): Promise<unknown>;
  readThread(): Promise<any>;
  updateThread(payload: unknown): Promise<unknown>;
};
const id = (value: unknown): value is string => typeof value === 'string' && /^\d{15,22}$/.test(value);

export async function executeReviewedDiscordEdit<File>(
  context: {
    canEditThread: boolean; canManagePins: boolean; thread?: any;
    channelId: string; messageIds: string[]; remoteMessages: readonly unknown[];
  },
  prepared: {
    draft: { refreshShareImages?: boolean }; planned: { payload: any; uploads: File[] }[];
    targets: (string | undefined)[]; pins: boolean[]; thread?: any;
  },
  operation: { completed: string[]; remoteMessageIds?: string[]; unknownCreate?: boolean },
  progress: Progress,
  host: Host<File>,
  fingerprint: (value: unknown) => string,
) {
  const resulting: any[] = [];
      // Opening the thread precedes message writes; its final archive/lock state is restored last.
      if(context.canEditThread && context.thread?.thread_metadata?.archived){await host.authorize();progress.attempted=true;await host.updateThread({archived:false});operation.completed.push('thread:opened');progress.attempted=false;await host.checkpoint();}
      for(const [index,item] of prepared.planned.entries()){
        const currentId=prepared.targets[index];
        if(prepared.draft.refreshShareImages===true&&!item.uploads.length){
          const unchanged=await host.readMessage(currentId!);
          if(fingerprint(discordMessageSnapshot(unchanged))!==fingerprint(context.remoteMessages[context.messageIds.indexOf(currentId!)]))throw Error('An existing message changed after review. Reload before retrying.');
          resulting.push(unchanged);continue;
        }
        await host.authorize();
        if(currentId){const latest=discordMessageSnapshot(await host.readMessage(currentId));if(fingerprint(latest)!==fingerprint(context.remoteMessages[context.messageIds.indexOf(currentId)]))throw Error(`Message ${index+1} changed after review. Review it again.`);}
        const bytes=await Promise.all(item.uploads.map(file=>host.readFile(file)));
        progress.creating=!currentId;if(progress.creating){operation.unknownCreate=true;await host.checkpoint();}progress.attempted=true;
        const sent:any=await host.request(currentId?'PATCH':'POST',currentId,item.payload,bytes,item.uploads);
        if(!sent || !id(sent.id) || sent.channel_id!==context.channelId || currentId && sent.id!==currentId)throw Error('Discord did not verify the edited message.');
        if(!currentId){operation.remoteMessageIds!.push(sent.id);progress.creating=false;operation.unknownCreate=false;await host.checkpoint();}
        if(context.canManagePins && prepared.pins[index]!==Boolean(sent.pinned)){
          await host.authorize();
          await host.updatePin(sent.id, prepared.pins[index]);
          operation.completed.push(`pin:${sent.id}`);await host.checkpoint();
        }
        const verified=await host.readMessage(sent.id);
        const actual=discordMessageSnapshot(verified),expected=discordMessageSnapshot({...verified,...item.payload,channel_id:verified.channel_id,attachments:verified.attachments});
        if(Boolean(verified.pinned)!==prepared.pins[index] || actual.content!==expected.content || fingerprint(actual.components)!==fingerprint(expected.components) || (item.payload.embeds.length && fingerprint(actual.embeds)!==fingerprint(expected.embeds)) || verified.attachments?.length!==item.payload.attachments.length || item.payload.attachments.some((file:any,n:number)=>{const result=verified.attachments[n];return typeof file.id==='string'&&file.id!==result.id || (file.description || '')!==(result.description || '') || file.filename!==result.filename;}))throw Error('Discord readback differs from the reviewed message.');
        resulting.push(verified);operation.completed.push(`message:${sent.id}`);progress.attempted=false;await host.checkpoint();
      }
      for(const messageId of context.messageIds.filter(value=>!prepared.targets.includes(value))){
        await host.authorize();
        const originalIndex=context.messageIds.indexOf(messageId);
        if(fingerprint(discordMessageSnapshot(await host.readMessage(messageId)))!==fingerprint(context.remoteMessages[originalIndex]))throw Error('A message selected for removal changed after review.');
        progress.attempted=true;await host.request('DELETE',messageId);operation.remoteMessageIds=operation.remoteMessageIds!.filter(value=>value!==messageId);operation.completed.push(`removed:${messageId}`);progress.attempted=false;await host.checkpoint();
      }
      if(context.canEditThread && context.thread && (operation.completed.includes('thread:opened') || prepared.thread && fingerprint({...threadSnapshot(context.thread),id:undefined})!==fingerprint(prepared.thread))){
        await host.authorize();
        const current:any=await host.readThread();
        const expected=threadSnapshot(context.thread);if(operation.completed.includes('thread:opened'))expected.archived=false;
        if(fingerprint(threadSnapshot(current))!==fingerprint(expected))throw Error('Forum details changed after review. Review them again.');
        const target=prepared.thread || {...threadSnapshot(context.thread),id:undefined};
        progress.attempted=true;
        await host.updateThread({...target,archived:false});
        if(target.archived)await host.updateThread({archived:true});
        const verifiedThread:any=await host.readThread();
        if(fingerprint({...threadSnapshot(verifiedThread),id:undefined})!==fingerprint(target))throw Error('Discord did not confirm the reviewed thread details.');
        progress.attempted=false;operation.completed.push('thread:updated');await host.checkpoint();
      }
  return resulting;
}

type DiscordEditUpload = NonNullable<Parameters<typeof buildDiscordEditRequest>[5]>[number];

export function createDiscordEditTransport<Config, File extends DiscordEditUpload = DiscordEditUpload>(
  context: {
    channelId: string;
    destination: { remoteChannelId: string };
    sender: Config;
    webhook?: { url: string };
    managementConfig?: Config;
    threadConfig?: Config;
  },
  host: {
    botRequest(config: Config, path: string, init: RequestInit): Promise<{ json(): Promise<any> }>;
    webhookRequest(path: string, init: RequestInit): Promise<any>;
  },
): Pick<Host<File>, 'request' | 'updatePin' | 'readThread' | 'updateThread'> {
  const { channelId, destination, sender, webhook, managementConfig, threadConfig } = context;
  return {
    async request(method, messageId, payload, files = [], uploads = []) {
      const { path, init } = buildDiscordEditRequest({
        channelId, parentChannelId: destination.remoteChannelId, webhookUrl: webhook?.url,
      }, method, messageId, payload, files, uploads);
      if (webhook) return host.webhookRequest(path, init);
      const response = await host.botRequest(sender, path, init);
      return method === 'DELETE' ? undefined : response.json();
    },
    updatePin: (id, pinned) => host.botRequest(managementConfig!, `/channels/${channelId}/messages/pins/${id}`, {
      method: pinned ? 'PUT' : 'DELETE',
    }),
    readThread: async () => (await host.botRequest(threadConfig!, `/channels/${channelId}`, {})).json(),
    updateThread: payload => host.botRequest(threadConfig!, `/channels/${channelId}`, {
      method: 'PATCH', headers: { 'content-type': 'application/json' }, body: JSON.stringify(payload),
    }),
  };
}
