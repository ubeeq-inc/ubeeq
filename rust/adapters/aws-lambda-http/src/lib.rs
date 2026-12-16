//! Runtime API transport for HTTP hosts. lambda_runtime 1.5 encodes
//! stream errors as data chunks. Keep diagnostics out of the media payload.

pub mod gateway;

use base64::{Engine, engine::general_purpose::STANDARD};
use bytes::Bytes;
use futures_util::FutureExt;
use http::{HeaderMap, Request};
use http_body::Frame;
use http_body_util::{BodyExt, StreamBody};
use lambda_runtime::{
    Error, FunctionResponse, LambdaEvent, LambdaInvocation, Runtime, Service, service_fn,
    tower::Layer,
};
use lambda_runtime_api_client::{PooledClient, body::Body, build_request};
use serde_json::Value;
use std::{convert::Infallible, panic::AssertUnwindSafe, sync::Arc};
use tokio_stream::StreamExt;

/// Bounded receiver of binary chunks. The first error ends the response.
pub type BodyStream = tokio_stream::wrappers::ReceiverStream<std::io::Result<Bytes>>;
/// Buffered gateway JSON or an HTTP integration prelude and a binary stream.
pub type HttpResponse = FunctionResponse<Value, BodyStream>;

const INVOCATION: &str = "lambda-runtime-invocation-id";
const ERROR_TYPE: &str = "lambda-runtime-function-error-type";
const ERROR_BODY: &str = "lambda-runtime-function-error-body";

fn completion(invocation: &LambdaInvocation, reply: HttpResponse) -> Result<Request<Body>, Error> {
    let mut request = build_request().method("POST").uri(format!(
        "/2018-06-01/runtime/invocation/{}/response",
        invocation.context.request_id
    ));
    if let Some(id) = invocation.parts.headers.get(INVOCATION) {
        request = request.header(INVOCATION, id);
    }
    let body = match reply {
        FunctionResponse::BufferedResponse(value) => Body::from(serde_json::to_vec(&value)?),
        FunctionResponse::StreamingResponse(mut response) => {
            request = request
                .header("lambda-runtime-function-response-mode", "streaming")
                .header(
                    "content-type",
                    "application/vnd.awslambda.http-integration-response",
                )
                .header("transfer-encoding", "chunked")
                .header("trailer", format!("{ERROR_TYPE}, {ERROR_BODY}"));
            response
                .metadata_prelude
                .headers
                .entry("content-type")
                .or_insert(http::HeaderValue::from_static("application/octet-stream"));
            let mut prelude = serde_json::to_vec(&response.metadata_prelude)?;
            prelude.extend_from_slice(&[0; 8]);
            let start = tokio_stream::once(Ok::<_, Infallible>(Frame::data(Bytes::from(prelude))));
            let mut ended = false;
            let frames = response.stream.map_while(move |chunk| {
                if ended {
                    return None;
                }
                Some(Ok(match chunk {
                    Ok(bytes) => Frame::data(bytes),
                    Err(_) => {
                        ended = true;
                        let mut trailers = HeaderMap::new();
                        trailers.insert(
                            ERROR_TYPE,
                            http::HeaderValue::from_static("Runtime.StreamError"),
                        );
                        trailers.insert(
                            ERROR_BODY,
                            STANDARD.encode("Response stream failed").parse().unwrap(),
                        );
                        Frame::trailers(trailers)
                    }
                }))
            });
            Body::new(StreamBody::new(start.chain(frames)))
        }
    };
    Ok(request.body(body)?)
}

struct Transport<H>(H);

impl<'a, S, H, F> Layer<S> for Transport<&'a H>
where
    S: Service<LambdaInvocation, Response = (), Error = Error> + Clone,
    H: Fn(LambdaEvent<Value>) -> F,
    F: Future<Output = Result<HttpResponse, Error>>,
{
    type Service = HttpService<S, &'a H>;
    fn layer(&self, errors: S) -> Self::Service {
        HttpService {
            errors,
            handler: self.0,
            client: Arc::new(PooledClient::builder().build()),
        }
    }
}

struct HttpService<S, H> {
    errors: S,
    handler: H,
    client: Arc<PooledClient>,
}

impl<'a, S, H, F> Service<LambdaInvocation> for HttpService<S, &'a H>
where
    S: Service<LambdaInvocation, Response = (), Error = Error> + Clone + 'a,
    S::Future: 'a,
    H: Fn(LambdaEvent<Value>) -> F + 'a,
    F: Future<Output = Result<HttpResponse, Error>> + 'a,
{
    type Response = ();
    type Error = Error;
    type Future = std::pin::Pin<Box<dyn Future<Output = Result<(), Error>> + 'a>>;
    fn poll_ready(
        &mut self,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Error>> {
        self.errors.poll_ready(cx)
    }
    fn call(&mut self, invocation: LambdaInvocation) -> Self::Future {
        let clone = self.errors.clone();
        let mut errors = std::mem::replace(&mut self.errors, clone);
        let handler = self.handler;
        let client = self.client.clone();
        Box::pin(async move {
            let prepare = async {
                let event = serde_json::from_slice(&invocation.body)?;
                completion(
                    &invocation,
                    handler(LambdaEvent::new(event, invocation.context.clone())).await?,
                )
            };
            let Ok(Ok(request)) = AssertUnwindSafe(prepare).catch_unwind().await else {
                return errors.call(invocation).await;
            };
            // Once submission starts, never issue a second response on failure.
            let response = client.call(request).await?;
            if !response.status().is_success() {
                return Err("Runtime rejected HTTP response".into());
            }
            response.into_body().collect().await?;
            Ok(())
        })
    }
}

/// Run a sequential HTTP API using the Lambda runtime's invocation loop,
/// context, and pre-response error reporting. Stream failures use HTTP trailers.
pub async fn run<H, F>(handler: H) -> Result<(), Error>
where
    H: Fn(LambdaEvent<Value>) -> F,
    F: Future<Output = Result<HttpResponse, Error>>,
{
    Runtime::new(service_fn(|_: LambdaEvent<Value>| async {
        Err::<Value, Error>("HTTP request failed".into())
    }))
    .layer(Transport(&handler))
    .run()
    .await
}

#[cfg(test)]
mod tests;
