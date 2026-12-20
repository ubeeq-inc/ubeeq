//! One-shot upload ticket creation and final video settings. The owner of
//! each publication must fence writes and reconcile ambiguous outcomes.
use crate::{
    Error,
    outcome::UploadFailure,
    upload::{MAX_SAFE_INTEGER, upload_url},
    video::video_url,
};
use reqwest::{Client, ClientBuilder, RequestBuilder, Response};
use serde_json::{Value, json};
use std::time::Duration;

const LIMIT: usize = 1024 * 1024;

/// The upload link is a bearer capability. Keep it out of logs and queues.
pub struct UploadTicket {
    pub video_id: String,
    pub video_uri: String,
    pub upload_link: String,
}

pub struct VideoSettings<'a> {
    pub title: &'a str,
    pub description: Option<&'a str>,
    pub privacy: &'a str,
    pub embed_domains: &'a [String],
    pub downloads_allowed: bool,
}

pub struct UploadClient(Client);

impl UploadClient {
    pub fn new() -> Result<Self, Error> {
        Self::with_builder(Client::builder())
    }

    /// A trusted host can supply TLS roots and DNS resolution for its
    /// environment. The client enforces HTTPS and never follows redirects.
    pub fn with_builder(builder: ClientBuilder) -> Result<Self, Error> {
        Ok(Self(
            builder
                .https_only(true)
                .redirect(reqwest::redirect::Policy::none())
                .retry(reqwest::retry::never())
                .timeout(Duration::from_secs(15))
                .build()?,
        ))
    }

    /// Create a private ticket once. A missing or malformed reply after
    /// submission leaves the remote outcome unknown.
    pub async fn create_private_ticket(
        &self,
        token: &str,
        length: u64,
        title: &str,
        description: Option<&str>,
    ) -> Result<UploadTicket, Error> {
        let body = ticket_request(length, title, description)?;
        let request = self.0.post("https://api.vimeo.com/me/videos");
        let response = send(request, token, Some(body)).await?;
        parse_ticket(&read_metadata(response).await?)
    }

    /// Check the same remote identity and its current visibility before
    /// resuming an existing upload.
    pub async fn verify_private(&self, token: &str, uri: &str) -> Result<(), Error> {
        let request = self.0.get(video_url(uri)?);
        let response = send(request, token, None).await?;
        let value = read_metadata(response).await?;
        private_video(&value, uri)
    }

    /// Issue the reviewed settings exactly once. All audience and download
    /// choices have to be explicit.
    pub async fn configure(
        &self,
        token: &str,
        uri: &str,
        settings: &VideoSettings<'_>,
    ) -> Result<(), Error> {
        let request = self.0.patch(video_url(uri)?);
        send(request, token, Some(settings_request(settings)?)).await?;
        Ok(())
    }
}

async fn send(
    request: RequestBuilder,
    token: &str,
    body: Option<Value>,
) -> Result<Response, Error> {
    if token.trim().is_empty() || token.chars().any(char::is_control) {
        return Err("Missing or malformed Vimeo credential".into());
    }
    let request = request.bearer_auth(token).header(
        reqwest::header::ACCEPT,
        "application/vnd.vimeo.*+json;version=3.4",
    );
    let request = match body {
        None => request,
        Some(value) => request
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(serde_json::to_vec(&value)?),
    };
    let response = request.send().await.map_err(|_| UploadFailure::Transport)?;
    if !response.status().is_success() {
        return Err(UploadFailure::Http(response.status().as_u16()).into());
    }
    Ok(response)
}

