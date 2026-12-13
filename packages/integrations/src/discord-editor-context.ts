import { discordMessageSnapshot, discordThreadSnapshot } from './discord-snapshots.js';

export async function loadDiscordEditorContext<
  Row extends { discordPublication?: unknown; editedContent?: unknown },
  Destination extends { communityDestinationId: string },
  Sender,
  Remote extends { messages: any[]; thread?: any },
  Works,
  Files,
  Announcement,
  Draft,
>(
  row: Row,
  destination: Destination,
  host: {
    getSender(): Promise<Sender>;
    loadRemote(sender: Sender, publication: Row['discordPublication']): Promise<Remote>;
    loadSources(publication: Row['discordPublication']): Promise<{ works: Works; files: Files; currentAssetId(assetId: string, workId: string): string }>;
    getEventAnnouncement(): Promise<unknown>;
    buildDraft(
      publication: Row['discordPublication'], announcement: Announcement | undefined,
      destinationId: string, thread: Remote['thread'], messages: Remote['messages'],
      currentAssetId: (assetId: string, workId: string) => string,
    ): Draft;
  },
) {
  const sender = await host.getSender();
  const publication: Row['discordPublication'] = row.discordPublication;
  const remoteState = await host.loadRemote(sender, publication);
  const sourceState = await host.loadSources(publication);
  const { messages, thread } = remoteState;
  const eventAnnouncement = publication ? undefined : await host.getEventAnnouncement();
  const announcement = (row.editedContent || eventAnnouncement) as Announcement | undefined;
  const remote = {
    messages: messages.map(discordMessageSnapshot),
    ...(thread ? { thread: discordThreadSnapshot(thread) } : {}),
  };
  const draft = host.buildDraft(
    publication, announcement, destination.communityDestinationId, thread, messages, sourceState.currentAssetId,
  );
  return {
    row, destination, sender, publication, ...remoteState, works: sourceState.works,
    files: sourceState.files, announcement, remote, draft,
  };
}
