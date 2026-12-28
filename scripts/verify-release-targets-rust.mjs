// Destination templates and the release coordinator run locally. Only
// authoring, private media storage and baseline reads are fixture ports.
import assert from "node:assert/strict";
import {
  announcementDestinationKey,
  defaultCollectionAnnouncementPreferences,
  renderAnnouncementTemplate,
} from "@ubeeq/core";

export function targetOracle(v, store, snapshot, trace) {
  const creator = v.d.creatorId;
  const ids = v.d.settings.announce.destinationIds;
  const stages = (snapshot.stages = {});
  snapshot.baselines = {};
  store.getCollectionOrganization = async (_tenant, id) => {
    assert.equal(id, creator);
    return { creatorId: creator };
  };
  let index = 0,
    current;
  return {
    announcementPlans: () => ({
      baseline: async (id, collection, organization, actor) => {
        assert.equal(id, creator);
        assert.equal(organization.creatorId, creator);
        assert.equal(actor, "owner");
        const row = {
          stored: null,
          value: {
            tenantId: v.d.tenantId,
            creatorId: creator,
            schemaVersion: 1,
            collectionId: collection.collectionId,
            revision: 0,
            initialized: true,
            releasedWorkIds: [],
            evidence: [],
            reservations: [],
          },
        };
        snapshot.baselines[collection.collectionId] = structuredClone(row);
        return row;
      },
    }),
    stageAnnouncementMedia: async (run) => {
      current = index++ < ids.length ? "initial" : "follow_up";
      const value = await run();
      return { value, files: structuredClone(stages[current].files) };
    },
    pinCollectionAnnouncementMedia: async (
      id,
      collection,
      selection,
      works,
      outputs,
    ) => {
      assert.equal(id, creator);
      assert.deepEqual(
        works,
        outputs.map((o) => o.subject.id),
      );
      if (selection.mode === "cover" && !collection) {
        assert(works.includes(v.media[current].blocks[0].sourceWorkId));
      }
      const captured = {
        selection,
        blocks: v.media?.[current]?.blocks ?? [],
        files: v.media?.[current]?.files ?? [],
      };
      if (stages[current]) assert.deepEqual(captured, stages[current]);
      stages[current] = structuredClone(captured);
      return { blocks: structuredClone(captured.blocks) };
    },
    announcementDocumentForDestination: (document, id) => {
      trace.push(["destination", structuredClone(document), id]);
      return structuredClone(document);
    },
  };
}

export function expectedTargets(v, snapshot, body, release, trace) {
  const outputs = release.outputs.length;
  const trigger = release.announcementTrigger;
  const renders = (snapshot.renderResults = []);
  const expected = (snapshot.expectedTrace = []);
  const values = {
    "collection.title": v.d.title,
    "creator.name": v.creator.name,
    "release.newWorkCount": outputs,
  };
  const render = (spec) => {
    expected.push(["render", spec]);
    const blocks = renderAnnouncementTemplate(spec);
    renders.push(blocks);
    return blocks;
  };
  for (const step of [trigger, trigger.followUp].filter(Boolean)) {
    const selection = step.media;
    const assets =
      selection.mode === "cover" ? [selection] : (selection.assets ?? []);
    for (const asset of assets)
      for (const text of [
        asset.altText,
        ...(asset.caption ? [asset.caption] : []),
      ]) {
        render({
          template: {
            blocks: [{ id: "template-text", type: "paragraph", text }],
          },
          values,
        });
      }
  }
  const previews = body.release.announcementPreviews;
  assert.equal(previews.length, trace.length / 3);
  for (const [index, preview] of previews.entries()) {
    const [parse, validate, freeze] = trace.slice(index * 3, index * 3 + 3);
    assert.equal(parse[0], "parse");
    assert.equal(validate[0], "validate");
    assert.equal(freeze[0], "destination");
    const option = validate[2][0];
    const step = preview.step === "initial" ? trigger : trigger.followUp;
    const link = { url: parse[1].url, publishedWorkCount: outputs };
    const rendered = render({
      template: step.template,
      links: { primary: link, native: link },
      platform: option.binding.provider,
      destinationKey: option.destinationKey,
      values: {
        ...values,
        "collection.description": "",
        "primaryLink.url": link.url,
        "primaryLink.label": "View content",
        "release.totalPublishedWorkCount": v.d.units.filter(
          (u) => u.kind === "work",
        ).length,
      },
    });
    assert.deepEqual(
      rendered,
      parse[1].document.blocks.slice(0, rendered.length),
    );
    expected.push(parse, validate, freeze);
    assert.equal(preview.destinationId, option.communityDestinationId);
    assert(!JSON.stringify(preview).includes("private/"));
  }
  assert(!("announcementDraftContent" in release));
  assert.equal(
    trigger.behaviour,
    v.d.settings.announce.mode === "draft" ? "draft" : "automatic",
  );
}

