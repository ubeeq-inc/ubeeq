//! Read the published version, payment identity and private files together.
//! The host still checks current authorization, holds and collection policy.
use super::*;

/// Private review input. Only the offer and the public payment identifiers
/// belong in the review fingerprint. Asset rows are for host policy checks.
pub struct OfferReview {
    pub snapshot: V,
    pub assets: Vec<V>,
}

impl Manager<'_> {
    /// Resolve an exact version under this Creator. A missing, retired or
    /// inaccessible offer supplies no evidence. Connections and files are
    /// read in this same transaction. No customer or payment is created.
    pub fn review_offer(&self, tx: &impl Transaction, id: &str) -> Result<Option<OfferReview>> {
        if self.0.deployment != tx.deployment() {
            return Err(Error::ForeignScope);
        }
        if id.is_empty() {
            return Err(Error::InvalidRecord);
        }
        let Some(offer) = tx.get("offer", id)? else {
            return Ok(None);
        };
        if offer["deploymentId"] != tx.deployment() || offer["id"] != id {
            return Err(Error::ForeignScope);
        }
        if !self.owns(&offer) || offer["published"] != true {
            return Ok(None);
        }
        if !matches!(offer["environment"].as_str(), Some("sandbox" | "live"))
            || !matches!(offer["version"].as_u64(), Some(1..=9007199254740991))
        {
            return Err(Error::InvalidRecord);
        }
        let account = string(&offer["connectionId"])?;
        let app = tx
            .checkout_connection(account)?
            .ok_or(Error::AccountUnavailable)?;
        if app["id"] != account || !same(&app, &offer) {
            return Err(Error::ForeignScope);
        }
        if !publication::accepts_checkouts(&app) {
            return Err(Error::AccountUnavailable);
        }
        // Publication stores the empty string for an unassigned merchant.
        // Preserve the source payment projection, including an absent key.
        let mut connection = json!({"id":account});
        let merchant = match app.get("merchantId") {
            Some(value) => {
                let id = value.as_str().ok_or(Error::InvalidRecord)?;
                connection["merchantId"] = value.clone();
                id
            }
            None => "",
        };
        if offer["merchantId"] != merchant {
            return Err(Error::IdentityConflict);
        }
        let benefits = array(&offer["benefits"])?;
        let files = array(&offer["files"])?;
        if benefits.is_empty() || benefits.len() > 2000 || files.len() > 1000 {
            return Err(Error::InvalidRecord);
        }
        let mut assets = Vec::with_capacity(files.len());
        for file in files {
            let asset = tx.get("asset", string(file)?)?.ok_or(Error::InvalidAsset)?;
            if asset["id"] != *file || !same(&asset, &offer) {
                return Err(Error::ForeignScope);
            }
            if asset["state"] != "available" || asset["publicPreview"] != false {
                return Err(Error::InvalidAsset);
            }
            assets.push(asset);
        }
        if benefits.iter().any(|b| b["type"] == "package") {
            crate::settlement::package_size(tx, &offer)?;
        }
        Ok(Some(OfferReview {
            snapshot: json!({"offer":offer,"connection":connection}),
            assets,
        }))
    }
}
