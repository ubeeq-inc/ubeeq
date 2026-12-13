import { randomUUID } from 'node:crypto';
import { resolveUserAgent, type HttpClientOptions } from './connector-credentials.js';

export type TumblrIntegrationOwnership = 'managed' | 'creator_owned';
export type TumblrAuthProtocol = 'oauth2' | 'oauth1';
export type TumblrPostState = 'published' | 'draft' | 'queue' | 'private';
export type TumblrPublicationMode = 'full' | 'selected_assets' | 'announcement';

export interface TumblrConnector {
  id: string;
  tenantId: string;
  userId: string;
  creatorId: string;
  ownership: TumblrIntegrationOwnership;
  authProtocol: TumblrAuthProtocol;
  status: 'pending' | 'connected' | 'expired' | 'revoked' | 'error' | 'disabled';
  tumblrUserId?: string;
  tumblrUserName?: string;
  applicationLabel?: string;
  credentialsEncrypted: Record<string, unknown>;
  scopes?: string[];
  connectedAt?: string;
  lastValidatedAt?: string;
  disconnectedAt?: string;
}

export interface TumblrBlogDestination {
  id: string;
  tenantId: string;
  connectorId: string;
  creatorId: string;
  identifier: string;
  name?: string;
  title?: string;
  url?: string;
  avatarUrl?: string;
  enabled?: boolean;
}

export interface TumblrPostInput {
  type?: 'text' | 'photo' | 'quote' | 'link' | 'chat' | 'audio' | 'video';
  title?: string;
  body?: string;
  caption?: string;
  tags?: string[];
  state?: TumblrPostState;
  sourceUrl?: string;
}

export class TumblrApiError extends Error {
  constructor(message: string, readonly status?: number) {
    super(message);
    this.name = 'TumblrApiError';
  }
}

export class TumblrApiClient {
  private readonly baseUrl: string;

  constructor(
    private readonly credentials: { clientId?: string; clientSecret?: string; redirectUri?: string },
    apiBaseUrl?: string,
    private readonly options?: HttpClientOptions,
    private readonly request: typeof fetch = fetch
  ) {
    this.baseUrl = apiBaseUrl || 'https://api.tumblr.com/v2';
  }

  createAuthorizationUrl(state: string, scopes: string[] = ['basic', 'write', 'offline_access']): string {
    const url = new URL('https://www.tumblr.com/oauth2/authorize');
    url.searchParams.set('client_id', this.credentials.clientId || '');
    url.searchParams.set('response_type', 'code');
    url.searchParams.set('scope', scopes.join(' '));
    url.searchParams.set('state', state);
    url.searchParams.set('redirect_uri', this.credentials.redirectUri || '');
    return url.href;
  }

  async exchangeCode(code: string): Promise<{ accessToken: string; refreshToken?: string; expiresIn?: number; scopes: string[] }> {
    const url = `${this.baseUrl}/oauth2/token`;
    const res = await this.request(url, {
      method: 'POST',
      headers: {
        'Content-Type': 'application/x-www-form-urlencoded',
        'User-Agent': resolveUserAgent(this.options),
      },
      body: new URLSearchParams({
        grant_type: 'authorization_code',
        code,
        client_id: this.credentials.clientId || '',
        client_secret: this.credentials.clientSecret || '',
        redirect_uri: this.credentials.redirectUri || '',
      }).toString(),
    });

    const data = await res.json() as Record<string, unknown>;
    if (!res.ok || typeof data.access_token !== 'string') {
      throw new TumblrApiError(String(data.error_description || data.error || 'Failed to exchange Tumblr authorization code'), res.status);
    }
    return {
      accessToken: data.access_token,
      refreshToken: typeof data.refresh_token === 'string' ? data.refresh_token : undefined,
      expiresIn: Number(data.expires_in) || undefined,
      scopes: typeof data.scope === 'string' ? data.scope.split(/[ ,]+/).filter(Boolean) : [],
    };
  }

