use super::*;

/// Inputs supplied by the authorized host after export policy checks.
/// The host must include all retained assets and the full collection
/// membership lists. Optional fields preserve absent vs. empty arrays.
pub struct Export<'a> {
    pub generated_at: &'a str,
    pub product: &'a str,
    pub tenant: &'a str,
    pub creator: &'a Value,
    pub works: &'a [Value],
    pub collections: &'a [Value],
    pub accounts: &'a [Value],
    pub retained: Option<&'a [Value]>,
    pub files: Option<&'a [Value]>,
    pub preparations: Option<&'a Value>,
}
impl Export<'_> {
    /// Apply the host's account projection to each record, drop memberships
    /// outside the requested Work set and validate the assembled document.
    /// To forbid partial exports, check completeness before calling this.
    pub fn assemble(
        &self,
        mut sanitize: impl FnMut(&Value) -> Result<Value>,
        announcement: impl Fn(&Value) -> bool,
    ) -> Result<Parsed> {
        let mut works = BTreeSet::new();
        for row in self.works {
            if !works.insert(id(&row["work"]["workId"])?) {
                return Err(Error::Duplicate);
            }
        }
        let mut collections = Vec::new();
        for row in self.collections {
            let members: Vec<_> = array(row, "works")?
                .iter()
                .filter(|link| {
                    link["workId"]
                        .as_str()
                        .is_some_and(|work| works.contains(work))
                })
                .collect();
            collections.push(json!({"collection":row["collection"],"works":members}));
        }
        let mut accounts = Vec::new();
        for a in self.accounts {
            let sanitized = sanitize(a)?;
            graph::credentials(&sanitized)?;
            accounts.push(sanitized)
        }
        let mut manifest = json!({"schema":SCHEMA,"schemaVersion":1,"generatedAt":self.generated_at,
            "source":{"product":self.product,"tenantId":self.tenant},"creator":self.creator,
            "works":self.works,"collections":collections,"integrationAccounts":accounts});
        if let Some(rows) = self.retained {
            manifest["retainedAssets"] = json!(rows)
        }
        if let Some(rows) = self.files {
            manifest["sourceFiles"] = json!(rows)
        }
        if let Some(archive) = self.preparations {
            manifest["contentPreparations"] = archive.clone()
        }
        parse(
            &serde_json::to_vec(&manifest).map_err(|_| Error::InvalidJson)?,
            announcement,
        )
    }
}
