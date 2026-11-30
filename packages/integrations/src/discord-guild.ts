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
