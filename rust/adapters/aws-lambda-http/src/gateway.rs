//! API Gateway proxy events and buffered HTTP responses. The caller owns
//! authentication, route selection, body limits and any application errors.
//! Do not use a reconstructed URL or parsed body as signature evidence.
use base64::{Engine, engine::general_purpose::STANDARD};
use bytes::Bytes;
use http::{Method, Request, Response, StatusCode};
use serde_json::{Value, json};

mod headers;
mod query;
#[cfg(test)]
mod tests;

/// Payload format used for the reply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Version {
    /// REST APIs, including unversioned proxy events.
    Rest,
    /// HTTP APIs with payload format 2.0.
    Http,
}

/// A transport error never includes request or response contents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidEvent,
    InvalidRequestHeaders,
    InvalidBody,
    InvalidTarget,
    InvalidResponseHeaders,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::InvalidEvent => "Invalid gateway envelope",
            Self::InvalidRequestHeaders => "Invalid gateway request headers",
            Self::InvalidBody => "Invalid gateway body",
            Self::InvalidTarget => "Invalid gateway request target",
            Self::InvalidResponseHeaders => "Invalid gateway response headers",
        })
    }
}
impl std::error::Error for Error {}

struct Route<'a> {
    version: Version,
    path: &'a str,
    method: &'a str,
}

fn nonempty(value: &Value) -> Option<&str> {
    value.as_str().filter(|v| !v.is_empty())
}

fn route(event: &Value) -> Route<'_> {
    let context = &event["requestContext"]["http"];
    let http = event["version"] == "2.0";
    // Local callers can supply a raw path without a version or REST path.
    let local =
        event["version"].is_null() && event["path"].is_null() && event["rawPath"].is_string();
    let path = nonempty(&event["requestPath"])
        .or_else(|| nonempty(&event[if http || local { "rawPath" } else { "path" }]))
        .unwrap_or("/");
    let method = if http || local {
        context["method"].as_str().or_else(|| {
            if local {
                event["httpMethod"].as_str()
            } else {
                None
            }
        })
    } else {
        event["httpMethod"].as_str()
    };
    Route {
        version: if http { Version::Http } else { Version::Rest },
        path,
        method: method.filter(|s| !s.is_empty()).unwrap_or("GET"),
    }
}

/// Align existing method and path aliases before passing an event to
/// multiple routers. Preserve the input headers, raw query and body. This
/// convenience function does not validate the envelope or confer authority.
pub fn route_event(mut event: Value) -> Value {
    if !event.is_object() {
        return event;
    }
    let selected = route(&event);
    let http = selected.version == Version::Http;
    let method = Value::from(selected.method);
    let path = Value::from(selected.path);
    let context = &event["requestContext"];
    if context["http"].is_object()
        || (http && (context.is_null() || context.is_object()) && context["http"].is_null())
    {
        event["requestContext"]["http"]["method"] = method.clone();
    }
    if !http || event.get("httpMethod").is_some() {
        event["httpMethod"] = method;
    }
    if !http || event.get("path").is_some() {
        event["path"] = path.clone();
    }
    if http || event.get("rawPath").is_some() {
        event["rawPath"] = path;
    }
    event
}

/// Application input. Retain the original gateway envelope for verification
/// of the caller, raw parameters and other request metadata.
pub struct Incoming {
    pub request: Request<Bytes>,
    pub source_ip: Option<String>,
    pub event: Value,
    pub version: Version,
}

