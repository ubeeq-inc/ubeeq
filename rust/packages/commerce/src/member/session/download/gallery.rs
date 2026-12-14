use super::*;
pub enum Selection<'a> {
    Purchase(&'a str),
    Gift(&'a str),
}
pub struct Gallery {
    pub offer: V,
    id: String,
    title: String,
    photos: Vec<V>,
    downloads: Vec<String>,
}
impl Links {
    /// Refresh this member's collections and claim gifts before selecting
    /// a gallery. Use the current customer binding inside the final read.
    pub fn gallery(
        &self,
        tx: &impl Transaction,
        config: &Config<'_>,
        actor: &Actor<'_>,
        selection: Selection<'_>,
        at: OffsetDateTime,
    ) -> Result<Decision<Gallery>> {
        let member = actor.customer(tx, config, at, None)?;
        let customer = string(&member["id"])?;
        let (kind, field, id) = match selection {
            Selection::Purchase(id) => ("purchase", "purchaseId", id),
            Selection::Gift(id) => ("gift", "giftId", id),
        };
        let Some(row) = tx.get(kind, id)? else {
            return Ok(Err(Denied::MissingPurchase));
        };
        if row["deploymentId"] != tx.deployment()
            || row["customerId"] != customer
            || row["id"] != id
        {
            return Ok(Err(Denied::MissingPurchase));
        }
        let Some(offer) = tx.get("offer", string(&row["offerVersionId"])?)? else {
            return Ok(Err(Denied::MissingPurchase));
        };
        let content = match row["contentOfferVersionId"].as_str() {
            Some(key) => tx.get("offer", key)?.ok_or(Error::InvalidRecord)?,
            None => offer.clone(),
        };
        if !same(&offer, &row) || !same(&content, &row) || content["offerId"] != offer["offerId"] {
            return Err(Error::ForeignScope);
        }
        let now = stamp(at)?;
        let mut grants = vec![];
        for grant in tx.list("entitlement")? {
            if grant[field] == id
                && grant["customerId"] == customer
                && same(&row, &grant)
                && active(&grant, &now)?
            {
                grants.push(grant);
            }
        }
        if !grants.iter().any(|g| g["benefit"]["type"] == "gallery") {
            return Ok(Err(Denied::Gallery));
        }
        let mut photos = vec![];
        for file in array(&content["files"])? {
            let Some(asset) = tx.get("asset", string(file)?)? else {
                continue;
            };
            if !same(&asset, &row) || asset["id"] != *file {
                return Err(Error::ForeignScope);
            }
            if asset["state"] != "available"
                || !asset["contentType"]
                    .as_str()
                    .is_some_and(|t| t.starts_with("image/"))
            {
                continue;
            }
            let includes = |g: &V| {
                g["assetIds"]
                    .as_array()
                    .is_some_and(|ids| ids.contains(file))
            };
            if !grants.iter().any(includes) {
                continue;
            }
            let download = grants
                .iter()
                .any(|g| includes(g) && g["benefit"]["type"] == "download");
            let link = self.issue(&asset, customer, at)?;
            photos.push(
                json!({"id":file,"label":asset["label"],"url":link["url"],"download":download}),
            );
        }
        let mut downloads = Vec::new();
        for grant in grants.iter().filter(|g| g["benefit"]["type"] == "package") {
            for key in array(&grant["assetIds"])? {
                let asset_id = string(key)?;
                if !downloads.iter().any(|s| s == asset_id)
                    && tx
                        .get("asset", asset_id)?
                        .is_some_and(|a| same(&a, &row) && a["state"] == "available")
                {
                    downloads.push(asset_id.to_owned());
                }
            }
        }
        Ok(Ok(Gallery {
            offer,
            id: id.to_owned(),
            title: string(&content["title"])?.to_owned(),
            photos,
            downloads,
        }))
    }
}
fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

impl Gallery {
    /// Render the single purchase teaser and the standard accessible viewer.
    /// The host supplies the current public cover, if one is available.
    pub fn render(&self, cover: Option<(&str, &str)>) -> Result<V> {
        use std::fmt::Write;
        let id = escape(&self.id);
        let title = escape(&self.title);
        let count = format!(
            "{} image{}",
            self.photos.len(),
            if self.photos.len() == 1 { "" } else { "s" }
        );
        let mut preview = match cover {
            Some((url, alt)) if url.starts_with("/api/commerce/collection-covers/") => format!(
                r#"<img src="{}" alt="{}" loading="lazy">"#,
                escape(url),
                escape(alt)
            ),
            _ => String::new(),
        };
        let mut buttons = String::new();
        if !self.downloads.is_empty() {
            buttons.push_str(r#"<div class="website-gallery-downloads" role="group" aria-label="Collection downloads">"#);
            for key in &self.downloads {
                write!(
                    buttons,
                    r#"<button type="button" data-gallery-download="{}">Download ZIP</button>"#,
                    escape(key)
                )
                .unwrap();
            }
            buttons.push_str("</div>");
        }
        let mut photos = String::new();
        for p in &self.photos {
            let key = escape(string(&p["id"])?);
            let label = escape(p["label"].as_str().ok_or(Error::InvalidRecord)?);
            let url = escape(string(&p["url"])?);
            let display = format!("{url}&amp;rendition=display");
            if preview.is_empty() {
                preview = format!(r#"<img src="{display}" alt="" loading="lazy">"#);
            }
            write!(
                photos,
                r#"<figure data-gallery-photo data-original-asset="{key}""#
            )
            .unwrap();
            if p["download"] == true {
                write!(photos, r#" data-download-asset="{key}""#).unwrap();
            }
            if !label.is_empty() {
                write!(photos, r#" data-photo-title="{label}""#).unwrap();
            }
            write!(photos,r#"><img data-gallery-full data-src="{display}" alt="{label}" loading="lazy"><img data-gallery-thumb data-src="{url}&amp;rendition=thumbnail" alt="" loading="lazy"></figure>"#).unwrap();
        }
        if preview.is_empty() {
            preview
                .push_str(r#"<span class="website-gallery-empty-cover">No preview image</span>"#);
        }
        let html = format!(
            concat!(
                r#"<section class="website-gallery-group" data-gallery-root><div class="website-gallery-tiles"><article class="website-gallery-teaser"><a class="website-gallery-tile" href="/commerce/purchases" data-gallery-open="{id}"><span class="website-gallery-cover">{preview}<span class="website-gallery-count">{count}</span><span class="website-gallery-view">▶ View gallery</span></span><span class="website-gallery-tile-title">{title}</span></a><p class="website-gallery-tile-count">{count}</p></article></div><div hidden data-gallery-data><div data-gallery-entry="{id}"><h3 data-gallery-title>{title}</h3><div data-gallery-links>{buttons}</div>{photos}</div></div>"#,
                include_str!("viewer.html"),
                "</section>"
            ),
            id = id,
            preview = preview,
            count = count,
            title = title,
            buttons = buttons,
            photos = photos
        );
        Ok(json!({"html":html,"refreshAfterSeconds":240}))
    }
}
