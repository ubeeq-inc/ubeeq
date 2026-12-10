import { createMultipartStream, type MultipartFile } from './multipart-stream.js';
import type { TumblrNpfPost } from './tumblr-npf.js';

export interface TumblrApplicationCredentials { clientId: string; clientSecret: string; redirectUri: string }

export class TumblrNpfApiClient {
  constructor(
    private readonly credentials: TumblrApplicationCredentials,
    private readonly apiBaseUrl = 'https://api.tumblr.com',
    private readonly requestFetch:typeof fetch=fetch
  ) {}

  authorizationUrl(state: string): string {
    const url = new URL('https://www.tumblr.com/oauth2/authorize');
    url.search = new URLSearchParams({ client_id: this.credentials.clientId, response_type: 'code', scope: 'basic write offline_access', redirect_uri: this.credentials.redirectUri, state }).toString();
    return url.toString();
  }

  async exchangeCode(code: string): Promise<{ accessToken: string; refreshToken?: string; expiresIn?: number; scopes: string[] }> {
    const response = await this.requestFetch(`${this.apiBaseUrl}/v2/oauth2/token`, {
      method: 'POST', redirect: 'error', signal: AbortSignal.timeout(15_000), headers: { 'content-type': 'application/x-www-form-urlencoded' },
      body: new URLSearchParams({ grant_type: 'authorization_code', code, client_id: this.credentials.clientId, client_secret: this.credentials.clientSecret, redirect_uri: this.credentials.redirectUri })
    });
    const body = await this.response(response) as Record<string, unknown>;
    if (typeof body.access_token !== 'string') throw new Error('Tumblr did not return an access token.');
    return { accessToken: body.access_token, ...(typeof body.refresh_token === 'string' ? { refreshToken: body.refresh_token } : {}), ...(typeof body.expires_in === 'number' ? { expiresIn: body.expires_in } : {}), scopes: typeof body.scope === 'string' ? body.scope.split(/\s+/) : [] };
  }

  async refreshAccessToken(refreshToken: string): Promise<{ accessToken: string; refreshToken?: string; expiresIn?: number; scopes: string[] }> {
    const response = await this.requestFetch(`${this.apiBaseUrl}/v2/oauth2/token`, {
      method: 'POST', redirect: 'error', signal: AbortSignal.timeout(15_000), headers: { 'content-type': 'application/x-www-form-urlencoded' },
      body: new URLSearchParams({ grant_type: 'refresh_token', refresh_token: refreshToken, client_id: this.credentials.clientId, client_secret: this.credentials.clientSecret })
    });
    const body = await this.response(response) as Record<string, unknown>;
    if (typeof body.access_token !== 'string') throw new Error('Tumblr did not return a refreshed access token.');
    return { accessToken: body.access_token, ...(typeof body.refresh_token === 'string' ? { refreshToken: body.refresh_token } : {}), ...(typeof body.expires_in === 'number' ? { expiresIn: body.expires_in } : {}), scopes: typeof body.scope === 'string' ? body.scope.split(/\s+/) : [] };
  }

  async userInfo(accessToken: string): Promise<Record<string, unknown>> { return this.get('/v2/user/info', accessToken); }

  async createPost(blogIdentifier: string, post: TumblrNpfPost, accessToken: string, files: readonly MultipartFile[] = []): Promise<Record<string, unknown>> {
    return this.request(`/v2/blog/${encodeURIComponent(blogIdentifier)}/posts`, accessToken, 'POST', { ...post, tags: post.tags.join(',') }, files);
  }

  async getPost(blogIdentifier: string, postId: string, accessToken: string): Promise<Record<string, unknown>> {
    return this.get(`/v2/blog/${encodeURIComponent(blogIdentifier)}/posts/${encodeURIComponent(postId)}`, accessToken);
  }

  async updatePost(blogIdentifier: string, postId: string, post: TumblrNpfPost, accessToken: string, files: readonly MultipartFile[] = []): Promise<Record<string, unknown>> {
    return this.request(`/v2/blog/${encodeURIComponent(blogIdentifier)}/posts/${encodeURIComponent(postId)}`, accessToken, 'PUT', { ...post, tags: post.tags.join(',') }, files);
  }

