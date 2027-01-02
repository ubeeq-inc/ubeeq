use super::*;

// This path cannot attach a caller's originals or choose a URL. The host
// renders the numbered swatches using its own packaged font.
const COLORS: [[u8; 3]; 4] = [
    [0x70, 0x53, 0x91],
    [0x18, 0x7f, 0x86],
    [0x9b, 0x3d, 0x58],
    [0x37, 0x5a, 0x91],
];

impl Plan<'_> {
    pub(super) fn batch(&self, index: usize, thread: Option<String>) -> Batch {
        use Format::*;
        let app = self.app;
        let number = index + 1;
        let (title, content) = match self.format {
            SeparateWorks => (
                format!("{app} test publication — four Works"),
                format!(
                    "**Test Work {number} of 4 — Midnight Horizons**\nFictional sample artwork {number}. This tests publishing a separate Work message with its image.\nTEST ONLY: no Works are added to your content library."
                ),
            ),
            Gallery => (
                format!("{app} test publication — four-image gallery"),
                String::from(
                    "**Midnight Horizons — four-image preview gallery**\nFour sample previews together in one post. Compare this gallery with the four separate Work messages.\nTEST ONLY: fictional images; no Works are added to your content library.",
                ),
            ),
            Promotion => (
                format!("{app} test announcement"),
                format!(
                    "**Midnight Horizons — sample collection preview**\nDiscover two sneak peeks from an imaginary collection of stories and artwork. Follow the main preview card to explore the sample collection, or try another destination below.\n\n{} #promo-preview #sample-collection\nTEST ONLY: fictional copy and example.com destinations.",
                    self.tag
                ),
            ),
            Text | Rich => (
                format!("{app} test announcement"),
                format!("{app} test announcement — this is a text-only connection test."),
            ),
        };
        let files = match self.format {
            Gallery | SeparateWorks => 4,
            Promotion => 2,
            _ => 0,
        };
        let images = (0..files)
            .filter(|&n| self.format != SeparateWorks || n == index)
            .map(|n| {
                let i = n + 1;
                Sample {
                    filename: format!("test-sample-{i}.png"),
                    color: COLORS[n],
                    label: if self.format == SeparateWorks {
                        format!("TEST WORK {i} / 4")
                    } else {
                        format!("TEST IMAGE {i} / {files}")
                    },
                }
            })
            .collect::<Vec<_>>();
        let mut payload = json!({"content":content,"allowed_mentions":{"parse":[],"users":[],"roles":[],"replied_user":false}});
        {
            payload["attachments"] = json!(
                images
                    .iter()
                    .enumerate()
                    .map(|(id, file)| json!({"id":id,"filename":file.filename}))
                    .collect::<Vec<_>>()
            );
        }
        match self.format {
            Rich => {
                payload["embeds"] = json!([{"title":format!("{app} rich preview test"),"description":"A formatted preview sent to this Discord destination."}])
            }
            Promotion => {
                payload["embeds"] = json!([
                    {"title":"View the full collection →","description":"Discover the complete Midnight Horizons collection. Sample destination only.","url":"https://example.com/collection","color":0x705391,"image":{"url":"attachment://test-sample-1.png"}},
                    {"image":{"url":"attachment://test-sample-2.png"}}
                ]);
                payload["components"] = json!([{"type":1,"components":[
                    {"type":2,"style":5,"label":"Visit the website","url":"https://example.com/website"},
                    {"type":2,"style":5,"label":"Explore the creator Space","url":"https://example.com/space"}
                ]}]);
            }
            _ => (),
        }
        Batch {
            payload,
            images,
            open_forum: (self.forum && index == 0).then_some(title),
            thread,
        }
    }
}