  async refreshAccessToken(refreshToken: string): Promise<{ accessToken: string; refreshToken?: string; expiresIn?: number; scopes: string[] }> {
    const url = `${this.baseUrl}/oauth2/token`;
    const res = await this.request(url, {
      method: 'POST',
      headers: {
        'Content-Type': 'application/x-www-form-urlencoded',
        'User-Agent': resolveUserAgent(this.options),
      },
      body: new URLSearchParams({
        grant_type: 'refresh_token',
        refresh_token: refreshToken,
        client_id: this.credentials.clientId || '',
        client_secret: this.credentials.clientSecret || '',
      }).toString(),
    });

    const data = await res.json() as Record<string, unknown>;
    if (!res.ok || typeof data.access_token !== 'string') {
      throw new TumblrApiError(String(data.error_description || 'Failed to refresh Tumblr access token'), res.status);
    }
    return {
      accessToken: data.access_token,
      refreshToken: typeof data.refresh_token === 'string' ? data.refresh_token : undefined,
      expiresIn: Number(data.expires_in) || undefined,
      scopes: typeof data.scope === 'string' ? data.scope.split(/[ ,]+/).filter(Boolean) : [],
    };
  }

  async createPost(blogIdentifier: string, token: string, post: TumblrPostInput): Promise<{ id: string; url?: string }> {
    const url = `${this.baseUrl}/blog/${encodeURIComponent(blogIdentifier)}/posts`;
    const res = await this.request(url, {
      method: 'POST',
      headers: {
        Authorization: `Bearer ${token}`,
        'Content-Type': 'application/json',
        'User-Agent': resolveUserAgent(this.options),
      },
      body: JSON.stringify(post),
    });

    const data = await res.json() as { response?: { id?: string | number; display_avatar?: boolean }; meta?: { status?: number; msg?: string } };
    if (!res.ok || !data.response?.id) {
      throw new TumblrApiError(data.meta?.msg || 'Tumblr post failed', res.status);
    }
    return { id: String(data.response.id) };
  }
}

/** Stable fields used to compare a reviewed Tumblr post with the remote readback. */
export function tumblrPostSnapshot(post: any) {
  return {
    id: String(post.id_string || post.id || ''),
    content: post.content || [],
    layout: post.layout || [],
    tags: post.tags || [],
    state: post.state === 'queued' ? 'queue' : post.state,
    publish_on: post.queued_state === 'scheduled' ? post.publish_on || post.scheduled_publish_time : post.publish_on,
    source_url: post.source_url || '',
    slug: post.slug || '',
    date: post.date,
    interactability_reblog: post.interactability_reblog || 'everyone',
  };
}

export function primaryTumblrMedia(content: readonly any[]) {
  return content.filter(block => ['image', 'video', 'audio'].includes(block.type))
    .map(block => block.type === 'image' ? block.media?.[0] : block.media);
}

export function tumblrContentMedia(content: readonly any[]) {
  return content.flatMap(block => block.type === 'image' ? block.media || []
    : ['video', 'audio'].includes(block.type) ? [block.media] : []);
}

export function buildTumblrEditorDraft(
  npf: ReturnType<typeof tumblrPostSnapshot>,
  publication: { workId: string; status: string; requestSnapshot?: Record<string, unknown> },
) {
  const saved = publication.requestSnapshot || {};
  const intent = saved.editIntent as Record<string, any> | undefined;
  const sourceWorks = saved.sourceWorks as { workId: string }[] | undefined;
  const savedMedia = (saved.renderMedia || saved.media) as { assetId: string }[] | undefined;
  return {
    title: npf.content.find((block: any) => block.type === 'text' && block.subtype === 'heading1')?.text || '',
    description: npf.content.find((block: any) => block.type === 'text' && !block.subtype)?.text || '',
    tags: npf.tags,
    sourceUrl: npf.source_url,
    primary: { label: '', url: '' },
    secondaryLinks: [],
    workIds: sourceWorks?.map(row => row.workId) || [publication.workId],
    selectedAssetIds: (savedMedia || []).map(row => row.assetId),
    slug: npf.slug,
    date: '',
    reblogs: npf.interactability_reblog,
    advanced: false,
    ...intent,
    state: npf.state || publication.status.replace('queued', 'queue'),
    publishOn: typeof npf.publish_on === 'number' ? new Date(npf.publish_on * 1000).toISOString() : npf.publish_on || '',
    content: npf.content,
    layout: npf.layout,
  };
}

