import type { MultipartFile } from './multipart-stream.js';
import type { TumblrNpfPost } from './tumblr-npf.js';
import { classifyTumblrDeliveryFailure, TumblrNpfApiError, tumblrDeliveryRecord, tumblrPublishRetryDelay } from './tumblr-npf-client.js';
import { evaluateTumblrEligibility, type TumblrContentDeclarations, type TumblrIntegrationOwnership, type TumblrPolicyRule } from './tumblr.js';

type PublicationRow = {
  id: string; status: string; creatorId: string; connectorId: string; destinationId: string;
  requestSnapshot?: Record<string, unknown>;
};
type ConnectorRow = { id: string; creatorId: string; status: string; ownership: TumblrIntegrationOwnership };
type DestinationRow = { id: string; creatorId: string; connectorId: string; identifier: string; workspaceEnabled?: boolean };
type PreparedMedia = { files: readonly MultipartFile[]; dispose(): Promise<void> };

export async function advanceTumblrPublication<Publication extends PublicationRow, Connector extends ConnectorRow, Application extends { clientId: string }>(
  publicationId: string,
  config: {
    tumblrHourlyRequestLimit: number; tumblrDailyRequestLimit: number;
    tumblrRetryBaseDelaySeconds: number; tumblrPublishMaxAttempts: number;
  },
  host: {
    getPublication(id: string): Promise<Publication | null | undefined>;
    claimPublication(previous: Publication, next: Publication): Promise<boolean>;
    putPublication(next: Publication): Promise<unknown>;
    getConnector(id: string): Promise<Connector | null | undefined>;
    getDestination(id: string): Promise<DestinationRow | null | undefined>;
    policyRules(): TumblrPolicyRule[];
    allowsApplication(connector: Connector): boolean;
    getApplication(connector: Connector): Application;
    getGrant(connector: Connector, application: Application): Promise<{ accessToken: string }>;
    consumeQuota(clientId: string, now: Date, hourly: number, daily: number): Promise<boolean>;
    createPost(application: Application, blog: string, post: TumblrNpfPost, token: string, files?: readonly MultipartFile[]): Promise<Record<string, unknown>>;
    expireConnector(connector: Connector): Promise<void>;
    audit?(data: Record<string, unknown>): void;
  },
  queue?: { enqueue(id: string, delaySeconds: number): Promise<unknown> },
  options?: {
    conservativeDelivery?: boolean;
    beforePublish?: () => Promise<boolean>;
    prepareMedia?: () => Promise<PreparedMedia>;
  },
): Promise<void> {
  const publication = await host.getPublication(publicationId);
  if (!publication || publication.status !== 'pending') return;
  const snapshot = publication.requestSnapshot || {};
  const attempt = typeof snapshot.deliveryAttempt === 'number' ? snapshot.deliveryAttempt + 1 : 1;
  if (!await host.claimPublication(publication, { ...publication, status: 'publishing', requestSnapshot: { ...snapshot, deliveryAttempt: attempt }, updatedAt: new Date().toISOString() })) return;
  const connector = await host.getConnector(publication.connectorId);
  const destination = await host.getDestination(publication.destinationId);
  if (!connector || connector.creatorId !== publication.creatorId || connector.status !== 'connected' || !destination || destination.workspaceEnabled === false || destination.connectorId !== connector.id || destination.creatorId !== publication.creatorId) {
    await host.putPublication({ ...publication, status: 'failed', responseSnapshot: { errorType: 'permission', message: 'Tumblr connector or destination is unavailable.' }, updatedAt: new Date().toISOString() });
    return;
  }
  const declarations = snapshot.declarations && typeof snapshot.declarations === 'object' ? snapshot.declarations as TumblrContentDeclarations : {};
  const eligibility = evaluateTumblrEligibility(declarations, connector.ownership, host.policyRules());
  if (!eligibility.allowed) {
    await host.putPublication({ ...publication, status: 'failed', responseSnapshot: { errorType: 'policy', eligibility }, updatedAt: new Date().toISOString() });
    host.audit?.({ action: 'tumblr.eligibility.denied', publicationId, creatorId: publication.creatorId, eligibility: eligibility.eligibility });
    return;
  }
  const npf = snapshot.npf as TumblrNpfPost | undefined;
  if (!npf || !Array.isArray(npf.content)) {
    await host.putPublication({ ...publication, status: 'failed', responseSnapshot: { errorType: 'validation', message: 'Stored Tumblr request snapshot is invalid.' }, updatedAt: new Date().toISOString() });
    return;
  }
  if(!host.allowsApplication(connector)){await host.putPublication({...publication,status:'failed',responseSnapshot:{errorType:'permission',message:'Connect your own Tumblr application to publish. Managed applications are no longer supported.'},updatedAt:new Date().toISOString()});return;}
  const application = host.getApplication(connector);
  if (!(await host.consumeQuota(application.clientId, new Date(), config.tumblrHourlyRequestLimit, config.tumblrDailyRequestLimit))) {
    const delaySeconds = tumblrPublishRetryDelay(config.tumblrRetryBaseDelaySeconds, attempt);
    const retryAt = new Date(Date.now() + delaySeconds * 1000).toISOString();
    const canRetry = Boolean(queue && attempt < config.tumblrPublishMaxAttempts);
    await host.putPublication({ ...publication, status: canRetry ? 'pending' : 'failed', requestSnapshot: { ...snapshot, deliveryAttempt: attempt }, responseSnapshot: { errorType: 'rate_limit', retryable: canRetry, ...(canRetry ? { retryAt } : {}), message: 'Tumblr consumer quota is temporarily exhausted.' }, updatedAt: new Date().toISOString() });
    if (canRetry) await queue!.enqueue(publication.id, delaySeconds);
    return;
  }
  let createAttempted = false;
  let media: PreparedMedia | undefined;
  try {
    if (options?.beforePublish && !await options.beforePublish()) throw new TumblrNpfApiError('Tumblr publishing permission changed.', 403);
    media = await options?.prepareMedia?.();
    if (npf.content.some(block => 'media' in block) && !media) throw new TumblrNpfApiError('Verified media delivery is unavailable.', 422);
    const grant = await host.getGrant(connector, application);
    if (options?.beforePublish && !await options.beforePublish()) throw new TumblrNpfApiError('Tumblr publishing permission changed.', 403);
    createAttempted = true;
    const payload = await host.createPost(application, destination.identifier, npf, grant.accessToken, media?.files);
    const delivery = tumblrDeliveryRecord(payload, npf.state);
    await host.putPublication({ ...publication, ...delivery });
    host.audit?.({ action: 'tumblr.publish.completed', publicationId, creatorId: publication.creatorId, destinationId: destination.id, postId: delivery.tumblrPostId, status: delivery.status });
  } catch (error) {
    const apiError = error instanceof TumblrNpfApiError ? error : undefined;
    const { uncertain, retryable, errorType } = classifyTumblrDeliveryFailure(error, apiError, createAttempted, options?.conservativeDelivery);
    if (retryable && attempt < config.tumblrPublishMaxAttempts && queue) {
      const delaySeconds = tumblrPublishRetryDelay(config.tumblrRetryBaseDelaySeconds, attempt, apiError?.retryAfterSeconds);
      const retryAt = new Date(Date.now() + delaySeconds * 1000).toISOString();
      await host.putPublication({ ...publication, status: 'pending', requestSnapshot: { ...snapshot, deliveryAttempt: attempt }, responseSnapshot: { errorType, retryable: true, retryAt, message: error instanceof Error ? error.message : 'Tumblr publishing failed.' }, updatedAt: new Date().toISOString() });
      await queue.enqueue(publication.id, delaySeconds);
      return;
    }
    if (errorType === 'auth') {
      await host.expireConnector(connector);
    }
    await host.putPublication({ ...publication, status: 'failed', requestSnapshot: { ...snapshot, deliveryAttempt: attempt }, responseSnapshot: { errorType, retryable: false, message: uncertain ? 'Delivery could not be confirmed. Check Tumblr before creating another post.' : error instanceof Error ? error.message : 'Tumblr publishing failed.' }, updatedAt: new Date().toISOString() });
    host.audit?.({ action: 'tumblr.publish.failed', publicationId, creatorId: publication.creatorId, destinationId: destination.id, errorType, attempt });
  } finally { await media?.dispose(); }
}
