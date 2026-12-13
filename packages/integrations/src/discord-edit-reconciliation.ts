type DiscordEditOperation = {
  state: 'applying' | 'complete' | 'failed' | 'uncertain';
  startedAt: string;
  draft: Record<string, unknown>;
  completed: string[];
  unknownCreate?: boolean;
};

type EditRow = { updatedAt: string; editRevision?: number; editOperation?: DiscordEditOperation };
type Message = { id: string; content?: string; attachments?: readonly unknown[] };

export async function reconcileDiscordEdit<Row extends EditRow>(
  row: Row, messageIds: readonly string[], input: { confirmed?: unknown; createdMessageId?: unknown },
  host: {
    readMessage(id: string): Promise<Message>;
    readPlannedMessage(draft: DiscordEditOperation['draft'], position: number): Promise<{
      content?: string; attachments: readonly unknown[];
    } | undefined>;
    recordCreatedMessage?(messageId: string, operation: NonNullable<Row['editOperation']>): Promise<unknown>;
    claim(previous: Row, next: Row): Promise<boolean>;
    persist(): void | Promise<void>;
  },
) {
  const failure = (status: number, message: string) => ({ ok: false as const, status, message });
  if (input.confirmed !== true) return failure(400, 'Check the current Discord messages and confirm reconciliation.');
  const operation = row.editOperation;
  if (!operation) return { ok: true as const };
  if (operation.state === 'applying' && Date.now() - Date.parse(row.updatedAt || operation.startedAt) < 10 * 60 * 1000) {
    return failure(409, 'The edit may still be running. Wait ten minutes before reconciling.');
  }

  const ids = [...messageIds];
  if (operation.unknownCreate) {
    if (typeof input.createdMessageId !== 'string' || !/^\d{15,22}$/.test(input.createdMessageId)) {
      return failure(422, 'Find the message created by the interrupted edit in Discord, copy its message ID and enter it here. Do not retry an uncertain creation.');
    }
    const found = await host.readMessage(input.createdMessageId);
    const position = operation.completed.filter(step => step.startsWith('message:')).length;
    const intended = await host.readPlannedMessage(operation.draft, position);
    if (!intended || found.content !== intended.content || found.attachments?.length !== intended.attachments.length) {
      throw Error('That message does not match the interrupted edit.');
    }
    await host.recordCreatedMessage?.(found.id, operation);
    if (!ids.includes(found.id)) ids.push(found.id);
  }

  const next: Row = {
    ...row, editRevision: (row.editRevision || 0) + 1,
    editOperation: {
      ...operation, state: 'failed', unknownCreate: false, remoteMessageIds: ids,
      finishedAt: new Date().toISOString(), message: 'Remote messages reconciled. Review the next edit before applying.',
    },
    updatedAt: new Date().toISOString(),
  };
  if (!await host.claim(row, next)) return failure(409, 'Another edit changed this publication. Reload again.');
  await host.persist();
  return { ok: true as const };
}