export function validateTumblrEditorDraft<
  Work extends { workId: string },
  Asset extends { assetId: string; status: string; deletedAt?: string; replacedByAssetId?: string },
>(
  ctx: { publication: { workId: string }; options: readonly { work: Work; assets: readonly Asset[] }[] },
  raw: unknown,
  { editTags, editUrl, editLinks }: {
    editTags(value: unknown): string[];
    editUrl(value: unknown): string;
    editLinks(value: unknown): { label: string; url: string }[];
  },
) {
  const draft = JSON.parse(JSON.stringify(raw || {}));
  if (Buffer.byteLength(JSON.stringify(draft)) > 250000) throw Error('The edited post is too large.');
  if (typeof draft.title !== 'string' || draft.title.length > 250 || typeof draft.description !== 'string' || draft.description.length > 10000) throw Error('Use a title of up to 250 characters and a description of up to 10,000 characters.');
  const tags = editTags(draft.tags), sourceUrl = editUrl(draft.sourceUrl);
  const secondary = editLinks(draft.secondaryLinks || []);
  const primary = draft.primary?.url ? editLinks([draft.primary])[0] : undefined;
  if (!['draft', 'published', 'queue', 'private'].includes(draft.state)) throw Error('Choose a valid Tumblr post state.');
  if (draft.publishOn && (draft.state !== 'queue' || !Number.isFinite(Date.parse(draft.publishOn)) || Date.parse(draft.publishOn) <= Date.now())) throw Error('A scheduled publication needs a future date and the Tumblr queue state.');
  if (draft.date && (!Number.isFinite(Date.parse(draft.date)) || Date.parse(draft.date) > Date.now())) throw Error('Use a valid backdate in the past.');
  if (!['everyone','noone'].includes(draft.reblogs || 'everyone')) throw Error('Choose who can reblog this post.');
  if (draft.slug && (typeof draft.slug !== 'string' || draft.slug.length > 200 || !/^[\w-]+$/.test(draft.slug))) throw Error('Use a post slug containing letters, numbers, underscores or hyphens.');
  if (!Array.isArray(draft.workIds) || !draft.workIds.length || draft.workIds.length > 100 || new Set(draft.workIds).size !== draft.workIds.length) throw Error('Choose source Works.');
  const rows = [...new Set([ctx.publication.workId,...draft.workIds])].map((id: string) => ctx.options.find(row => row.work.workId === id));
  if (rows.some(row => !row)) throw Error('A source Work is no longer available.');
  const assets = rows.flatMap(row => row!.assets);
  if (!Array.isArray(draft.selectedAssetIds) || new Set(draft.selectedAssetIds).size !== draft.selectedAssetIds.length || draft.selectedAssetIds.some((id: string) => !assets.some(asset => asset.assetId === id && asset.status === 'ready' && !asset.deletedAt && !asset.replacedByAssetId))) throw Error('Select available media belonging to the chosen Works.');
  const work = rows[0]!.work;
  const mode = draft.selectedAssetIds.length ? 'selected_assets' as const : 'announcement' as const;
  return { draft, tags, sourceUrl, secondary, primary, rows, assets, work, mode };
}

type TumblrEditMediaReceipt = {
  identifier?: string; url?: string; assetId?: string; checksumSha256?: string; objectKey?: string;
};