impl Incoming {
    /// Parse an API Gateway event. Require an explicit 2.0 HTTP context
    /// and a relative request target. Do not accept load balancer events.
    pub fn parse(event: Value) -> Result<Self, Error> {
        let context = &event["requestContext"];
        if !event.is_object()
            || !matches!(event.get("version"), None | Some(Value::Null))
                && event["version"] != "1.0"
                && event["version"] != "2.0"
            || (!context.is_null() && !context.is_object())
            || context.get("elb").is_some()
        {
            return Err(Error::InvalidEvent);
        }
        for field in [
            &event["requestPath"],
            &event["path"],
            &event["rawPath"],
            &event["httpMethod"],
            &context["http"]["method"],
        ] {
            if !field.is_null() && !field.is_string() {
                return Err(Error::InvalidEvent);
            }
        }
        let Route {
            version,
            method,
            path,
        } = route(&event);
        if version == Version::Http && !context["http"].is_object() {
            return Err(Error::InvalidEvent);
        }
        let remote = match version {
            Version::Http => &context["http"]["sourceIp"],
            Version::Rest => &context["identity"]["sourceIp"],
        };
        let source_ip = remote.as_str().map(str::to_owned);
        let method = Method::from_bytes(method.as_bytes()).map_err(|_| Error::InvalidEvent)?;
        let uri = query::target(version, path, &event)?;
        let body = match &event["body"] {
            Value::Null => Bytes::new(),
            Value::String(value) if event["isBase64Encoded"] == true => {
                Bytes::from(STANDARD.decode(value).map_err(|_| Error::InvalidBody)?)
            }
            Value::String(value) => Bytes::copy_from_slice(value.as_bytes()),
            _ => return Err(Error::InvalidBody),
        };
        if !event["isBase64Encoded"].is_null() && !event["isBase64Encoded"].is_boolean() {
            return Err(Error::InvalidBody);
        }
        let mut request = Request::new(body);
        *request.method_mut() = method;
        *request.uri_mut() = uri;
        *request.headers_mut() = headers::request(version, &event, request.body().len())?;
        Ok(Self {
            request,
            source_ip,
            event,
            version,
        })
    }
}

/// A buffered response with an explicit choice for text-like media.
pub enum Reply {
    /// Preserve text as UTF-8. Compressed and non-UTF-8 bytes use base64.
    Text(Response<Bytes>),
    /// Always encode the representation as base64.
    Binary(Response<Bytes>),
}

/// Invoke one application for a validated gateway envelope. Application
/// errors and ambiguous outcomes propagate without re-entering the service.
/// The caller decides how to map application errors to public responses.
pub async fn invoke<F, E>(event: Value, service: impl FnOnce(Incoming) -> F) -> Result<Value, E>
where
    F: Future<Output = Result<Reply, E>>,
    E: From<Error>,
{
    let input = Incoming::parse(event)?;
    let version = input.version;
    let method = input.request.method().clone();
    let (response, binary) = match service(input).await? {
        Reply::Text(response) => (response, false),
        Reply::Binary(response) => (response, true),
    };
    Ok(version.respond(&method, response, binary)?)
}

impl Version {
    /// Build a buffered proxy reply. Pass `binary` for a known binary
    /// representation even when the bytes also form valid UTF-8. Preserve
    /// all other non-text or compressed data with base64 automatically.
    pub fn respond(
        self,
        method: &Method,
        response: Response<Bytes>,
        binary: bool,
    ) -> Result<Value, Error> {
        let (parts, bytes) = response.into_parts();
        let status = parts.status;
        let mut result = json!({"statusCode":status.as_u16()});
        headers::reply(self, &parts.headers, &mut result)?;
        let bytes = if method == Method::HEAD
            || status.is_informational()
            || matches!(status, StatusCode::NO_CONTENT | StatusCode::NOT_MODIFIED)
        {
            &[][..]
        } else {
            &bytes[..]
        };
        let compressed = parts.headers.get_all("content-encoding").iter().any(|v| {
            v.to_str().is_ok_and(|s| {
                s.split(',').any(|v| {
                    matches!(
                        v.trim().to_ascii_lowercase().as_str(),
                        "gzip" | "deflate" | "br"
                    )
                })
            })
        });
        let text = std::str::from_utf8(bytes)
            .ok()
            .filter(|_| !binary && !compressed);
        result["isBase64Encoded"] = json!(text.is_none());
        result["body"] = Value::String(
            text.map(str::to_owned)
                .unwrap_or_else(|| STANDARD.encode(bytes)),
        );
        Ok(result)
    }
}
