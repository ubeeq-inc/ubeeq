import { createHash, randomUUID } from 'node:crypto';
import { renderCanonicalWorkToTumblrV1, type TumblrNpfPost } from './tumblr-npf.js';
import type { TumblrBlogDestination, TumblrPostState, TumblrPublicationMode } from './tumblr.js';

const text = (value: unknown) => typeof value === 'string' ? value.trim() : '';
export const parseTumblrIdentity = (payload: Record<string, unknown>) => {
  const user = payload.user && typeof payload.user === 'object' ? payload.user as Record<string, unknown> : payload;
  const name = text(user.name);
  if (!name) throw new Error('Tumblr account identity response was incomplete.');
  const blogs = Array.isArray(user.blogs) ? user.blogs.filter((blog): blog is Record<string, unknown> => Boolean(blog) && typeof blog === 'object') : [];
  return { name, id: text(user.uuid) || name, blogs };
};

export function tumblrPublicationRouteOptions(
  input: { mode?: unknown; state?: unknown } | undefined,
  defaults: { publicationMode?: TumblrPublicationMode; postState?: TumblrPostState }
) {
  const mode = (['full', 'selected_assets', 'announcement'].includes(input?.mode as string)
    ? input?.mode : defaults.publicationMode || 'full') as TumblrPublicationMode;
  const state = (['published', 'draft', 'queue', 'private'].includes(input?.state as string)
    ? input?.state : defaults.postState || 'published') as TumblrPostState;
  return { mode, state };
}

type RenderInput = Parameters<typeof renderCanonicalWorkToTumblrV1>[0];
type RouteMediaInput = {
  selectedAssetIds?: unknown; tags?: unknown; includeTitle?: unknown;
  includeDescription?: unknown; includeSourceLink?: unknown;
};
type RouteMediaDefaults = {
  includeWorkTitle?: boolean; includeDescription?: boolean; includeSourceLink?: boolean;
  includeTags?: boolean; appendDefaultTags?: string[];
};

export async function prepareTumblrWorkRouteMedia<I>(
  base: Pick<RenderInput, 'work' | 'assets' | 'mode' | 'state' | 'canonicalUrl' | 'maxMediaBlocks'>,
  input: RouteMediaInput | undefined,
  defaults: RouteMediaDefaults,
  prepare: (npf: ReturnType<typeof renderCanonicalWorkToTumblrV1>, selectedAssetIds?: string[]) => Promise<I[] | undefined> | undefined
) {
  const selectedAssetIds = Array.isArray(input?.selectedAssetIds) ? input.selectedAssetIds.map(text).filter(Boolean) : undefined;
  const npf = renderCanonicalWorkToTumblrV1({
    ...base,
    selectedAssetIds,
    includeTitle: typeof input?.includeTitle === 'boolean' ? input.includeTitle : defaults.includeWorkTitle,
    includeDescription: typeof input?.includeDescription === 'boolean' ? input.includeDescription : defaults.includeDescription,
    includeSourceLink: typeof input?.includeSourceLink === 'boolean' ? input.includeSourceLink : defaults.includeSourceLink,
    tags: Array.isArray(input?.tags) ? input.tags.map(text).filter(Boolean)
      : defaults.includeTags === false ? [] : [...base.work.tags, ...(defaults.appendDefaultTags || [])],
  });
  const publishingImages = await prepare(npf, selectedAssetIds) || [];
  return { npf, selectedAssetIds, publishingImages };
}

type TumblrTokenResponse = { accessToken: string; refreshToken?: string; scopes: string[]; expiresIn?: number };

export function tumblrAuthorizationGrant(
  tokens: TumblrTokenResponse,
  previous?: { refreshToken?: string; scopes: string[] }
) {
  const refreshToken = tokens.refreshToken || previous?.refreshToken;
  return {
    accessToken: tokens.accessToken,
    ...(refreshToken ? { refreshToken } : {}),
    ...(tokens.expiresIn ? { expiresAt: new Date(Date.now() + tokens.expiresIn * 1000).toISOString() } : {}),
    scopes: tokens.scopes.length || !previous ? tokens.scopes : previous.scopes,
  };
}

interface TumblrWorkspaceBlog extends TumblrBlogDestination {
  tumblrBlogId?: string;
  workspaceEnabled?: boolean;
  defaults?: {
    publicationMode?: TumblrPublicationMode;
    postState?: TumblrPostState;
    includeSourceLink?: boolean;
    includeWorkTitle?: boolean;
    includeDescription?: boolean;
    includeTags?: boolean;
    appendDefaultTags?: string[];
  };
}