export function prepareTumblrEditContent<Post extends { content: any[]; layout: any[] }>(
  generated: Post,
  draft: Record<string, any>,
  {
    tags, sourceUrl, primary, secondary, renderMedia, previousMedia, remoteContent, selectedContent, mediaLimit, editUrl,
  }: {
    tags: string[];
    sourceUrl: string;
    primary?: { label: string; url: string };
    secondary: readonly { label: string; url: string }[];
    renderMedia: readonly TumblrEditMediaReceipt[];
    previousMedia: readonly TumblrEditMediaReceipt[];
    remoteContent: readonly any[];
    selectedContent: readonly any[];
    mediaLimit: number;
    editUrl(value: unknown, optional: boolean): string;
  },
) {
  const remoteMedia = primaryTumblrMedia(remoteContent);
  if (!draft.advanced) for (const block of generated.content) {
    if (!('media' in block)) continue;
    const media = block.type === 'image' ? block.media : [block.media];
    for (const [index, item] of media.entries()) {
      const fresh = renderMedia.find(row => row.identifier === item.identifier || row.url === item.url);
      const oldIndex = fresh ? previousMedia.findIndex(old => old.assetId === fresh.assetId && old.checksumSha256 === fresh.checksumSha256 && old.objectKey === fresh.objectKey && old.url === fresh.url) : -1;
      const retained = oldIndex >= 0 ? remoteMedia[oldIndex] : undefined;
      if (retained?.url) {
        if (block.type === 'image') block.media[index] = retained;
        else block.media = retained;
      }
    }
  }
  if (primary) generated.content.push({ type:'link', title:primary.label, url:primary.url });
  for (const link of secondary) generated.content.push({ type:'text', text:link.label, formatting:[{type:'link',start:0,end:Array.from(link.label).length,url:link.url}] });
  if (draft.advanced) {
    if (!Array.isArray(draft.content) || !draft.content.length || draft.content.length > 200 || !Array.isArray(draft.layout)) throw Error('Advanced editing requires content blocks and a layout array.');
    const permitted = new Set([...tumblrContentMedia(remoteContent), ...tumblrContentMedia(selectedContent)].map((media: any) => media && (media.identifier || media.url)));
    for (const block of draft.content) {
      if (!block || !['text','image','video','audio','link'].includes(block.type)) throw Error('Unsupported Tumblr content block.');
      if (block.type === 'text' && (typeof block.text !== 'string' || block.text.length > 10000)) throw Error('Invalid text block.');
      if (block.type === 'link') editUrl(block.url, false);
      if (block.formatting) for (const format of block.formatting) {
        if (!Number.isSafeInteger(format.start) || !Number.isSafeInteger(format.end) || format.start < 0 || format.end < format.start || format.end > Array.from(block.text || '').length) throw Error('Invalid text formatting range.');
        if (format.type === 'link') editUrl(format.url, false);
      }
    }
    const media = tumblrContentMedia(draft.content);
    if (media.length > Math.min(mediaLimit, 30) || media.some((item: any) => !item || !permitted.has(item.identifier || item.url))) throw Error('Advanced media must be retained from this post or selected from owned Work assets.');
    generated.content = draft.content; generated.layout = draft.layout;
  } else generated.layout = [{type:'rows',display:generated.content.map((_, index) => ({blocks:[index]}))}];
  return { ...generated, tags, state: draft.state, source_url:sourceUrl,
    ...(draft.publishOn ? {publish_on:new Date(draft.publishOn).toISOString()} : {}), slug:draft.slug || '', ...(draft.date ? {date:new Date(draft.date).toISOString()} : {}), interactability_reblog:draft.reblogs || 'everyone' };
}

export function tumblrEditContentForUpload<Post extends { content: any[] }>(post: Post, remoteContent: readonly any[]): Post {
  const remoteMedia = tumblrContentMedia(remoteContent);
  return {
    ...post,
    content: post.content.filter(block => tumblrContentMedia([block])
      .every(media => !media.url || !remoteMedia.some(old => old.url === media.url))),
  };
}