  async deletePost(blogIdentifier: string, postId: string, accessToken: string): Promise<void> {
    await this.request(`/v2/blog/${encodeURIComponent(blogIdentifier)}/post/delete`, accessToken, 'POST', { id: postId });
  }

  private get(path: string, token: string) { return this.request(path, token, 'GET'); }
  private async request(path: string, token: string, method: string, body?: unknown, files: readonly MultipartFile[] = []): Promise<Record<string, unknown>> {
    const multipart = files.length ? createMultipartStream([['json', JSON.stringify(body), 'application/json']], files) : undefined;
    try {
      const response = await this.requestFetch(`${this.apiBaseUrl}${path}`, { method, redirect: 'error', signal: AbortSignal.timeout(path === '/v2/user/info' ? 15_000 : 240_000),
        headers: { authorization: `Bearer ${token}`, ...(body ? { 'content-type': multipart?.contentType || 'application/json' } : {}) },
        ...(multipart ? { body: multipart.body, duplex: 'half' } : body ? { body: JSON.stringify(body) } : {}) } as RequestInit);
      return await this.response(response) as Record<string, unknown>;
    } finally { multipart?.dispose(); }
  }
  private async response(response: Response): Promise<unknown> {
    const payload = await response.json().catch(() => ({})) as Record<string, unknown>;
    if (!response.ok) {
      const meta = payload.meta && typeof payload.meta === 'object' ? payload.meta as Record<string, unknown> : {};
      const message = typeof meta.msg === 'string' ? meta.msg : typeof payload.error_description === 'string' ? payload.error_description : `Tumblr API request failed (${response.status}).`;
      const retryAfter = Number(response.headers.get('retry-after'));
      throw new TumblrNpfApiError(message, response.status, Number.isFinite(retryAfter) && retryAfter > 0 ? retryAfter : undefined);
    }
    return payload.response ?? payload;
  }
}

export type TumblrPublishErrorType = 'auth' | 'permission' | 'rate_limit' | 'validation' | 'policy' | 'media' | 'platform' | 'network' | 'unknown';

export class TumblrNpfApiError extends Error {
  readonly errorType: TumblrPublishErrorType;
  readonly retryable: boolean;
  constructor(message: string, readonly status: number, readonly retryAfterSeconds?: number) {
    super(message);
    this.errorType = status === 401 ? 'auth' : status === 403 ? 'permission' : status === 429 ? 'rate_limit' : status >= 400 && status < 500 ? 'validation' : 'platform';
    this.retryable = status === 429 || status >= 500;
  }
}

export function refreshedTumblrGrant(
  current: { refreshToken?: string; scopes: string[] },
  refreshed: { accessToken: string; refreshToken?: string; expiresIn?: number; scopes: string[] },
  fallbackScopes = current.scopes,
) {
  return {
    accessToken: refreshed.accessToken,
    refreshToken: refreshed.refreshToken || current.refreshToken,
    scopes: refreshed.scopes.length ? refreshed.scopes : fallbackScopes,
    ...(refreshed.expiresIn ? { expiresAt: new Date(Date.now() + refreshed.expiresIn * 1000).toISOString() } : {}),
  };
}

type TumblrSessionGrant = { accessToken: string; refreshToken?: string; expiresAt?: string; scopes: string[] };

export async function resolveTumblrSession<
  Connector extends { status: string },
  Client extends Pick<TumblrNpfApiClient, 'refreshAccessToken'>,