async fn read_metadata(mut response: Response) -> Result<Value, Error> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| UploadFailure::Transport)?
    {
        if chunk.len() > LIMIT - bytes.len() {
            return Err(UploadFailure::InvalidTicket.into());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(serde_json::from_slice(&bytes).map_err(|_| UploadFailure::InvalidTicket)?)
}

fn ticket_request(length: u64, title: &str, description: Option<&str>) -> Result<Value, Error> {
    if !(1..=MAX_SAFE_INTEGER).contains(&length) || title.trim().is_empty() {
        return Err("Invalid Vimeo source or title".into());
    }
    let mut body = json!({
        "upload":{"approach":"tus","size":length},
        "name":title,
        "privacy":{"view":"nobody","download":false}
    });
    if let Some(value) = description {
        body["description"] = json!(value);
    }
    Ok(body)
}

fn private_video(value: &Value, uri: &str) -> Result<(), Error> {
    if value["uri"] != uri
        || value["privacy"]["view"] != "nobody"
        || value["privacy"]["download"] != false
    {
        return Err(UploadFailure::UnverifiedPrivacy.into());
    }
    Ok(())
}

fn parse_ticket(value: &Value) -> Result<UploadTicket, Error> {
    let uri = value["uri"].as_str().ok_or(UploadFailure::InvalidTicket)?;
    video_url(uri).map_err(|_| UploadFailure::InvalidTicket)?;
    private_video(value, uri)?;
    let link = value["upload"]["upload_link"]
        .as_str()
        .ok_or(UploadFailure::InvalidTicket)?;
    upload_url(link).map_err(|_| UploadFailure::InvalidTicket)?;
    Ok(UploadTicket {
        video_id: uri["/videos/".len()..].into(),
        video_uri: uri.into(),
        upload_link: link.into(),
    })
}

fn settings_request(input: &VideoSettings<'_>) -> Result<Value, Error> {
    if input.title.trim().is_empty()
        || !matches!(
            input.privacy,
            "nobody" | "anybody" | "disable" | "password" | "unlisted" | "users"
        )
        || input.embed_domains.iter().any(|s| s.trim().is_empty())
    {
        return Err("Invalid Vimeo settings".into());
    }
    let mut body = json!({
        "name":input.title,
        "privacy":{"view":input.privacy,"download":input.downloads_allowed},
        "embed":{"domains":input.embed_domains}
    });
    if let Some(value) = input.description {
        body["description"] = json!(value);
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ticket() -> Value {
        json!({
            "uri":"/videos/123",
            "privacy":{"view":"nobody","download":false},
            "upload":{"upload_link":"https://files.tus.vimeo.com/upload/123?token=secret"}
        })
    }

    #[test]
    fn requests_private_sized_tickets_with_optional_descriptions() {
        let value = ticket_request(7, "Title", None).unwrap();
        assert_eq!(
            value,
            json!({
                "name":"Title","upload":{"approach":"tus","size":7},
                "privacy":{"view":"nobody","download":false}
            })
        );
        assert_eq!(
            ticket_request(4, "Title", Some("")).unwrap()["description"],
            ""
        );
        assert!(ticket_request(0, "Title", None).is_err());
        assert!(ticket_request(MAX_SAFE_INTEGER + 1, "Title", None).is_err());
    }

    #[test]
    fn checks_identity_and_private_readback() {
        let result = parse_ticket(&ticket()).unwrap();
        assert_eq!(result.video_id, "123");
        assert_eq!(result.video_uri, "/videos/123");
        assert!(private_video(&ticket(), "/videos/124").is_err());
        for privacy in [
            Value::Null,
            json!({"view":"nobody"}),
            json!({"view":"anybody","download":false}),
            json!({"view":"nobody","download":true}),
        ] {
            let mut value = ticket();
            value["privacy"] = privacy;
            let error = parse_ticket(&value).err().unwrap();
            assert_eq!(
                error.downcast_ref::<UploadFailure>(),
                Some(&UploadFailure::UnverifiedPrivacy)
            );
        }
    }

    #[test]
    fn rejects_foreign_capabilities_and_malformed_video_ids_without_echoing_them() {
        let mut foreign = ticket();
        foreign["upload"]["upload_link"] = json!("https://other.test/?key=secret");
        let mut bad_id = ticket();
        bad_id["uri"] = json!("/videos/123?secret");
        for value in [foreign, bad_id, json!({})] {
            let error = parse_ticket(&value).err().unwrap();
            assert!(!format!("{error:?}").contains("secret"));
            assert_eq!(
                error.downcast_ref::<UploadFailure>(),
                Some(&UploadFailure::InvalidTicket)
            );
        }
    }

    #[test]
    fn requires_explicit_final_visibility_and_download_settings() {
        let mut settings = VideoSettings {
            title: "Review",
            description: None,
            privacy: "unlisted",
            embed_domains: &["example.test".into()],
            downloads_allowed: false,
        };
        assert_eq!(
            settings_request(&settings).unwrap(),
            json!({
                "name":"Review","privacy":{"view":"unlisted","download":false},
                "embed":{"domains":["example.test"]}
            })
        );
        settings.privacy = "";
        assert!(settings_request(&settings).is_err());
        settings.privacy = "unknown";
        assert!(settings_request(&settings).is_err());
    }
}