function tumblrComparableEditContent(content: readonly any[]) {
  return content.map(block => ({
    type: block.type, text: block.text, title: block.title, url: block.url,
    description: block.description, subtype: block.subtype, alt_text: block.alt_text,
    formatting: block.formatting,
  }));
}

export function verifyTumblrEditReadback(
  postId: string,
  expected: { content: readonly any[]; state: string; tags: readonly string[] },
  remote: ReturnType<typeof tumblrPostSnapshot>,
  previousContent: readonly any[],
  fingerprint: (value: unknown) => string,
) {
  const expectedMedia = primaryTumblrMedia(expected.content);
  const actualMedia = primaryTumblrMedia(remote.content);
  const oldMedia = primaryTumblrMedia(previousContent);
  if (expectedMedia.length !== actualMedia.length || expectedMedia.some((media, index) => {
    const actual = actualMedia[index];
    if (!actual || (!actual.url && actual.identifier !== media.identifier)) return true;
    if (media.url && oldMedia.some(old => old?.url === media.url)) return actual.url !== media.url;
    return media.url && actual.url !== media.url && oldMedia.some(old => old?.url === actual.url);
  })) {
    throw Error('Tumblr did not confirm the reviewed media replacement or ordering.');
  }
  if (remote.id !== postId || (remote.state && remote.state !== expected.state) ||
      fingerprint(remote.tags) !== fingerprint(expected.tags) ||
      fingerprint(tumblrComparableEditContent(remote.content)) !== fingerprint(tumblrComparableEditContent(expected.content))) {
    throw Error('Tumblr did not confirm the requested post state.');
  }
}

export async function executeReviewedTumblrEdit<Post extends {
  content: readonly any[]; state: string; tags: readonly string[];
}>(
  input: {
    postId: string;
    expected: Post;
    previousContent: readonly any[];
    reviewedRemoteHash: string;
  },
  host: {
    authorize(): Promise<boolean>;
    read(): Promise<unknown>;
    write(post: Post): Promise<unknown>;
    markAttempted(): void;
  },
  fingerprint: (value: unknown) => string,
) {
  if (!await host.authorize()) throw Error('Publishing access changed before applying this edit.');
  const latest = tumblrPostSnapshot(await host.read());
  if (fingerprint(latest) !== input.reviewedRemoteHash) {
    throw Error('The Tumblr post changed after review. Review it again.');
  }

  host.markAttempted();
  await host.write(input.expected);
  const remote = tumblrPostSnapshot(await host.read());
  verifyTumblrEditReadback(input.postId, input.expected, remote, input.previousContent, fingerprint);
  return remote;
}

export async function reconcileTumblrEdit<Row extends {
  updatedAt?: string;
  editRevision?: number;
  editOperation?: { state: string; startedAt: string };
  responseSnapshot?: Record<string, unknown>;
}>(
  row: Row,
  remote: ReturnType<typeof tumblrPostSnapshot>,
  confirmed: unknown,
  replace: (previous: Row, next: Row) => Promise<boolean>,
) {
  if (confirmed !== true) return { status: 400, message: 'Confirm that the current remote post was checked.' } as const;
  const operation = row.editOperation;
  const now = new Date();
  if (operation?.state === 'applying' && now.getTime() - Date.parse(row.updatedAt || operation.startedAt) < 10 * 60 * 1000) {
    return { status: 409, message: 'The edit may still be running. Wait ten minutes before reconciling an interrupted edit.' } as const;
  }
  if (!operation) return { reconciled: true } as const;
  const timestamp = now.toISOString();
  const next = {
    ...row,
    editRevision: (row.editRevision || 0) + 1,
    editOperation: {
      ...operation, state: 'failed' as const, finishedAt: timestamp,
      message: 'Current remote content reloaded. Review the next edit before applying.',
    },
    responseSnapshot: { ...row.responseSnapshot, remote },
    updatedAt: timestamp,
  };
  if (!await replace(row, next)) return { status: 409, message: 'The publication changed. Reload it again.' } as const;
  return { reconciled: true } as const;
}

