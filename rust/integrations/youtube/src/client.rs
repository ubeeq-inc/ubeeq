use crate::{
    CHUNK_UNIT, Code, Error, Https, MAX_CHUNK, MAX_RESPONSE, Metadata, Reply, Request, Session,
    Transport, TransportError, Video, check_size,
    session::{PATH, video_id},
};
use reqwest::{Method, Url};
use serde_json::Value;

pub struct Client<T = Https>(pub(crate) T);

impl Client<Https> {
    pub fn new() -> Result<Self, Error> {
        Ok(Self(Https::new()?))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub offset: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video_id: Option<String>,
}

fn one_header<'a>(reply: &'a Reply, key: &str) -> Result<Option<&'a str>, Error> {
    let mut values = reply.headers.get_all(key).iter();
    let value = values
        .next()
        .map(|h| h.to_str())
        .transpose()
        .map_err(|_| Code::InvalidResponse)?;
    if values.next().is_some() {
        return Err(Code::InvalidResponse.into());
    }
    Ok(value)
}

fn json(reply: &Reply) -> Result<Value, Error> {
    let invalid = || Error::response(Code::InvalidResponse, reply.status);
    if reply.body.len() > MAX_RESPONSE {
        return Err(invalid());
    }
    let body: Value = serde_json::from_slice(&reply.body).map_err(|_| invalid())?;
    if !body.is_object() {
        return Err(invalid());
    }
    Ok(body)
}

fn progress(reply: &Reply, size: u64) -> Result<Progress, Error> {
    if reply.status == 308 {
        let offset = match one_header(reply, "range")? {
            None => 0,
            Some(s) => s
                .strip_prefix("bytes=0-")
                .filter(|v| v.bytes().all(|c| c.is_ascii_digit()))
                .and_then(|v| v.parse::<u64>().ok())
                .filter(|end| *end < size)
                .map(|end| end + 1)
                .ok_or(Code::InvalidResponse)?,
        };
        return Ok(Progress {
            offset,
            video_id: None,
        });
    }
    let body = json(reply)?;
    let id = body["id"]
        .as_str()
        .filter(|id| video_id(id))
        .ok_or(Code::InvalidResponse)?;
    Ok(Progress {
        offset: size,
        video_id: Some(id.to_owned()),
    })
}

fn quota(data: &[u8]) -> bool {
    if data.len() > MAX_RESPONSE {
        return false;
    }
    serde_json::from_slice::<Value>(data).ok().is_some_and(|v| {
        v["error"]["errors"].as_array().is_some_and(|reasons| {
            reasons.iter().any(|item| {
                matches!(
                    item["reason"].as_str(),
                    Some("quotaExceeded" | "rateLimitExceeded" | "userRateLimitExceeded")
                )
            })
        })
    })
}

