//! Private Creator views. Only the host can resolve an authorized native
//! cover to a short-lived preview URL. Capability reads must have no effects.
use super::*;
use ubeeq_ecmascript_date::{Utc, parse};

pub trait Presentation: Host {
    /// A failure reason must be safe for the current user.
    fn capabilities(
        &self,
        collection: &Value,
        state: &Value,
        actor: &str,
        endpoint: &Value,
    ) -> Result<Value>;
    /// Authorize the original and the rendition in the current scope.
    /// Never return a storage key or a credential as a fallback.
    fn cover_url(&self, _actor: &str, _cover: &Value, _desktop: &str) -> Result<Option<String>> {
        Ok(None)
    }
}

fn elapsed(now: i64, date: &Value) -> Option<i64> {
    let before = parse(date.as_str()?, &Utc)?;
    now.checked_sub(before as i64)
}
fn telemetry(state: &Value, conn: &Value, now: i64) -> Result<Value> {
    let identity = id(conn)?;
    let lag = latest_snapshot(state, conn).and_then(|s| elapsed(now, &s["observedAt"]));
    let mut oldest = Some(0i64);
    let mut conflicts = 0usize;
    for p in rows(state, "proposals")?
        .iter()
        .filter(|p| p["connectionId"] == identity)
    {
        if p["state"] == "BLOCKED" {
            conflicts += 1
        }
        if is(&p["state"], &["PENDING", "BLOCKED", "PARTIAL"]) {
            oldest = oldest
                .zip(elapsed(now, &p["createdAt"]))
                .map(|(a, b)| a.max(b))
        }
    }
    let (mut successful, mut failed, mut retries) = (0usize, 0usize, 0usize);
    for e in rows(state, "executions")?
        .iter()
        .filter(|e| e["connectionId"] == identity)
    {
        if e["state"] == "APPLIED" {
            successful += 1
        }
        if is(&e["state"], &["FAILED", "BLOCKED"]) {
            failed += 1
        }
        if e["attempt"].as_u64().is_some_and(|n| n > 1) {
            retries += 1
        }
    }
    Ok(
        json!({"connectionId":identity,"observationLagMs":lag,"oldestProposalAgeMs":oldest,
        "successfulExecutions":successful,"failedExecutions":failed,"conflicts":conflicts,
        "retries":retries,"paused":conn["lifecycle"]=="PAUSED"}),
    )
}

fn preview(
    host: &impl Presentation,
    actor: &str,
    out: &mut Value,
    key: &str,
    cover: &Value,
) -> Result<()> {
    if cover["kind"] == "native"
        && let Some(desktop) = cover["image"]["renditionKeys"]["desktop"]
            .as_str()
            .filter(|k| !k.is_empty())
        && let Some(url) = host
            .cover_url(actor, cover, desktop)?
            .filter(|s| !s.is_empty())
    {
        out[key] = json!(url);
    }
    Ok(())
}

/// Use fresh, committed state on both first delivery and replay. Return
/// this response only to the authorized actor with private, no-store caching.
pub fn render(
    host: &impl Presentation,
    c: &Value,
    state: &Value,
    actor: &str,
    result_id: Option<&str>,
) -> Result<Value> {
    requests::require(host, c, actor)?;
    state::validate_state(state)?;
    let native = native_metadata(c);
    let endpoints = host.endpoints(c, actor)?;
    let now = requests::now_ms(host)?;
    let mut covers = json!({});
    let mut capabilities = json!({});
    let mut metrics = vec![];
    let mut downstream = vec![];
    for conn in rows(state, "connections")?
        .iter()
        .filter(|v| v["lifecycle"] != "DETACHED")
    {
        let key = id(conn)?;
        capabilities[key] = host
            .capabilities(c, state, actor, &conn["endpoint"])
            .unwrap_or_else(|e| json!({"reason":e.message}));
        metrics.push(telemetry(state, conn, now)?);
        if conn["lifecycle"] == "ACTIVE" && conn["role"] == "DESTINATION" {
            let mut row =
                json!({"connectionId":key,"fields":conn["fields"],"activated":conn["activated"]});
            set_optional(&mut row, "title", conn["endpoint"]["title"].as_str());
            set_optional(&mut row, "policy", conn["policy"].as_str());
            downstream.push(row)
        }
    }
    preview(host, actor, &mut covers, "native", &native["cover"])?;
    for snapshot in rows(state, "snapshots")? {
        let cell = &snapshot["fields"]["cover"];
        if cell["available"] == true {
            preview(host, actor, &mut covers, id(snapshot)?, &cell["value"])?;
        }
    }
    let mut view = json!({"state":state,"telemetry":metrics,"coverPreviews":covers,
        "nativeValues":native,"nativeRevision":revision(c),"endpoints":endpoints,"capabilities":capabilities,
        "scope":"Collection title, description, and cover only. Collection contents, ordering, access, and Work publishing are managed separately.",
        "downstream":downstream});
    set_optional(&mut view, "resultId", result_id);
    Ok(view)
}