export function projectTumblrBlogDestination(
  blog: Record<string, unknown>,
  connector: { id: string; creatorId: string },
  tenantId: string,
  existing: readonly TumblrWorkspaceBlog[],
  discovery: 'authorization' | 'refresh'
): TumblrWorkspaceBlog | undefined {
  const blogId = text(blog.uuid);
  const name = text(blog.name);
  const identifier = name || blogId;
  if (!identifier) return undefined;
  const previous = existing.find(row => (blogId && row.tumblrBlogId === blogId) || row.identifier === identifier);
  return {
    ...previous, id: previous?.id || randomUUID(), tenantId,
    connectorId: connector.id, creatorId: connector.creatorId,
    tumblrBlogId: blogId || undefined, identifier, name: name || undefined,
    title: text(blog.title) || undefined, url: text(blog.url) || undefined,
    ...(discovery === 'authorization'
      ? { enabled: previous?.enabled ?? true }
      : { workspaceEnabled: previous ? previous.workspaceEnabled : false }),
  };
}

export function updateTumblrBlogPreferences<Destination extends TumblrWorkspaceBlog>(
  destination: Destination,
  input: { workspaceEnabled?: unknown; defaults?: Record<string, unknown> } | undefined
) {
  const previous = destination.defaults;
  const patch = input?.defaults;
  const defaults = patch && typeof patch === 'object' ? {
    publicationMode: ['full', 'selected_assets', 'announcement'].includes(patch.publicationMode as string)
      ? patch.publicationMode as TumblrPublicationMode : previous?.publicationMode,
    postState: ['published', 'draft', 'queue', 'private'].includes(patch.postState as string)
      ? patch.postState as TumblrPostState : previous?.postState,
    includeSourceLink: typeof patch.includeSourceLink === 'boolean' ? patch.includeSourceLink : previous?.includeSourceLink,
    includeWorkTitle: typeof patch.includeWorkTitle === 'boolean' ? patch.includeWorkTitle : previous?.includeWorkTitle,
    includeDescription: typeof patch.includeDescription === 'boolean' ? patch.includeDescription : previous?.includeDescription,
    includeTags: typeof patch.includeTags === 'boolean' ? patch.includeTags : previous?.includeTags,
    appendDefaultTags: Array.isArray(patch.appendDefaultTags)
      ? patch.appendDefaultTags.map(text).filter(Boolean).slice(0, 30) : previous?.appendDefaultTags,
  } : previous;
  return {
    ...destination,
    ...(typeof input?.workspaceEnabled === 'boolean' ? { workspaceEnabled: input.workspaceEnabled } : {}),
    ...(defaults ? { defaults } : {}),
  };
}

export const tumblrImageFingerprint = (work: { revision: number }, npf: TumblrNpfPost, images: readonly unknown[]) => createHash('sha256').update(JSON.stringify({ revision: work.revision, npf, images })).digest('hex');

export function requireTumblrImageReview(
  work: { revision: number }, npf: ReturnType<typeof renderCanonicalWorkToTumblrV1>,
  images: Array<{ rendition?: unknown; preparedVersion?: unknown; custom?: unknown }>,
  fingerprint: unknown
): void {
  if (images.some(image => image.rendition || image.preparedVersion || image.custom) && !fingerprint) {
    throw Error('Preview the publishing images before submitting this post.');
  }
  if (fingerprint && fingerprint !== tumblrImageFingerprint(work, npf, images)) {
    throw Error('The prepared image changed. Preview this publication again.');
  }
}

export function buildPendingTumblrWorkPublication(
  input: { tenantId: string; creatorId: string; workId: string; connectorId: string; destinationId: string; mode: TumblrPublicationMode; selectedAssetIds?: string[] },
  requestSnapshot: Record<string, unknown>
) {
  const { selectedAssetIds, ...identity } = input;
  return {
    id: randomUUID(), ...identity, ...(selectedAssetIds ? { selectedAssetIds } : {}),
    status: 'pending' as const, requestSnapshot, updatedAt: new Date().toISOString(),
  };
}

export async function enqueueTumblrWorkPublication<Publication extends { id: string }>(
  publication: Publication,
  enqueue: (id: string) => Promise<unknown>,
  saveFailure: (failed: Publication & { status: 'failed'; responseSnapshot: { errorType: string; message: string } }) => Promise<unknown>
): Promise<boolean> {
  try {
    await enqueue(publication.id);
    return true;
  } catch (error) {
    await saveFailure({
      ...publication, status: 'failed',
      responseSnapshot: {
        errorType: 'platform',
        message: error instanceof Error ? error.message : 'Tumblr queue is unavailable.',
      },
    });
    return false;
  }
}
