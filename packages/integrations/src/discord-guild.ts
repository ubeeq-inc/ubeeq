import { createHash } from 'node:crypto';
import { DiscordApiError } from './discord-read-requests.js';

type DiscordChannelClient = {
  botToken?: string;
  request: DiscordRequest;
  auditReason?: string;
};

const auditHeader = (config: DiscordChannelClient): Record<string, string> =>
  config.auditReason ? { 'x-audit-log-reason': config.auditReason } : {};

type DiscordRequest = (path: string, init: RequestInit) => Promise<Response>;
type PermissionNames = ReadonlyArray<readonly [bigint, string]>;

export const readDiscordGuildChannels = async (guildId: string, botToken: string | undefined, request: DiscordRequest): Promise<Array<{ id: string; name: string; type: number; permission_overwrites?:DiscordChannelOverwrite[]; available_tags?:Array<{id:string;name:string}>; flags?:number }>> => {
  if (!botToken) throw new Error('Discord is not configured');
  const response = await request(`/guilds/${encodeURIComponent(guildId)}/channels`, {
    headers: { authorization: `Bot ${botToken}` }
  });
  const channels = await response.json() as Array<{ id?: string; name?: string; type?: number; permission_overwrites?:DiscordChannelOverwrite[]; available_tags?:Array<{id:string;name:string}>;flags?:number }>;
  return channels
    .filter((channel) => typeof channel.id === 'string' && typeof channel.name === 'string' && [0,2,5,15].includes(channel.type ?? -1))
    .map((channel) => ({ id: channel.id!, name: channel.name!, type: channel.type!,permission_overwrites:channel.permission_overwrites,available_tags:channel.available_tags,flags:channel.flags }));
};

/** Calculate current effective grants, including role and member channel overrides. */
export const readDiscordGuildPermissions = async (guildId: string, botToken: string | undefined, required: PermissionNames, channelRequired: PermissionNames, request: DiscordRequest) => {
  const headers = { authorization: `Bot ${botToken}` };
  const read = async (path: string) => (await request(path, { headers })).json();
  const bot = await read('/users/@me') as { id: string };
  if (!bot.id) throw new Error('Discord did not return the bot identity.');
  const [member, roles, channels] = await Promise.all([
    read(`/guilds/${encodeURIComponent(guildId)}/members/${encodeURIComponent(bot.id)}`) as Promise<{ roles: string[] }>,
    read(`/guilds/${encodeURIComponent(guildId)}/roles`) as Promise<Array<{id:string;permissions:string}>>,
    read(`/guilds/${encodeURIComponent(guildId)}/channels`) as Promise<Array<{id:string;name:string;type:number;permission_overwrites?:Array<{id:string;type:number;allow:string;deny:string}>}>>
  ]);
  const roleIds = new Set([guildId, ...member.roles]);
  const base = roles.filter(role => roleIds.has(role.id)).reduce((bits, role) => bits | BigInt(role.permissions), 0n);
  const admin = (base & 8n) !== 0n;
  const missing = (bits:bigint, names:PermissionNames) => admin ? [] : names.filter(([bit]) => (bits & bit) === 0n).map(([,name]) => name);
  return {
    checkedAt: new Date().toISOString(),
    missingServerPermissions: missing(base, required),
    channels: channels.filter(channel => [0,5,15].includes(channel.type)).map(channel => {
      let effective = base;
      const overrides = channel.permission_overwrites || [];
      const apply = (rows:typeof overrides) => {
        const deny = rows.reduce((bits,row) => bits | BigInt(row.deny), 0n);
        const allow = rows.reduce((bits,row) => bits | BigInt(row.allow), 0n);
        effective = (effective & ~deny) | allow;
      };
      apply(overrides.filter(row => row.type === 0 && row.id === guildId));
      apply(overrides.filter(row => row.type === 0 && row.id !== guildId && roleIds.has(row.id)));
      apply(overrides.filter(row => row.type === 1 && row.id === bot.id));
      return { id:channel.id, name:channel.name, missingPermissions:missing(effective, channelRequired) };
    })
  };
};

export type DiscordChannelOverwrite = {id:string;type:number;allow:string;deny:string};

