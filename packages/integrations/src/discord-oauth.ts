type DiscordOAuthConfig = {
  discordClientId?: string;
  discordClientSecret?: string;
  discordOAuthRedirectUri?: string;
};

type DiscordRequest = (path: string, init: RequestInit) => Promise<Response>;

export function buildDiscordGuildAuthorizeUrl(config: DiscordOAuthConfig, state: string, permissions: number): string {
  if (!config.discordClientId || !config.discordOAuthRedirectUri) throw new Error('Discord is not configured');
  const url = new URL('https://discord.com/oauth2/authorize');
  url.search = new URLSearchParams({
    client_id: config.discordClientId,
    redirect_uri: config.discordOAuthRedirectUri,
    response_type: 'code',
    scope: 'identify guilds bot applications.commands',
    integration_type: '0',
    disable_guild_select: 'false',
    permissions: String(permissions),
    state,
  }).toString();
  return url.toString();
}

export async function readDiscordOAuthUser(accessToken: string, request: DiscordRequest): Promise<{ id: string }> {
  if (!accessToken) throw new Error('Discord did not return an account authorization token.');
  const response = await request('/users/@me', { headers: { authorization: 'Bearer ' + accessToken } });
  const user = await response.json() as { id?: string; bot?: boolean } | null;
  if (!user?.id || !/^\d{17,20}$/.test(user.id) || user.bot) {
    throw new Error('Discord did not verify a personal account. Reconnect your Discord account.');
  }
  return { id: user.id };
}

export async function exchangeDiscordOAuthCode(config: DiscordOAuthConfig, code: string, request: DiscordRequest) {
  if (!config.discordClientId || !config.discordClientSecret || !config.discordOAuthRedirectUri) {
    throw new Error('Discord is not configured');
  }
  const body = new URLSearchParams({
    client_id: config.discordClientId,
    client_secret: config.discordClientSecret,
    grant_type: 'authorization_code',
    code,
    redirect_uri: config.discordOAuthRedirectUri,
  });
  const response = await request('/oauth2/token', {
    method: 'POST', headers: { 'content-type': 'application/x-www-form-urlencoded' }, body,
  });
  return response.json() as Promise<{
    access_token: string; token_type: string; guild?: { id?: string; name?: string }; guild_id?: string;
  }>;
}