const option = (id) => {
  const item = {
    communityDestinationId: id,
    displayName: "Feed " + id,
    available: true,
    binding: {
      provider: "local",
      connectionId: "link",
      accountId: "profile",
      targetId: id,
      postType: "announcement",
    },
  };
  return { ...item, destinationKey: announcementDestinationKey(item.binding) };
};
export const configure = (v) => {
  v.targeted = true;
  v.origin = "https://example.invalid/";
  v.destinations = [option("alpha"), option("ignored"), option("beta")];
  v.d.settings.announce = {
    mode: "after_publication",
    destinationIds: ["beta", "alpha"],
    delayMs: 15000,
  };
};
export const asset = (key, alt, caption, source = {}) => ({
  blocks: [
    {
      type: "image",
      id: key,
      alt,
      caption,
      mediaKey: "private/" + key,
      ...source,
    },
  ],
  files: [
    { mediaKey: "private/" + key, privateKey: "private/physical/" + key },
  ],
});
export async function compareTargets({
  image,
  example,
  grouping,
  check,
  conflict,
  unavailable,
}) {
  const ready = await example("targeted release in catalog order", configure);
  await example("targeted draft without delivery", (v) => {
    configure(v);
    v.creator.slug = "Crème + Ç";
    v.work.one.slug = "special/part?";
    v.d.settings.announce.mode = "draft";
    v.d.settings.announce.template = {
      blocks: [
        {
          type: "paragraph",
          id: "line",
          text: "Available from {{creator.name}}",
        },
      ],
      destinationOverrides: {
        [option("beta").destinationKey]: [
          { type: "paragraph", id: "beta", text: "{{collection.title}}" },
        ],
      },
    };
    v.primary = { url: "https://ignored.invalid/" };
  });
  await example("inherited follow up", (v) => {
    configure(v);
    v.d.settings.announce.followUpDelayMs = 7200000;
  });
  const workCover = await example("announcement with a Work cover", (v) => {
    configure(v);
    image(v);
    v.d.settings.announce.media = { mode: "cover", altText: "Sky" };
    v.media = {
      initial: asset("cover", "Sky", undefined, { sourceWorkId: "one" }),
    };
  });
  const cover = await example("collection baseline and cover", (v) => {
    configure(v);
    grouping(v);
    v.d.settings.announce.media = {
      mode: "cover",
      altText: "By {{creator.name}}",
      caption: "{{collection.title}}",
    };
    v.collection.volume.coverImage = { sourceKey: "private/cover" };
    v.media = { initial: asset("cover", "By Artist", v.d.title) };
  });
  const follow = await example("follow up after initial preview", (v) => {
    configure(v);
    v.d.settings.announce.media = {
      mode: "managed_previews",
      assets: [{ assetId: "image", altText: "By {{creator.name}}" }],
    };
    v.asset = {
      image: { ...v.scope, assetId: "image", status: "ready", revision: 7 },
    };
    v.media = {
      initial: asset("image", "By Artist", undefined, {
        sourceAssetId: "image",
        sourceWorkId: "one",
      }),
    };
    v.d.settings.announce.followUp = {
      destinationIds: ["alpha"],
      media: { mode: "none" },
      template: {
        blocks: [
          {
            id: "second",
            type: "paragraph",
            text: "Follow up for {{collection.title}}",
          },
        ],
      },
      timing: {
        mode: "delay_after_parent",
        durationMs: 7200000,
        timeZone: "Etc/UTC",
        anchor: { mode: "corresponding_destination" },
      },
      latePolicy:
        defaultCollectionAnnouncementPreferences("Etc/UTC").initial.latePolicy,
    };
  });
  await example(
    "scheduled automatic follow up with its own selected media",
    (v) => {
      configure(v);
      v.activation = true;
      v.actionName = "schedule";
      v.d.settings.releaseTime = {
        instant: "2099-06-06T18:00:00.000Z",
        timeZone: "Etc/UTC",
        localDateTime: "2099-06-06T18:00:00",
        offsetMinutes: 0,
      };
      v.d.settings.announce.followUp = {
        destinationIds: ["beta"],
        media: {
          mode: "managed_previews",
          assets: [
            {
              assetId: "image",
              altText: "By {{creator.name}}",
              caption: "{{collection.title}}",
            },
          ],
        },
        timing: {
          mode: "delay_after_parent",
          durationMs: 7200000,
          timeZone: "Etc/UTC",
          anchor: { mode: "corresponding_destination" },
        },
        latePolicy:
          defaultCollectionAnnouncementPreferences("Etc/UTC").initial
            .latePolicy,
      };
      v.asset = {
        image: { ...v.scope, assetId: "image", status: "ready", revision: 7 },
      };
      v.media = {
        follow_up: asset("image", "By Artist", v.d.title, {
          sourceAssetId: "image",
          sourceWorkId: "one",
        }),
      };
    },
  );
  await example("both steps share a private preview", (v) => {
    configure(v);
    const media = {
      mode: "managed_previews",
      assets: [{ assetId: "image", altText: "By {{creator.name}}" }],
    };
    const file = asset("image", "By Artist", undefined, {
      sourceAssetId: "image",
      sourceWorkId: "one",
    });
    v.d.settings.announce.media = media;
    v.d.settings.announce.followUp = {
      destinationIds: ["alpha", "beta"],
      media: structuredClone(media),
      timing: {
        mode: "delay_after_parent",
        durationMs: 7200000,
        timeZone: "Etc/UTC",
        anchor: { mode: "corresponding_destination" },
      },
      latePolicy:
        defaultCollectionAnnouncementPreferences("Etc/UTC").initial.latePolicy,
    };
    v.asset = {
      image: { ...v.scope, assetId: "image", status: "ready", revision: 7 },
    };
    v.media = { initial: file, follow_up: structuredClone(file) };
  });
  const rebind = {
    reply: {
      status: 400,
      body: {
        code: "invalid_input",
        message: "Rebind the unavailable announcement destination.",
      },
      headers: {
        "cache-control": "private, no-store",
        "content-type": "application/json; charset=utf-8",
      },
    },
    writes: [],
  };
  for (const [name, seed, alter, error] of [
    [
      "host without targeting",
      ready,
      (v) => (v.unsupportedHost = true),
      unavailable,
    ],
    [
      "foreign destination",
      ready,
      (v) => (v.destinations[0].cellId = "other-cell"),
      unavailable,
    ],
    [
      "foreign creator",
      ready,
      (v) => (v.destinations[0].creatorIdentityId = "other-owner"),
      unavailable,
    ],
    [
      "invalid private image order",
      follow,
      (v) => (v.stages.initial.blocks[0].sourceWorkId = "other-work"),
      conflict,
    ],
    [
      "wrong media alt",
      follow,
      (v) => (v.stages.initial.blocks[0].alt = "rewritten"),
      conflict,
    ],
    ["missing origin", ready, (v) => (v.origin = ""), unavailable],
    [
      "extra receipt",
      follow,
      (v) => v.stages.initial.files.push({ mediaKey: "unused" }),
      conflict,
    ],
    [
      "duplicate receipt",
      follow,
      (v) => v.stages.initial.files.push(v.stages.initial.files[0]),
      conflict,
    ],
    [
      "foreign scan baseline",
      cover,
      (v) => (v.baselines.volume.value.cellId = "foreign"),
      conflict,
    ],
    [
      "substitute attachment",
      ready,
      (v) => v.renderResults[0].push({ id: "added", type: "image" }),
      unavailable,
    ],
    [
      "media selection lost",
      follow,
      (v) => (v.stages.initial.blocks = []),
      conflict,
    ],
    [
      "missing receipt still validates documents",
      follow,
      (v) => {
        v.stages.initial.files = [];
        v.reject = true;
      },
      unavailable,
    ],
    ["catalog changed", ready, (v) => (v.catalogueChanged = true), conflict],
    [
      "removed binding",
      ready,
      (v) => (v.destinations[0].available = false),
      rebind,
    ],
    [
      "duplicate binding",
      ready,
      (v) => v.destinations.push(v.destinations[0]),
      rebind,
    ],
    [
      "unsafe origin",
      ready,
      (v) => (v.origin = "https://person@example.invalid/"),
      unavailable,
    ],
    ["rejected document", ready, (v) => (v.reject = true), unavailable],
    [
      "cover without provenance",
      workCover,
      (v) => {
        delete v.stages.initial.blocks[0].sourceWorkId;
      },
      conflict,
    ],
    [
      "cover from another Work",
      workCover,
      (v) => {
        v.stages.initial.blocks[0].sourceWorkId = "another";
      },
      conflict,
    ],
    ["missing baseline", cover, (v) => (v.baselines = {}), unavailable],
    [
      "foreign baseline",
      cover,
      (v) => (v.baselines.volume.value.creatorId = "elsewhere"),
      conflict,
    ],
    [
      "unrelated media receipt",
      cover,
      (v) => (v.stages.initial.files[0].mediaKey = "unrelated"),
      conflict,
    ],
    [
      "foreign media",
      cover,
      (v) => (v.stages.initial.files[0].tenantId = "wrong"),
      conflict,
    ],
    [
      "wrong asset",
      follow,
      (v) => (v.stages.initial.blocks[0].sourceAssetId = "wrong"),
      conflict,
    ],
    [
      "unreviewed follow up attachment",
      follow,
      (v) => (v.stages.follow_up.blocks = v.stages.initial.blocks),
      conflict,
    ],
    [
      "missing private file",
      follow,
      (v) => (v.stages.initial.files = []),
      conflict,
    ],
    [
      "substituted link",
      ready,
      (v) => (v.renderResults[0][0].privateKey = "private/physical"),
      unavailable,
    ],
  ]) {
    const input = structuredClone(seed);
    alter(input);
    check("release destination guard " + name, input, error);
  }
}