impl<T: Transport> Client<T> {
    pub(crate) async fn read_json<R: for<'de> serde::Deserialize<'de>>(
        &self,
        req: Request,
        bad_request: Code,
    ) -> Result<R, Error> {
        let reply = self.0.send(req).await.map_err(|e| match e {
            TransportError::Unavailable => Code::Transient,
            TransportError::InvalidResponse => Code::InvalidResponse,
        })?;
        let status = reply.status;
        if status != 200 {
            let code = match status {
                400 => bad_request,
                401 => Code::Authentication,
                403 if bad_request == Code::Rejected && quota(&reply.body) => Code::RateLimit,
                429 => Code::RateLimit,
                500..=599 => Code::Transient,
                _ => Code::Rejected,
            };
            let retry_after_seconds = reply
                .headers
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.trim().parse().ok())
                .filter(|v| *v > 0);
            return Err(Error {
                code,
                status: Some(status),
                retry_after_seconds,
            });
        }
        if reply.body.len() > MAX_RESPONSE {
            return Err(Code::InvalidResponse.into());
        }
        serde_json::from_slice(&reply.body).map_err(|_| Code::InvalidResponse.into())
    }

    pub fn with_transport(transport: T) -> Self {
        Self(transport)
    }

    async fn send(&self, request: Request) -> Result<Reply, Error> {
        let start = request.as_http().method() == Method::POST;
        let reply = self.0.send(request).await.map_err(|e| match (start, e) {
            (true, _) => Code::AmbiguousInitiation,
            (_, TransportError::InvalidResponse) => Code::InvalidResponse,
            (_, TransportError::Unavailable) => Code::Transient,
        })?;
        let status = reply.status;
        let code = match status {
            200..=299 | 308 => return Ok(reply),
            401 => Code::Authentication,
            429 => Code::RateLimit,
            404 | 410 => Code::SessionExpired,
            300..=399 | 500..=599 if start => Code::AmbiguousInitiation,
            500..=599 => Code::Transient,
            _ => Code::Rejected,
        };
        let retry_after_seconds = one_header(&reply, "retry-after")
            .ok()
            .flatten()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|v| *v > 0);
        Err(Error {
            code,
            status: Some(status),
            retry_after_seconds,
        })
    }

    /// Only call after recording a unique initiation attempt durably.
    pub async fn initiate(
        &self,
        token: &str,
        size: u64,
        mime: &str,
        metadata: &Metadata,
    ) -> Result<Session, Error> {
        check_size(size)?;
        metadata.validate(mime)?;
        let url=Url::parse(&format!("https://www.googleapis.com{PATH}?uploadType=resumable&part=snippet,status&notifySubscribers={}",metadata.notify_subscribers)).map_err(|_|Code::InvalidInput)?;
        let body = serde_json::to_vec(&metadata.payload()).map_err(|_| Code::InvalidInput)?;
        let request = Request::new(token, Method::POST, url)?.initiation(size, mime, body)?;
        let response = self.send(request).await?;
        if response.status == 308 {
            return Err(Code::AmbiguousInitiation.into());
        }
        one_header(&response, "location")
            .ok()
            .flatten()
            .and_then(|location| Session::parse(location).ok())
            .ok_or(Code::AmbiguousInitiation.into())
    }

    pub async fn query(
        &self,
        token: &str,
        session: &Session,
        size: u64,
    ) -> Result<Progress, Error> {
        check_size(size)?;
        let request = Request::new(token, Method::PUT, session.0.clone())?
            .upload(format!("bytes */{size}"), None)?;
        progress(&self.send(request).await?, size)
    }

    pub async fn upload_chunk(
        &self,
        token: &str,
        session: &Session,
        size: u64,
        offset: u64,
        bytes: Vec<u8>,
    ) -> Result<Progress, Error> {
        check_size(size)?;
        let len = bytes.len();
        let next = offset.checked_add(len as u64).ok_or(Code::InvalidInput)?;
        if len == 0
            || len > MAX_CHUNK
            || next > size
            || (next < size && !len.is_multiple_of(CHUNK_UNIT))
        {
            return Err(Code::InvalidInput.into());
        }
        let range = format!("bytes {offset}-{}/{size}", next - 1);
        let request =
            Request::new(token, Method::PUT, session.0.clone())?.upload(range, Some(bytes))?;
        progress(&self.send(request).await?, size)
    }

    /// Read a single, exact remote identity and retain only the fields used
    /// for reconciliation. A receipt alone cannot prove the reviewed policy.
    pub async fn video(&self, token: &str, id: &str) -> Result<Video, Error> {
        if !video_id(id) {
            return Err(Code::InvalidInput.into());
        }
        let url=Url::parse(&format!("https://www.googleapis.com/youtube/v3/videos?part=snippet,status,processingDetails&id={id}")).map_err(|_|Code::InvalidInput)?;
        let reply = self.send(Request::new(token, Method::GET, url)?).await?;
        if reply.status == 308 {
            return Err(Code::InvalidResponse.into());
        }
        let body = json(&reply)?;
        let mut matches = body["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|v| v["id"] == id);
        let video = matches.next().ok_or(Error::response(Code::Rejected, 404))?;
        if matches.next().is_some() {
            return Err(Code::InvalidResponse.into());
        }
        Ok(Video(serde_json::json!({
            "snippet":{
                "channelId":video["snippet"]["channelId"],
                "title":video["snippet"]["title"],
                "description":video["snippet"]["description"],
                "publishedAt":video["snippet"]["publishedAt"]
            },
            "processingDetails":{"processingStatus":video["processingDetails"]["processingStatus"]},
            "status":video["status"]
        })))
    }
}
