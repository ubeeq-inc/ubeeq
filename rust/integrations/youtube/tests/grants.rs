use reqwest::header::HeaderMap;
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Mutex};
use ubeeq_youtube::{
    Access, Application, Client, Code, MAX_RESPONSE, READ_SCOPE, Reply, Request, Transport,
    TransportError, UPLOAD_SCOPE,
};

const CALLBACK: &str = "https://example.test/oauth/video";
const APP: Application<'static> = Application {
    client_id: "fixture-id",
    client_secret: "private+client&key",
};
struct Fixture {
    response: Mutex<Option<Result<Reply, TransportError>>>,
    request: Mutex<Option<Request>>,
}
impl Fixture {
    fn raw(status: u16, data: Vec<u8>) -> Self {
        let mut headers = HeaderMap::new();
        headers.insert("retry-after", "45".parse().unwrap());
        Self {
            response: Mutex::new(Some(Ok(Reply {
                status,
                headers,
                body: data,
            }))),
            request: Mutex::new(None),
        }
    }
    fn new(data: Value) -> Self {
        Self::raw(200, serde_json::to_vec(&data).unwrap())
    }
    fn form(&self) -> BTreeMap<String, String> {
        let req = self.request.lock().unwrap();
        let req = req.as_ref().unwrap().as_http();
        assert_eq!(req.method(), "POST");
        assert_eq!(req.url().as_str(), "https://oauth2.googleapis.com/token");
        assert!(!req.headers().contains_key("authorization"));
        assert_eq!(
            req.headers()["content-type"],
            "application/x-www-form-urlencoded"
        );
        url::form_urlencoded::parse(req.body().unwrap().as_bytes().unwrap())
            .into_owned()
            .collect()
    }
}
impl Transport for &Fixture {
    async fn send(&self, req: Request) -> Result<Reply, TransportError> {
        assert!(self.request.lock().unwrap().replace(req).is_none());
        self.response.lock().unwrap().take().unwrap()
    }
}
fn tokens() -> Value {
    json!({"token_type":"Bearer","access_token":"synthetic","expires_in":3600})
}
#[test]
fn consent_is_explicit_and_the_server_secret_stays_private() {
    for (access, scope) in [
        (Access::Read, READ_SCOPE.to_owned()),
        (Access::Upload, format!("{READ_SCOPE} {UPLOAD_SCOPE}")),
    ] {
        let url = APP
            .authorization_url(CALLBACK, access, "single-use", &"x".repeat(43))
            .unwrap();
        assert_eq!(
            url.origin().ascii_serialization(),
            "https://accounts.google.com"
        );
        let q: BTreeMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(q.len(), 10);
        for (k, v) in [
            ("scope", scope.as_str()),
            ("redirect_uri", CALLBACK),
            ("prompt", "consent"),
            ("access_type", "offline"),
            ("client_id", APP.client_id),
            ("response_type", "code"),
            ("state", "single-use"),
            ("code_challenge_method", "S256"),
            ("code_challenge", &"x".repeat(43)),
            ("include_granted_scopes", "true"),
        ] {
            assert_eq!(q[k], v);
        }
    }
}
#[tokio::test]
async fn invalid_callback_state_or_pkce_never_reaches_transport() {
    let f = Fixture::new(json!({}));
    let client = Client::with_transport(&f);
    let verifier = "a".repeat(43);
    for url in [
        "http://example.test/oauth",
        "https://a:b@example.test",
        "https://example.test/#bad",
        "relative",
    ] {
        assert!(
            APP.authorization_url(url, Access::Read, "one", &verifier)
                .is_err()
        );
        assert!(
            client
                .exchange_code(&APP, url, "code", &verifier)
                .await
                .is_err()
        );
    }
    assert!(
        APP.authorization_url(CALLBACK, Access::Read, "", &verifier)
            .is_err()
    );
    assert!(
        APP.authorization_url(CALLBACK, Access::Read, "one", "bad")
            .is_err()
    );
    assert!(
        client
            .exchange_code(&APP, CALLBACK, "code", "bad")
            .await
            .is_err()
    );
    assert!(client.refresh(&APP, "").await.is_err());
    assert!(f.request.lock().unwrap().is_none());
}
#[tokio::test]
async fn exchange_preserves_actual_scopes_and_expiration() {
    let f = Fixture::new(
        json!({"access_token":"access","refresh_token":"rotated","token_type":"bearer","expires_in":300,"refresh_token_expires_in":7200,"scope":format!("{READ_SCOPE} {UPLOAD_SCOPE}")}),
    );
    let verifier = "v".repeat(43);
    let result = Client::with_transport(&f)
        .exchange_code(&APP, CALLBACK, "abc+/=&", &verifier)
        .await
        .unwrap();
    assert_eq!(result.granted_scopes.unwrap(), [READ_SCOPE, UPLOAD_SCOPE]);
    assert_eq!(result.refresh_token.as_deref(), Some("rotated"));
    assert_eq!(result.access_token, "access");
    assert_eq!(result.expires_in, 300);
    assert_eq!(result.refresh_token_expires_in, Some(7200));
    let fields = f.form();
    assert_eq!(fields.len(), 6);
    assert_eq!(fields["client_id"], APP.client_id);
    assert_eq!(fields["client_secret"], APP.client_secret);
    assert_eq!(fields["grant_type"], "authorization_code");
    assert_eq!(fields["redirect_uri"], CALLBACK);
    assert_eq!(fields["code_verifier"], verifier);
    assert_eq!(fields["code"], "abc+/=&");
}
#[tokio::test]
async fn refresh_preserves_omissions_and_cannot_widen_scope() {
    let f = Fixture::new(tokens());
    let grant = Client::with_transport(&f)
        .refresh(&APP, "refresh+&")
        .await
        .unwrap();
    assert_eq!(grant.granted_scopes, None);
    assert_eq!(grant.refresh_token, None);
    let fields = f.form();
    assert_eq!(fields.len(), 4);
    assert_eq!(fields["refresh_token"], "refresh+&");
    assert_eq!(fields["grant_type"], "refresh_token");
    let mut v = tokens();
    v["scope"] = json!(READ_SCOPE);
    let f = Fixture::new(v);
    let g = Client::with_transport(&f)
        .refresh(&APP, "refresh")
        .await
        .unwrap();
    assert_eq!(g.granted_scopes.unwrap(), [READ_SCOPE]);
}
#[tokio::test]
async fn bad_grants_and_private_failures_do_not_escape() {
    for (field, value) in [
        ("access_token", json!("")),
        ("access_token", json!("bad\nsecret")),
        ("expires_in", json!(-1)),
        ("token_type", json!("basic")),
        ("refresh_token", json!("")),
        ("scope", json!(" ")),
        ("scope", json!([READ_SCOPE])),
    ] {
        let mut v = tokens();
        v[field] = value;
        let f = Fixture::new(v);
        assert_eq!(
            Client::with_transport(&f)
                .refresh(&APP, "refresh")
                .await
                .err()
                .unwrap()
                .code,
            Code::InvalidResponse
        );
    }
    for (status, code) in [
        (302, Code::Rejected),
        (308, Code::Rejected),
        (400, Code::Authentication),
        (401, Code::Authentication),
        (429, Code::RateLimit),
        (503, Code::Transient),
        (200, Code::InvalidResponse),
    ] {
        let f = Fixture::raw(status, b"secret private-grant".to_vec());
        let e = Client::with_transport(&f)
            .refresh(&APP, "refresh")
            .await
            .err()
            .unwrap();
        assert_eq!(e.code, code);
        if status == 429 {
            assert_eq!(e.retry_after_seconds, Some(45));
        }
        assert!(!format!("{e} {e:?}").contains("secret"));
    }
    let f = Fixture::raw(200, vec![0; MAX_RESPONSE + 1]);
    assert_eq!(
        Client::with_transport(&f)
            .refresh(&APP, "refresh")
            .await
            .err()
            .unwrap()
            .code,
        Code::InvalidResponse
    );
}
#[tokio::test]
async fn verify_channel_before_transfer_requires_one_identity() {
    let f = Fixture::new(json!({"items":[{"id":"UC_example","snippet":{"title":"Example"}}]}));
    let channel = Client::with_transport(&f).channel("fixture").await.unwrap();
    assert_eq!(channel.id, "UC_example");
    assert_eq!(channel.title, "Example");
    let req = f.request.lock().unwrap().take().unwrap();
    let req = req.as_http();
    assert_eq!(req.method(), "GET");
    assert_eq!(
        req.url().as_str(),
        "https://www.googleapis.com/youtube/v3/channels?part=id%2Csnippet&mine=true&maxResults=2"
    );
    assert_eq!(req.headers()["authorization"], "Bearer fixture");
    assert!(req.headers()["authorization"].is_sensitive());
    for v in [
        json!({"items":[]}),
        json!({"items":[{"id":"one"},{"id":"two"}]}),
        json!({"items":[{"id":"one"}],"nextPageToken":"two"}),
        json!({"items":[{"id":"a/b"}]}),
    ] {
        let f = Fixture::new(v);
        assert_eq!(
            Client::with_transport(&f)
                .channel("fixture")
                .await
                .unwrap_err()
                .code,
            Code::InvalidResponse
        );
    }
}