export function buildTumblrEditReceipt<
  Row extends { editRevision: number },
  Candidate extends {
    workId: string; mode: string; selectedAssetIds?: string[]; requestSnapshot?: Record<string, unknown>;
  },
  Operation extends object,
  State extends string,
>(
  saved: Row,
  candidate: Candidate,
  operation: Operation,
  post: { state: State },
  remote: ReturnType<typeof tumblrPostSnapshot>,
  previousResponse?: Record<string, unknown>,
) {
  const timestamp = new Date().toISOString();
  return {
    ...saved,
    workId: candidate.workId,
    mode: candidate.mode as Candidate['mode'],
    selectedAssetIds: candidate.selectedAssetIds,
    status: post.state === 'queue' ? 'queued' as const : post.state,
    requestSnapshot: { ...candidate.requestSnapshot, npf: post },
    responseSnapshot: { ...previousResponse, remote },
    editRevision: saved.editRevision + 1,
    editOperation: { ...operation, state: 'complete' as const, finishedAt: timestamp, completed: [remote.id] },
    updatedAt: timestamp,
  };
}

export function describeTumblrEditFailure<Row extends { editRevision: number }, Operation extends object>(
  saved: Row,
  operation: Operation,
  errorMessage: string,
  uncertain: boolean,
) {
  const timestamp = new Date().toISOString();
  return {
    next: {
      ...saved,
      editRevision: saved.editRevision + 1,
      editOperation: {
        ...operation, state: uncertain ? 'uncertain' as const : 'failed' as const,
        finishedAt: timestamp, message: errorMessage,
      },
      updatedAt: timestamp,
    },
    status: uncertain ? 502 as const : 409 as const,
    message: uncertain ? 'The Tumblr edit could not be fully verified. Reload the remote post and review before retrying.' : errorMessage,
  };
}

export function reviewTumblrEdit<Remote, Proposed>(
  publication: unknown,
  requestSnapshot: { sourceWorks?: unknown; renderMedia?: unknown; publishingImages?: unknown } | undefined,
  remote: Remote,
  proposed: Proposed,
  draft: unknown,
  hash: (value: unknown) => string,
) {
  const local = {
    publication,
    sources: requestSnapshot?.sourceWorks,
    media: requestSnapshot?.renderMedia,
    publishingImages: requestSnapshot?.publishingImages,
  };
  const remoteHash = hash(remote);
  return { remote, proposed, remoteHash, fingerprint: hash({ local, remoteHash, proposed, draft }) };
}

export async function reserveTumblrEdit<Row extends { editRevision?: number }>(
  row: Row,
  draft: Record<string, unknown>,
  replace: (previous: Row, next: Row) => Promise<boolean>,
) {
  const timestamp = new Date().toISOString();
  const operation = {
    id: randomUUID(), state: 'applying' as const, startedAt: timestamp, completed: [] as string[], draft,
  };
  const saved = {
    ...row, editRevision: (row.editRevision || 0) + 1,
    editOperation: structuredClone(operation), updatedAt: timestamp,
  };
  if (!await replace(row, saved)) return undefined;
  return { operation, saved };
}

function isDeliveredTumblrPublication<Publication extends { tumblrPostId?: string; status: string }>(
  publication: Publication,
): publication is Publication & { tumblrPostId: string } {
  return Boolean(publication.tumblrPostId) && ['published', 'queued', 'draft', 'private'].includes(publication.status);
}

export async function listTumblrEditorPublications<
  Work extends { workId: string },
  Publication extends { creatorId: string; connectorId: string; destinationId: string; tumblrPostId?: string; status: string },
