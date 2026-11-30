import { executeReviewedDiscordEdit } from './discord-edit-writes.js';
import type { snapshotDiscordEditCheckpoint } from './discord-edit-reservation.js';
import { discordMessageSnapshot } from './discord-snapshots.js';

type EditPublication<File> = {
  editIntent?: Record<string, unknown>;
  works: { workId: string; revision: number }[];
  batches: {
    text: string;
    files: File[];
    status: 'queued' | 'sending' | 'sent';
    messageId?: string;
    remoteSnapshot?: Record<string, any>;
  }[];
};

export function buildDiscordEditReceipt<File, Publication extends EditPublication<File>, Announcement>(
  saved: { editRevision?: number; remoteMessageId?: string; editedContent?: Announcement },
  previousPublication: Publication | undefined,
  prepared: {
    publication?: Publication; draft: Record<string, unknown>; sources: Publication['works'];
    planned: { payload: { content: string; attachments: readonly { id: string | number }[] }; uploads: File[] }[];
    announcement?: Announcement;
  },
  messages: readonly { id: string }[],
) {
  const source = prepared.publication || previousPublication;
  const publication = source ? JSON.parse(JSON.stringify(source)) as Publication : undefined;
  if (publication) {
    publication.editIntent = prepared.draft;
    publication.works = prepared.sources;
    publication.batches = prepared.planned.map((item, index) => ({
      text: item.payload.content,
      files: item.payload.attachments.flatMap(attachment => {
        if (typeof attachment.id === 'number') return [item.uploads[attachment.id]];
        for (const batch of previousPublication?.batches || []) {
          const oldIndex = batch.remoteSnapshot?.attachments?.findIndex((file: { id: string }) => file.id === attachment.id) ?? -1;
          if (oldIndex >= 0 && batch.files[oldIndex]) return [batch.files[oldIndex]];
        }
        return [];
      }),
      status: 'sent', messageId: messages[index].id, remoteSnapshot: discordMessageSnapshot(messages[index]),
    }));
  }
  return {
    discordPublication: publication,
    remoteMessageId: messages[0]?.id || saved.remoteMessageId,
    editedContent: prepared.announcement || saved.editedContent,
    remoteSnapshot: { messages: messages.map(discordMessageSnapshot) },
    editRevision: saved.editRevision! + 1,
  };
}

export async function saveDiscordEditReceipt<Row extends { updatedAt: string }>(
  saved: Row,
  receipt: Partial<Row>,
  host: {
    claim(previous: Row, next: Row): Promise<boolean>;
    persist(): void | Promise<void>;
  },
) {
  const delivery = { ...saved, ...receipt, updatedAt: new Date().toISOString() };
  if (!await host.claim(saved, delivery)) {
    throw Error('The edit completed remotely but local confirmation needs reconciliation.');
  }
  await host.persist();
  return delivery;
}

type WriteParameters<File> = Parameters<typeof executeReviewedDiscordEdit<File>>;
type WriteOperation = Parameters<typeof snapshotDiscordEditCheckpoint>[1];
type ReceiptParameters<File, Publication extends EditPublication<File>, Announcement> =
  Parameters<typeof buildDiscordEditReceipt<File, Publication, Announcement>>;

export async function applyReviewedDiscordEdit<
  File, Publication extends EditPublication<File>, Announcement,
  Row extends ReceiptParameters<File, Publication, Announcement>[0], Result,
>(
  context: WriteParameters<File>[0],
  prepared: WriteParameters<File>[1] & ReceiptParameters<File, Publication, Announcement>[2],
  reservation: { readonly saved: Row },
  operation: WriteOperation,
  progress: WriteParameters<File>[3],
  transport: WriteParameters<File>[4],
  previousPublication: Publication | undefined,
  fingerprint: WriteParameters<File>[5],
  confirm: (
    saved: Row, receipt: ReturnType<typeof buildDiscordEditReceipt<File, Publication, Announcement>>,
    operation: WriteOperation, messages: readonly { id: string }[],
  ) => Promise<Result>,
) {
  const messages = await executeReviewedDiscordEdit(context, prepared, operation, progress, transport, fingerprint);
  const saved = reservation.saved;
  const receipt = buildDiscordEditReceipt<File, Publication, Announcement>(saved, previousPublication, prepared, messages);
  const completed: WriteOperation = { ...operation, state: 'complete', finishedAt: new Date().toISOString() };
  return confirm(saved, receipt, completed, messages);
}