>(
  host: {
    loadConnector(): Promise<Connector | null | undefined>;
    createClient(connector: Connector): Client;
    readGrant(connector: Connector): TumblrSessionGrant;
    withRefresh(connector: Connector, refresh: (current: Connector) => Promise<TumblrSessionGrant>): Promise<TumblrSessionGrant>;
    persistGrant(connector: Connector, grant: TumblrSessionGrant): Promise<void>;
  },
) {
  let connector = await host.loadConnector();
  if (!connector || connector.status !== 'connected') throw Error('This Tumblr account is disconnected.');
  let client = host.createClient(connector);
  let grant = host.readGrant(connector);
  if (grant.expiresAt && Date.parse(grant.expiresAt) <= Date.now() + 60_000) {
    grant = await host.withRefresh(connector, async current => {
      const value = host.readGrant(current);
      if (!value.expiresAt || Date.parse(value.expiresAt) > Date.now() + 60_000) return value;
      if (!value.refreshToken) throw Error('Tumblr authorization expired. Reauthorize this connection.');
      const refreshed = await host.createClient(current).refreshAccessToken(value.refreshToken);
      const next = refreshedTumblrGrant(value, refreshed);
      await host.persistGrant(current, next);
      return next;
    });
    connector = await host.loadConnector();
    if (!connector || connector.status !== 'connected') throw Error('This Tumblr account is disconnected.');
    client = host.createClient(connector);
  }
  return { connector, grant, client };
}

export async function resolveTumblrPublishingGrant<Connector>(
  connector: Connector,
  host: {
    readGrant(connector: Connector): TumblrSessionGrant;
    withRefresh(connector: Connector, refresh: (current: Connector) => Promise<TumblrSessionGrant>): Promise<TumblrSessionGrant>;
    rotate(token: string): ReturnType<TumblrNpfApiClient['refreshAccessToken']>;
    persistGrant(connector: Connector, grant: TumblrSessionGrant): Promise<void>;
  },
) {
  const isUsable = (grant: TumblrSessionGrant) =>
    !grant.expiresAt || Date.parse(grant.expiresAt) > Date.now() + 60_000;
  const grant = host.readGrant(connector);
  if (isUsable(grant)) return grant;

  return host.withRefresh(connector, async current => {
    const currentGrant = host.readGrant(current);
    if (isUsable(currentGrant)) return currentGrant;
    if (!currentGrant.refreshToken) throw new TumblrNpfApiError('Tumblr authorization has expired and cannot be refreshed.', 401);
    const refreshed = await host.rotate(currentGrant.refreshToken);
    const next = { expiresAt: undefined, ...refreshedTumblrGrant(currentGrant, refreshed, grant.scopes) };
    await host.persistGrant(current, next);
    return next;
  });
}

export function classifyTumblrDeliveryFailure(
  error: unknown,
  apiError: Pick<TumblrNpfApiError, 'status' | 'retryable' | 'errorType'> | undefined,
  createAttempted: boolean,
  conservativeDelivery?: boolean,
) {
  const uncertain = Boolean(conservativeDelivery !== false && createAttempted && (!apiError || apiError.status >= 500));
  const retryable = !uncertain && (apiError?.retryable || error instanceof TypeError);
  const errorType = uncertain ? 'delivery_uncertain' : apiError?.errorType || (error instanceof TypeError ? 'network' : 'unknown');
  return { uncertain, retryable, errorType };
}

export function tumblrPublishRetryDelay(baseSeconds: number, attempt: number, retryAfterSeconds?: number) {
  return Math.min(3600, retryAfterSeconds || baseSeconds * (2 ** Math.max(0, attempt - 1)));
}

function remoteResult(payload: Record<string, unknown>) {
  const id = typeof payload.id_string === 'string' ? payload.id_string : typeof payload.id === 'string' || typeof payload.id === 'number' ? String(payload.id) : '';
  if (!id) throw new Error('Tumblr did not return a post ID.');
  const url = typeof payload.post_url === 'string' ? payload.post_url : typeof payload.url === 'string' ? payload.url : undefined;
  return { id, url };
}

export function tumblrDeliveryRecord(payload: Record<string, unknown>, state: TumblrNpfPost['state']) {
  const result = remoteResult(payload);
  const now = new Date().toISOString();
  const status = state === 'queue' ? 'queued' : state === 'draft' ? 'draft' : state === 'private' ? 'private' : 'published';
  return {
    status: status as 'queued' | 'draft' | 'private' | 'published',
    tumblrPostId: result.id,
    tumblrPostUrl: result.url,
    tumblrReviewUrl: status === 'draft' ? `https://www.tumblr.com/edit/${encodeURIComponent(result.id)}` : undefined,
    responseSnapshot: { postId: result.id, postUrl: result.url },
    publishedAt: status === 'published' ? now : undefined,
    updatedAt: now,
  };
}
