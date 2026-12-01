import { renderCanonicalWorkToTumblrV1 } from './tumblr-npf.js';
import type { TumblrPostState, TumblrPublicationMode } from './tumblr.js';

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
