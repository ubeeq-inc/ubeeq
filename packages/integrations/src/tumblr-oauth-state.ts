import { createHmac, randomBytes, timingSafeEqual } from 'node:crypto';
import type { TumblrIntegrationOwnership } from './tumblr.js';

export interface TumblrOAuthState {
  userId: string;
  creatorId: string;
  connectorId: string;
  ownership: TumblrIntegrationOwnership;
  expiresAt: number;
  nonce: string;
}

const stateSignature = (payload: string, secret: string) => createHmac('sha256', secret).update(payload).digest('base64url');

export const issueTumblrOAuthState = (
  value: Omit<TumblrOAuthState, 'expiresAt' | 'nonce'>,
  secret: string,
  ttlSeconds = 600,
  now = Date.now()
): string => {
  if (!secret) throw new Error('Tumblr OAuth state signing is not configured.');
  const payload = Buffer.from(JSON.stringify({ ...value, expiresAt: now + ttlSeconds * 1000, nonce: randomBytes(24).toString('base64url') })).toString('base64url');
  return `${payload}.${stateSignature(payload, secret)}`;
};

export const verifyTumblrOAuthState = (value: string, secret: string, now = Date.now()): TumblrOAuthState => {
  const [payload, signature] = value.split('.');
  if (!payload || !signature) throw new Error('Tumblr OAuth state is invalid.');
  const expected = stateSignature(payload, secret);
  if (signature.length !== expected.length || !timingSafeEqual(Buffer.from(signature), Buffer.from(expected))) throw new Error('Tumblr OAuth state is invalid.');
  let state: Partial<TumblrOAuthState>;
  try {
    state = JSON.parse(Buffer.from(payload, 'base64url').toString('utf8')) as Partial<TumblrOAuthState>;
  } catch {
    throw new Error('Tumblr OAuth state is invalid.');
  }
  if (!state.userId || !state.creatorId || !state.connectorId || !state.nonce || !['managed', 'creator_owned'].includes(state.ownership || '') || !state.expiresAt) {
    throw new Error('Tumblr OAuth state is invalid.');
  }
  if (state.expiresAt < now) throw new Error('Tumblr OAuth state has expired.');
  return state as TumblrOAuthState;
};
