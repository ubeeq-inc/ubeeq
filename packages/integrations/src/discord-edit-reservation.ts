import { randomUUID } from 'node:crypto';

interface DiscordEditWriteOperation {
  id: string;
  state: 'applying' | 'complete' | 'failed' | 'uncertain';
  startedAt: string;
  finishedAt?: string;
  message?: string;
  completed: string[];
  draft: Record<string, any>;
  /** A timed-out create cannot be retried as another create. */
  unknownCreate?: boolean;
  remoteMessageIds?: string[];
}

type EditRow = { editRevision?: number; editOperation?: DiscordEditWriteOperation; updatedAt: string };

export function snapshotDiscordEditCheckpoint<Row extends EditRow>(saved: Row, operation: DiscordEditWriteOperation): Row {
  return {
    ...saved, editRevision: saved.editRevision! + 1,
    editOperation: { ...operation, completed: [...operation.completed], remoteMessageIds: [...operation.remoteMessageIds!] },
    updatedAt: new Date().toISOString(),
  };
}

export async function reserveDiscordEdit<Row extends EditRow>(
  row: Row,
  draft: DiscordEditWriteOperation['draft'],
  messageIds: readonly string[],
  host: {
    claim(previous: Row, next: Row): Promise<boolean>;
    persist(): void | Promise<void>;
  },
) {
  const operation: DiscordEditWriteOperation = {
    id: randomUUID(), state: 'applying', startedAt: new Date().toISOString(),
    completed: [], draft, remoteMessageIds: [...messageIds],
  };
  let saved: Row = {
    ...row, editRevision: (row.editRevision || 0) + 1,
    editOperation: structuredClone(operation), updatedAt: new Date().toISOString(),
  };
  if (!await host.claim(row, saved)) return undefined;
  await host.persist();

  return {
    operation,
    get saved() { return saved; },
    async checkpoint(current: DiscordEditWriteOperation) {
      const next = snapshotDiscordEditCheckpoint(saved, current);
      if (!await host.claim(saved, next)) throw Error('Edit progress could not be saved. Reconcile before continuing.');
      saved = next;
      await host.persist();
    },
  };
}

export function describeDiscordEditFailure(
  operation: DiscordEditWriteOperation,
  progress: { attempted: boolean; creating: boolean },
  message: string,
  mayHaveWritten: boolean,
) {
  const uncertain = progress.attempted && mayHaveWritten;
  const next: DiscordEditWriteOperation = {
    ...operation, state: uncertain ? 'uncertain' : 'failed',
    unknownCreate: progress.creating && uncertain, finishedAt: new Date().toISOString(), message,
  };
  return {
    status: uncertain ? 502 : 409,
    operation: next,
    message: `${message} ${next.completed.length} steps confirmed. Reload and review current remote content before retrying.`,
  } as const;
}

export async function checkpointDiscordEditFailure(
  reservation: { checkpoint(operation: DiscordEditWriteOperation): Promise<void> },
  ...details: Parameters<typeof describeDiscordEditFailure>
) {
  const failure = describeDiscordEditFailure(...details);
  await reservation.checkpoint(failure.operation);
  return failure;
}
