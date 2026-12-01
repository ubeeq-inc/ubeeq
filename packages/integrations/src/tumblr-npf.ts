import type { TumblrPostState, TumblrPublicationMode } from './tumblr.js';

export interface TumblrRenderableAsset {
  id: string;
  kind: 'image' | 'video' | 'audio';
  url?: string;
  identifier?: string;
  mimeType?: string;
  width?: number;
  height?: number;
  altText?: string;
  caption?: string;
}

export type TumblrNpfBlock =
  | { type: 'text'; text: string; subtype?: 'heading1' | 'heading2' | 'quirky'; formatting?: Array<{ start: number; end: number } & ({ type: 'bold' | 'italic' | 'small' | 'strikethrough' } | { type: 'link'; url: string })> }
  | { type: 'image'; media: Array<{ url?: string; identifier?: string; type?: string; width?: number; height?: number }>; alt_text?: string; caption?: string }
  | { type: 'video'; media: { url?: string; identifier?: string; type?: string } }
  | { type: 'audio'; media: { url?: string; identifier?: string; type?: string } }
  | { type: 'link'; url: string; title?: string; description?: string };

export interface TumblrRenderRequest {
  title?: string;
  description?: string;
  canonicalUrl?: string;
  assets: TumblrRenderableAsset[];
  selectedAssetIds?: string[];
  mode: TumblrPublicationMode;
  state: TumblrPostState;
  tags?: string[];
  includeTitle?: boolean;
  includeDescription?: boolean;
  includeSourceLink?: boolean;
  maxMediaBlocks?: number;
}

export interface TumblrCanonicalWorkInput {
  work: { title: string; description?: string; tags: string[] };
  assets: Array<{ assetId: string; kind: string; status: string; mimeType: string; width?: number; height?: number; url?: string; identifier?: string; attachment: { position: number; altText?: string; caption?: string } }>;
  mode: TumblrPublicationMode;
  state: TumblrPostState;
  selectedAssetIds?: string[];
  canonicalUrl?: string;
  includeTitle?: boolean;
  includeDescription?: boolean;
  includeSourceLink?: boolean;
  tags?: string[];
  maxMediaBlocks: number;
}

/** Adapts canonical Work + Asset records into the versioned NPF renderer. */
export const renderCanonicalWorkToTumblrV1 = (input: TumblrCanonicalWorkInput): TumblrNpfPost => {
  const supported = new Set(['image', 'video', 'audio']);
  const assets = input.assets
    .filter((asset) => asset.status === 'ready' && supported.has(asset.kind) && (asset.url || asset.identifier))
    .sort((a, b) => a.attachment.position - b.attachment.position)
    .map((asset) => ({ id: asset.assetId, kind: asset.kind as TumblrRenderableAsset['kind'], url: asset.url, identifier: asset.identifier, mimeType: asset.mimeType, width: asset.width, height: asset.height, altText: asset.attachment.altText, caption: asset.attachment.caption }));
  return renderTumblrNpfV1({ title: input.work.title, description: input.work.description, assets, mode: input.mode, state: input.state, selectedAssetIds: input.selectedAssetIds, canonicalUrl: input.canonicalUrl, includeTitle: input.includeTitle, includeDescription: input.includeDescription, includeSourceLink: input.includeSourceLink, tags: input.tags || input.work.tags, maxMediaBlocks: input.maxMediaBlocks });
};

export interface TumblrNpfPost {
  content: TumblrNpfBlock[];
  layout: unknown[];
  state: TumblrPostState;
  tags: string[];
  source_url?: string;
  publish_on?: string;
  slug?: string;
  date?: string;
  interactability_reblog?: 'everyone' | 'noone';
}

export class TumblrValidationError extends Error {
  constructor(message: string, readonly code: 'media_limit' | 'invalid_assets' | 'empty_post') {
    super(message);
  }
}

/** Version 1 of the canonical Work-to-NPF transformation contract. */
export const renderTumblrNpfV1 = (request: TumblrRenderRequest): TumblrNpfPost => {
  const assetsById = new Map(request.assets.map((asset) => [asset.id, asset]));
  if (request.selectedAssetIds && (new Set(request.selectedAssetIds).size !== request.selectedAssetIds.length || request.selectedAssetIds.some(id => !assetsById.has(id)))) throw new TumblrValidationError('A selected asset is missing, unavailable or duplicated.', 'invalid_assets');
  const selected = request.mode === 'announcement'
    ? (request.selectedAssetIds || []).map((id) => assetsById.get(id)).filter((asset): asset is TumblrRenderableAsset => Boolean(asset))
    : request.selectedAssetIds
      ? request.selectedAssetIds.map((id) => assetsById.get(id)).filter((asset): asset is TumblrRenderableAsset => Boolean(asset))
      : request.assets;
  if (request.mode === 'selected_assets' && !request.selectedAssetIds?.length) {
    throw new TumblrValidationError('Select at least one asset for a selected-assets post.', 'invalid_assets');
  }
  const limit = request.maxMediaBlocks ?? 10;
  if (selected.length > limit) {
    throw new TumblrValidationError(`This Work has ${selected.length} media blocks; Tumblr currently permits ${limit} for this destination.`, 'media_limit');
  }
  const content: TumblrNpfBlock[] = [];
  if (request.includeTitle !== false && request.title?.trim()) content.push({ type: 'text', subtype: 'heading1', text: request.title.trim() });
  if (request.includeDescription !== false && request.description?.trim()) content.push({ type: 'text', text: request.description.trim() });
  for (const asset of selected) {
    if (Boolean(asset.identifier) === Boolean(asset.url) || (asset.url && !/^https:\/\//i.test(asset.url)) || (asset.identifier && !/^[A-Za-z0-9_-]+$/.test(asset.identifier))) throw new TumblrValidationError('Tumblr media requires an upload identifier or an HTTPS URL.', 'invalid_assets');
    const location = asset.identifier ? { identifier: asset.identifier } : { url: asset.url! };
    if (asset.kind === 'image') content.push({
      type: 'image',
      media: [{ ...location, ...(asset.mimeType ? { type: asset.mimeType } : {}), ...(asset.width ? { width: asset.width } : {}), ...(asset.height ? { height: asset.height } : {}) }],
      ...(asset.altText ? { alt_text: asset.altText } : {}),
      ...(asset.caption ? { caption: asset.caption } : {})
    });
    else content.push({ type: asset.kind, media: { ...location, ...(asset.mimeType ? { type: asset.mimeType } : {}) } });
  }
  if ((request.mode === 'announcement' || request.includeSourceLink) && request.canonicalUrl) {
    content.push({ type: 'link', url: request.canonicalUrl, ...(request.title ? { title: request.title } : {}), ...(request.description ? { description: request.description } : {}) });
  }
  if (!content.length) throw new TumblrValidationError('The Tumblr post has no publishable content.', 'empty_post');
  return {
    content,
    layout: [],
    state: request.state,
    tags: [...new Set((request.tags || []).map((tag) => tag.trim()).filter(Boolean))],
    ...(request.includeSourceLink && request.canonicalUrl ? { source_url: request.canonicalUrl } : {})
  };
};