export type DiscordChannelAccess = {mode:'restricted'|'server_default';roleIds:string[]};
const VIEW_CHANNEL = 1024n;
export const listDiscordAccessRoles = async (config: DiscordChannelClient,guildId:string) => {
  const roles = await (await config.request(`/guilds/${encodeURIComponent(guildId)}/roles`,{headers:{authorization:`Bot ${config.botToken}`}})).json() as Array<{id:string;name:string;managed?:boolean;permissions:string}>;
  return roles.filter(role => role.id !== guildId && !role.managed && !(BigInt(role.permissions) & 8n)).map(({id,name}) => ({id,name}));
};
export const buildDiscordChannelAccess = async (config: DiscordChannelClient,guildId:string,access:DiscordChannelAccess,existing:DiscordChannelOverwrite[] = []) => {
  if (!access || !['restricted','server_default'].includes(access.mode) || !Array.isArray(access.roleIds) || access.roleIds.some(id => typeof id !== 'string') || access.roleIds.length > 90) throw new DiscordApiError(400,'Choose a valid access mode and up to 90 roles.');
  const selected = new Set(access.roleIds);
  if (access.mode === 'server_default' && selected.size) throw new DiscordApiError(400,'Server-default access cannot specify roles.');
  if (access.mode === 'restricted') {
    const roles = await listDiscordAccessRoles(config,guildId);
    if ([...selected].some(id => !roles.some(role => role.id === id))) throw new DiscordApiError(400,'Choose access roles from the selected server.');
  }
  const rows = existing.map(row => ({...row,
    // Preserve every permission except channel visibility. Restricted access replaces explicit view grants.
    allow:String(BigInt(row.allow) & ~VIEW_CHANNEL),
    deny:String(access.mode === 'server_default' ? BigInt(row.deny) & ~VIEW_CHANNEL : BigInt(row.deny))
  }));
  const grant = (id:string,type:number,allowed:boolean) => {
    let row = rows.find(row => row.id === id && row.type === type);
    if (!row) { row={id,type,allow:'0',deny:'0'}; rows.push(row); }
    row.allow=String(allowed ? BigInt(row.allow)|VIEW_CHANNEL : BigInt(row.allow)&~VIEW_CHANNEL);
    row.deny=String(allowed ? BigInt(row.deny)&~VIEW_CHANNEL : BigInt(row.deny)|VIEW_CHANNEL);
  };
  if (access.mode === 'restricted') {
    const bot = await (await config.request('/users/@me',{headers:{authorization:`Bot ${config.botToken}`}})).json() as {id:string};
    if (!bot.id) throw new Error('Discord bot identity is unavailable.');
    grant(guildId,0,false);
    for (const id of selected) grant(id,0,true);
    grant(bot.id,1,true);
  }
  const result=rows.filter(row => BigInt(row.allow)!==0n || BigInt(row.deny)!==0n);
  if (result.length > 100) throw new DiscordApiError(400,'This access change exceeds Discord’s channel permission limit. Manage access in Discord.');
  return result;
};
const discordChannelRevision = (channel:{id:string;name:string;type:number;permission_overwrites?:DiscordChannelOverwrite[]}) => createHash('sha256').update(JSON.stringify({id:channel.id,name:channel.name,type:channel.type,overwrites:[...(channel.permission_overwrites||[])].sort((a,b)=>a.id.localeCompare(b.id)||a.type-b.type)})).digest('hex');
export const getDiscordChannelSettings = async (config: DiscordChannelClient,guildId:string,channelId:string) => {
  const channel = await (await config.request(`/channels/${encodeURIComponent(channelId)}`,{headers:{authorization:`Bot ${config.botToken}`}})).json() as {id:string;guild_id:string;name:string;type:number;permission_overwrites?:DiscordChannelOverwrite[]};
  if (channel.id !== channelId || channel.guild_id !== guildId || ![0,2,5,15].includes(channel.type)) throw new Error('Channel does not belong to the selected server or its type is unsupported.');
  return {channel,revision:discordChannelRevision(channel)};
};
export const updateDiscordChannel = async (config: DiscordChannelClient,guildId:string,channelId:string,input:{name?:string;access?:DiscordChannelAccess;expectedRevision:string}) => {
  const current = await getDiscordChannelSettings(config,guildId,channelId);
  if (current.revision !== input.expectedRevision) throw new DiscordApiError(409,'Channel settings changed in Discord. Close and reopen this dialog before saving.');
  const overwrites=input.access ? await buildDiscordChannelAccess(config,guildId,input.access,current.channel.permission_overwrites) : undefined;
  const channel = await (await config.request(`/channels/${encodeURIComponent(channelId)}`,{
    method:'PATCH',headers:{authorization:`Bot ${config.botToken}`,'content-type':'application/json',...auditHeader(config)},
    body:JSON.stringify({...(input.name ? {name:input.name} : {}),...(overwrites ? {permission_overwrites:overwrites} : {})})
  })).json() as typeof current.channel;
  if (channel.id !== channelId || channel.guild_id !== guildId || channel.type !== current.channel.type || !channel.name) throw new Error('The channel update could not be verified. Refresh its settings before trying again.');
  return channel;
};

export const createDiscordChannel = async (config: DiscordChannelClient, guildId: string, input: { name:string; type:0|2|15; topic?:string; permission_overwrites?:DiscordChannelOverwrite[] }) => {
  const response = await config.request( `/guilds/${encodeURIComponent(guildId)}/channels`, {
    method:'POST',
    headers:{ authorization:`Bot ${config.botToken}`, 'content-type':'application/json', ...auditHeader(config) },
    body:JSON.stringify(input)
  });
  const channel = await response.json() as { id:string; guild_id:string; name:string; type:number };
  if (!channel.id || !channel.name || channel.guild_id !== guildId || channel.type !== input.type) throw new Error('Channel creation could not be verified. Refresh channels and check Discord before trying again.');
  return channel;
};

export const deleteDiscordChannel = async (config: DiscordChannelClient, guildId:string, channelId:string) => {
  if (!config.botToken) throw new Error('Discord is not configured.');
  const headers = { authorization:`Bot ${config.botToken}` };
  const channel = await (await config.request(`/channels/${encodeURIComponent(channelId)}`,{headers})).json() as {id:string;guild_id:string;type:number};
  if (channel.id !== channelId || channel.guild_id !== guildId || ![0,2,5,15].includes(channel.type)) throw new Error('This channel could not be verified in the connected Discord server. No deletion was attempted.');
  const deleted = await (await config.request(`/channels/${encodeURIComponent(channelId)}`,{
    method:'DELETE', headers:{...headers,...auditHeader(config)}
  })).json() as {id:string};
  if (deleted.id !== channelId) throw new Error('Channel deletion could not be verified. Check Discord before trying again.');
};

export const getDiscordGuild = async (config: DiscordChannelClient, guildId: string): Promise<{ id: string; name: string; icon?: string }> => {
  if (!config.botToken) throw new Error('Discord is not configured');
  const response = await config.request( `/guilds/${encodeURIComponent(guildId)}`, {
    headers: { authorization: `Bot ${config.botToken}` }
  });
  const guild = await response.json() as { id?: string; name?: string; icon?: string };
  if (!guild.id || !guild.name) throw new Error('Discord returned an incomplete server record');
  return { id: guild.id, name: guild.name, icon: guild.icon };
};