>(
  input: { creatorId: string; connectorId?: unknown; destinationId?: unknown },
  host: {
    actorAllowed(creatorId: string): Promise<boolean>;
    listWorks(creatorId: string): Promise<readonly Work[]>;
    listPublications(workId: string): Promise<readonly Publication[]>;
  },
) {
  const { creatorId, connectorId, destinationId } = input;
  if (!await host.actorAllowed(creatorId)) return undefined;
  const works = await host.listWorks(creatorId);
  const rows = (await Promise.all(works.map(work => host.listPublications(work.workId)))).flat();
  const publications = rows.filter(row => row.creatorId === creatorId &&
    (!connectorId || row.connectorId === connectorId) && (!destinationId || row.destinationId === destinationId) &&
    isDeliveredTumblrPublication(row),
  );
  return { works, publications };
}

export async function loadTumblrEditorContext<
  Publication extends {
    workId: string; creatorId: string; destinationId: string; connectorId: string;
    tumblrPostId?: string; status: string; remoteLifecycle?: { state: string };
  },
  Destination extends { creatorId: string; connectorId: string; identifier: string },
  Session extends {
    connector: { creatorId: string };
    grant: { scopes: readonly string[]; accessToken: string };
    client: { getPost(blog: string, postId: string, token: string): Promise<unknown> };
  },
  Work extends { workId: string; status: string; deletedAt?: string; archivedAt?: string },
  Asset,
>(
  reference: { publicationId: string; workId: string },
  host: {
    getPublication(id: string): Promise<Publication | null | undefined>;
    actorAllowed(creatorId: string): Promise<boolean>;
    getDestination(id: string): Promise<Destination | null | undefined>;
    getSession(connectorId: string): Promise<Session>;
    listWorks(creatorId: string): Promise<readonly Work[]>;
    listAssets(workId: string): Promise<Asset[]>;
  },
) {
  const publication = await host.getPublication(reference.publicationId);
  if (!publication || publication.workId !== reference.workId || !await host.actorAllowed(publication.creatorId)) {
    throw Object.assign(Error('Tumblr publication not found.'), { status: 404 });
  }
  if (['removing', 'removed'].includes(publication.remoteLifecycle?.state || '')) {
    throw Object.assign(Error('This publication is being removed or has already been removed.'), { status: 409 });
  }
  if (!isDeliveredTumblrPublication(publication)) {
    throw Error('Wait for delivery before editing this Tumblr post.');
  }
  const destination = await host.getDestination(publication.destinationId);
  if (!destination || destination.creatorId !== publication.creatorId || destination.connectorId !== publication.connectorId) {
    throw Error('The Tumblr destination is unavailable.');
  }
  const session = await host.getSession(publication.connectorId);
  if (session.connector.creatorId !== publication.creatorId) throw Error('The Tumblr account does not belong to this Creator Identity.');
  if (!session.grant.scopes.includes('write')) throw Error('Reauthorize this Tumblr connection with permission to edit posts.');

  const remote = tumblrPostSnapshot(await session.client.getPost(destination.identifier, publication.tumblrPostId, session.grant.accessToken));
  if (remote.id !== publication.tumblrPostId) throw Error('Tumblr returned a different post.');
  const works = (await host.listWorks(publication.creatorId)).filter(work =>
    !work.deletedAt && !work.archivedAt && !['deleted', 'archived'].includes(work.status),
  );
  const options = await Promise.all(works.map(async work => ({ work, assets: await host.listAssets(work.workId) })));
  return { publication, destination, ...session, remote, options };
}

export async function prepareTumblrEditCandidate<
  Publication extends { requestSnapshot?: Record<string, unknown> },
  Post extends { content: any[] },
  Media extends readonly unknown[],
