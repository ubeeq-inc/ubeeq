use crate::{Code, Error, MAX_RESPONSE};
use reqwest::{
    Method, Url,
    header::{AUTHORIZATION, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, HeaderMap, HeaderValue},
};
use std::{future::Future, time::Duration};

/// Implementations may receive secret form fields, bearer headers and session URLs.
/// Never follow redirects, retry writes automatically or include requests in logs.
pub trait Transport: Sync {
    fn send(&self, request: Request) -> impl Future<Output = Result<Reply, TransportError>> + Send;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransportError {
    Unavailable,
    InvalidResponse,
}

pub struct Reply {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

pub struct Request(reqwest::Request);

fn header(s: &str) -> Result<HeaderValue, Error> {
    HeaderValue::from_str(s).map_err(|_| Code::InvalidInput.into())
}
impl Request {
    /// Inspect a validated request when implementing a private host transport.
    pub fn as_http(&self) -> &reqwest::Request {
        &self.0
    }

    pub(crate) fn new(token: &str, method: Method, url: Url) -> Result<Self, Error> {
        if token.is_empty() || !token.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(Code::InvalidInput.into());
        }
        let mut request = reqwest::Request::new(method, url);
        let mut auth = header(&format!("Bearer {token}"))?;
        auth.set_sensitive(true);
        request.headers_mut().insert(AUTHORIZATION, auth);
        Ok(Self(request))
    }

    pub(crate) fn token(data: String) -> Result<Self, Error> {
        let mut request = reqwest::Request::new(
            Method::POST,
            Url::parse("https://oauth2.googleapis.com/token").map_err(|_| Code::InvalidInput)?,
        );
        request.headers_mut().insert(
            CONTENT_TYPE,
            HeaderValue::from_static("application/x-www-form-urlencoded"),
        );
        *request.body_mut() = Some(data.into());
        Ok(Self(request))
    }

    pub(crate) fn initiation(
        mut self,
        size: u64,
        mime: &str,
        data: Vec<u8>,
    ) -> Result<Self, Error> {
        let headers = self.0.headers_mut();
        headers.insert(
            CONTENT_TYPE,
            HeaderValue::from_static("application/json; charset=UTF-8"),
        );
        headers.insert("x-upload-content-length", size.into());
        headers.insert("x-upload-content-type", header(mime)?);
        *self.0.body_mut() = Some(data.into());
        Ok(self)
    }

    pub(crate) fn upload(mut self, range: String, chunk: Option<Vec<u8>>) -> Result<Self, Error> {
        let headers = self.0.headers_mut();
        headers.insert(CONTENT_RANGE, header(&range)?);
        headers.insert(CONTENT_LENGTH, chunk.as_ref().map_or(0, Vec::len).into());
        if let Some(bytes) = chunk {
            headers.insert(
                CONTENT_TYPE,
                HeaderValue::from_static("application/octet-stream"),
            );
            *self.0.body_mut() = Some(bytes.into());
        }
        Ok(self)
    }
}

pub struct Https(reqwest::Client);
impl Https {
    pub fn new() -> Result<Self, Error> {
        reqwest::Client::builder()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(30))
            .build()
            .map(Self)
            .map_err(|_| Code::Transient.into())
    }
}
impl Transport for Https {
    async fn send(&self, request: Request) -> Result<Reply, TransportError> {
        let read_body = request.0.method() != Method::POST
            || request.0.url().host_str() == Some("oauth2.googleapis.com");
        let mut response = self
            .0
            .execute(request.0)
            .await
            .map_err(|_| TransportError::Unavailable)?;
        let mut reply = Reply {
            status: response.status().as_u16(),
            headers: response.headers().clone(),
            body: Vec::new(),
        };
        if read_body && response.status().is_success() {
            if response
                .content_length()
                .is_some_and(|n| n > MAX_RESPONSE as u64)
            {
                return Err(TransportError::InvalidResponse);
            }
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|_| TransportError::Unavailable)?
            {
                if chunk.len() > MAX_RESPONSE - reply.body.len() {
                    return Err(TransportError::InvalidResponse);
                }
                reply.body.extend_from_slice(&chunk);
            }
        }
        Ok(reply)
    }
}
