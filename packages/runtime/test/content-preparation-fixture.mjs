import assert from "node:assert/strict";
import { AsyncLocalStorage } from "node:async_hooks";
import { defaultContentPreparation } from "@ubeeq/core";
import { ContentWorkflowService } from "../dist/content-preparations.js";

// Tests coordinator behavior only. Consuming hosts verify durable storage;
// this map is not a production adapter or evidence of database isolation.
export function fixture(destination = "native") {
  const context = new AsyncLocalStorage();
  let rows = new Map(),
    works = new Map(),
    permission = true,
    permissionRevision = 1,
    afterCommit,
    failWrite = false;
  const calls = [],
    actors = [],
    copy = (v) => (v === undefined ? undefined : structuredClone(v)),
    key = (kind, id) => JSON.stringify([kind, id]);
  const atomic = {
    supportsConditionalTransactions: true,
    async run(operation) {
      if (context.getStore()) return operation(context.getStore());
      const beforeRows = copy(rows),
        beforeWorks = copy(works),
        beforePermission = permissionRevision;
      try {
        const result = await context.run({ id: "test" }, () =>
          operation({ id: "test" }),
        );
        if (permissionRevision !== beforePermission)
          throw Error("Conditional authorization read changed");
        const hook = afterCommit;
        afterCommit = undefined;
        if (hook) hook();
        return result;
      } catch (error) {
        rows = beforeRows;
        works = beforeWorks;
        throw error;
      }
    },
    async get(kind, id) {
      return copy(rows.get(key(kind, id)));
    },
    async list(kind) {
      return [...rows]
        .filter(([entry]) => JSON.parse(entry)[0] === kind)
        .map(([, value]) => copy(value));
    },
    async put(kind, id, value) {
      rows.set(key(kind, id), copy(value));
    },
  };
  const store = {
    publicationAtomic: atomic,
    async getCreatorById(id) {
      return id === "creator" ? { creatorId: id, status: "active" } : null;
    },
    async listCreators() {
      return [{ creatorId: "creator", status: "active" }];
    },
    async getWork(tenant, id) {
      const value = works.get(id);
      return value?.tenantId === tenant ? copy(value) : null;
    },
    async listWorksByCreator(tenant, creator) {
      return [...works.values()]
        .filter((w) => w.tenantId === tenant && w.creatorId === creator)
        .map(copy);
    },
    async createWork(work) {
      assert.ok(context.getStore());
      assert.equal(works.has(work.workId), false);
      works.set(work.workId, copy(work));
    },
    async commitWorkRevision(work, expected) {
      assert.ok(context.getStore());
      if (failWrite) {
        failWrite = false;
        throw Error("Synthetic worker interruption");
      }
      assert.equal(works.get(work.workId)?.revision, expected);
      works.set(work.workId, copy(work));
    },
    async getAnnouncementOrchestration() {
      return null;
    },
    async getWorkDiscoveryParticipation() {
      return null;
    },
  };
  class Host {
    destination = destination;
    async authorizeCreator(id) {
      calls.push({ actor: "request", inside: !!context.getStore() });
      return id === "creator" && permission;
    }
    async canManageCollections(id) {
      return this.authorizeCreator(id);
    }
    recoveryAuthorization(actor) {
      assert.equal(this.destination, destination);
      actors.push(actor);
      const check = async (id) => {
        calls.push({ actor, inside: !!context.getStore() });
        return actor === "owner" && id === "creator" && permission;
      };
      return { authorizeCreator: check, canManageCollections: check };
    }
    defaultSettings() {
      return {
        ...defaultContentPreparation(),
        access: "free",
        publishDestinations: [
          {
            destination: this.destination,
            representation: "full",
            required: true,
          },
        ],
      };
    }
    async inspectOriginal() {
      throw Error("Unexpected uploaded-original read");
    }
    async captureSetup() {
      throw Error("Unexpected setup capture");
    }
    async contentMetadataWork() {
      throw Error("Unexpected metadata operation");
    }
    validateCollectionVolumes() {
      throw Error("Unexpected hierarchy operation");
    }
    async resolvedCollectionMembers() {
      throw Error("Unexpected collection operation");
    }
    async recordImageCompatibility() {
      throw Error("Unexpected image operation");
    }
  }
  const host = new Host(),
    service = new ContentWorkflowService(
      store,
      { tenantId: "tenant" },
      host,
      () => "2026-11-14T00:00:00.000Z",
    );
  const f = {
    store,
    host,
    service,
    atomic,
    calls,
    actors,
    get works() {
      return [...works.values()].map(copy);
    },
    get rows() {
      return copy(rows);
    },
    revoke() {
      permission = false;
      permissionRevision++;
    },
    allow() {
      permission = true;
      permissionRevision++;
    },
    interrupt() {
      failWrite = true;
    },
    afterCommit(hook) {
      afterCommit = hook;
    },
    worker() {
      const systemHost = Object.create(host);
      systemHost.authorizeCreator = async () => true;
      systemHost.canManageCollections = async () => true;
      return new ContentWorkflowService(
        store,
        { tenantId: "tenant" },
        systemHost,
      );
    },
    async authored(intent = "work", count = 1) {
      let d = await service.begin("creator", "owner", "begin", { intent });
      for (let i = 0; i < count; i++)
        d = await service.addObject("creator", d.id, d.revision, `write-${i}`, {
          media: "article",
          title: `Article ${i}`,
          text: `Original ${i}`,
        });
      return d;
    },
  };
  return f;
}
