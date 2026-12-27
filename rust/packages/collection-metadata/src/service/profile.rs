//! Local profile edits enter the same outgoing proposal pipeline as
//! accepted incoming changes, without granting authority to legacy links.
use super::*;

/// Prepare an authorized title, description or cover patch. The host
/// supplies the scoped collection and metadata snapshot, validates any
/// saved cover's ownership, and must atomically guard and persist the
/// returned plan. The host advances the metadata state revision once
/// alongside its enclosing command. No connection is created here.
///
/// Returns `None` for an equivalent edit after validation. In that case
/// no metadata revision, observation, proposal or audit is produced.
pub fn prepare_native_edit(
    host: &mut impl Host,
    collection: &Value,
    state: &Value,
    actor: &str,
    patch: &Value,
) -> Result<Option<Plan>> {
    let graph = empty_graph();
    let mut editor = Editor::open(host, collection, state, &graph, actor, true)?;
    let next = apply_native_metadata(collection, patch, &editor.host.now())?;
    let before = native_metadata(collection);
    let after = native_metadata(&next);
    let fields: Vec<_> = FIELDS
        .into_iter()
        .filter(|f| metadata_hash(&before[f.name()]) != metadata_hash(&after[f.name()]))
        .collect();
    if fields.is_empty() {
        return Ok(None);
    }
    assert_editable_metadata(&editor.state, &fields)?;
    if editor.state["initialized"] != true {
        let identities = editor.host.legacy(collection)?.publication_identities;
        editor.initialize_publications(collection, identities)?;
    }
    editor.accepted(&next, actor)?;
    editor.audit(&next, actor, "metadata.native.edited", None, None, None)?;
    editor.finish(Some(next), None).map(Some)
}