>(
  publication: Publication,
  draft: Record<string, any>,
  npf: Post,
  remoteContent: readonly any[],
  input: {
    userId: string;
    mode: 'selected_assets' | 'announcement';
    sources: readonly { workId: string; revision: number }[];
    renderMedia: Media;
  },
  host: {
    policyAllows(declarations: any): boolean;
    prepareImages(post: Post): Promise<unknown>;
    snapshotMedia(post: Post): Media;
    getEffectiveMetadata(): Promise<{ title: string; description?: string; destinationMetadataRevision?: string } | undefined>;
    admit(candidate: Publication & { mode: 'selected_assets' | 'announcement'; selectedAssetIds: string[] }): Promise<boolean>;
  },
) {
  const declarations = draft.declarations || publication.requestSnapshot?.declarations || {};
  if (!host.policyAllows(declarations)) throw Error('This edit is not permitted by the Tumblr content policy.');

  const ownedOnly = tumblrEditContentForUpload(npf, remoteContent);
  const publishingImages = await host.prepareImages(ownedOnly);
  const manifest = host.snapshotMedia(ownedOnly);
  const effective = await host.getEffectiveMetadata();
  const metadataRevision = effective && draft.title === effective.title && draft.description === (effective.description || '')
    ? effective.destinationMetadataRevision : publication.requestSnapshot?.destinationMetadataRevision;
  const candidate = {
    ...publication,
    mode: input.mode,
    selectedAssetIds: draft.selectedAssetIds as string[],
    requestSnapshot: {
      ...publication.requestSnapshot,
      destinationMetadataRevision: metadataRevision,
      sourceCollectionId: undefined,
      requestedByUserId: input.userId,
      sourceWorks: input.sources,
      declarations,
      npf: ownedOnly,
      publishingImages,
      media: manifest,
      renderMedia: input.renderMedia,
      editIntent: draft,
    },
  };
  if (!await host.admit(candidate)) throw Error('Current permissions, source Works or media do not permit this edit.');
  return { draft, npf, candidate, manifest, sourceWorkIds: input.sources.map(source => source.workId) };
}

export type TumblrDestinationEligibility = 'allowed_managed' | 'creator_owned_required' | 'platform_ineligible';

export interface TumblrContentDeclarations {
  matureThemes?: boolean;
  nudity?: boolean;
  sexuallyExplicit?: boolean;
  graphicViolence?: boolean;
  disturbingImagery?: boolean;
  politicalContent?: boolean;
  aiGenerated?: boolean;
  aiAssisted?: boolean;
  sensitiveTopic?: boolean;
}

export interface TumblrPolicyRule {
  id: string;
  source: 'tumblr_api' | 'managed_connector';
  declaration: keyof TumblrContentDeclarations;
  effect: Exclude<TumblrDestinationEligibility, 'allowed_managed'>;
  message: string;
}

export interface TumblrEligibilityDecision {
  eligibility: TumblrDestinationEligibility;
  allowed: boolean;
  reasons: Array<{ ruleId: string; source: TumblrPolicyRule['source']; message: string }>;
}

/** Policy is supplied by deployment configuration instead of freezing Tumblr rules in code. */
export const evaluateTumblrEligibility = (
  declarations: TumblrContentDeclarations,
  ownership: TumblrIntegrationOwnership,
  rules: TumblrPolicyRule[]
): TumblrEligibilityDecision => {
  const matching = rules.filter((rule) => declarations[rule.declaration] === true);
  const platformRules = matching.filter((rule) => rule.effect === 'platform_ineligible');
  const managedRules = matching.filter((rule) => rule.effect === 'creator_owned_required');
  const eligibility: TumblrDestinationEligibility = platformRules.length
    ? 'platform_ineligible'
    : managedRules.length
      ? 'creator_owned_required'
      : 'allowed_managed';
  return {
    eligibility,
    allowed: eligibility === 'allowed_managed' || (eligibility === 'creator_owned_required' && ownership === 'creator_owned'),
    reasons: (platformRules.length ? platformRules : managedRules).map(({ id, source, message }) => ({ ruleId: id, source, message }))
  };
};
