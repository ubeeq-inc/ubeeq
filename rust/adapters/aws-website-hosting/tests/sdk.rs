#![cfg(feature = "sdk")]
use aws_sdk_cloudfront as cf;
use aws_sdk_cloudfrontkeyvaluestore as kv;
use aws_sdk_s3 as s3;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    thread,
    time::Duration,
};
use ubeeq_aws_website_hosting::{
    Error, Store,
    sdk::{AwsStore, Resources},
};
const ACCOUNT: &str = "123456789012";
const STORE: &str =
    "arn:aws:cloudfront::123456789012:key-value-store/00000000-0000-4000-8000-000000000000";
const FUNCTION: &str = "arn:aws:cloudfront::123456789012:function/router";
fn store(endpoint: &str) -> AwsStore {
    let c = s3::config::Credentials::new("fixture", "simulated", None, None, "test");
    let region = s3::config::Region::new("us-east-1");
    let config = s3::Config::builder()
        .behavior_version_latest()
        .region(region.clone())
        .credentials_provider(c.clone())
        .force_path_style(true)
        .endpoint_url(endpoint)
        .build();
    let control = cf::Config::builder()
        .behavior_version_latest()
        .region(region.clone())
        .credentials_provider(c.clone())
        .endpoint_url(endpoint)
        .build();
    let kvs = kv::Config::builder()
        .behavior_version_latest()
        .region(region)
        .credentials_provider(c)
        .endpoint_resolver(Loopback(endpoint.into()))
        .build();
    AwsStore::new(
        Resources {
            account: ACCOUNT.into(),
            bucket: "test-bucket".into(),
            distribution: "TEST".into(),
            store_arn: STORE.into(),
            request_function: FUNCTION.into(),
            response_function: None,
        },
        s3::Client::from_conf(config),
        cf::Client::from_conf(control),
        kv::Client::from_conf(kvs),
    )
    .unwrap()
}

fn local(
    handler: impl Fn(usize, &str, &[u8]) -> (String, String) + Send + 'static,
    count: usize,
) -> (AwsStore, thread::JoinHandle<()>) {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", server.local_addr().unwrap());
    let worker = thread::spawn(move || {
        for n in 0..count {
            let (mut stream, _) = server.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(4)))
                .unwrap();
            let mut reader = BufReader::new(&stream);
            let mut headers = String::new();
            while !headers.ends_with("\r\n\r\n") {
                assert_ne!(reader.read_line(&mut headers).unwrap(), 0)
            }
            let headers = headers.to_ascii_lowercase();
            let len = headers
                .lines()
                .find_map(|v| v.strip_prefix("content-length:"))
                .map(|n| n.trim().parse().unwrap())
                .unwrap_or(0);
            let mut data = vec![0; len];
            reader.read_exact(&mut data).unwrap();
            let (extra, body) = handler(n, &headers, &data);
            let length = if headers.starts_with("head ") {
                4
            } else {
                body.len()
            };
            write!(stream,"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {length}\r\n{extra}\r\n{body}").unwrap();
        }
    });
    (store(&endpoint), worker)
}

#[tokio::test]
async fn conditional_object_and_key_updates_use_the_profile() {
    let digest = STANDARD.encode(Sha256::digest(b"home"));
    let sha = digest.clone();
    let (s, worker) = local(
        move |n, h, body| {
            if n <= 1 {
                assert!(h.contains("x-amz-expected-bucket-owner: 123456789012"));
                assert!(h.contains("/test-bucket/sites/test/index.html"));
            } else {
                assert!(h.contains("/key-value-stores/"));
                assert!(h.contains("aws4-ecdsa-p256-sha256"));
            }
            match n {
                0 => {
                    assert!(h.contains("if-none-match: *"));
                    assert!(h.contains("cache-control: public, max-age=31536000, immutable"));
                    assert!(h.contains(&format!(
                        "x-amz-checksum-sha256: {}",
                        sha.to_ascii_lowercase()
                    )));
                    assert_eq!(body, b"home");
                    (String::new(), String::new())
                }
                1 => {
                    assert!(h.contains("x-amz-checksum-mode: enabled"));
                    (format!("x-amz-checksum-sha256: {sha}\r\n"), String::new())
                }
                2 => (
                    "ETag: v1\r\n".into(),
                    json!({"ItemCount":1,"TotalSizeInBytes":1,"KvsARN":STORE,"Created":1})
                        .to_string(),
                ),
                3 => (
                    String::new(),
                    json!({"ItemCount":1,"TotalSizeInBytes":1,"Key":"deny:test","Value":"0"})
                        .to_string(),
                ),
                _ => {
                    assert!(h.contains("if-match: v1"));
                    assert_eq!(
                        serde_json::from_slice::<serde_json::Value>(body).unwrap()["Puts"],
                        json!([{"Key":"deny:test","Value":"1"}])
                    );
                    (
                        "ETag: v2\r\n".into(),
                        json!({"ItemCount":1,"TotalSizeInBytes":1}).to_string(),
                    )
                }
            }
        },
        5,
    );
    let key = "sites/test/index.html";
    s.create(key, b"home", "text/html", &digest).await.unwrap();
    assert_eq!(s.head(key).await.unwrap(), Some((digest, 4)));
    let version = s.version().await.unwrap();
    assert_eq!(version, "v1");
    assert_eq!(s.get("deny:test").await.unwrap(), Some(json!(0)));
    s.update(&version, &[("deny:test".into(), "1".into())])
        .await
        .unwrap();
    worker.join().unwrap();
}
#[tokio::test]
async fn public_bucket_blocks_distribution_checks() {
    let (s, worker) = local(
        |_, h, _| {
            assert!(h.contains("publicaccessblock"));
            (String::new(),"<PublicAccessBlockConfiguration><BlockPublicAcls>false</BlockPublicAcls></PublicAccessBlockConfiguration>".into())
        },
        1,
    );
    assert_eq!(
        s.inspect("site.example", false).await,
        Err(Error::Infrastructure)
    );
    worker.join().unwrap();
}

#[tokio::test]
async fn distribution_requires_private_origin_and_live_routing_function() {
    let (s, worker) = local(
        |n, h, _| {
            let xml=match n{
 0=>"<PublicAccessBlockConfiguration><BlockPublicAcls>true</BlockPublicAcls><IgnorePublicAcls>true</IgnorePublicAcls><BlockPublicPolicy>true</BlockPublicPolicy><RestrictPublicBuckets>true</RestrictPublicBuckets></PublicAccessBlockConfiguration>".into(),
 1=>"<PolicyStatus><IsPublic>false</IsPublic></PolicyStatus>".into(),
 2=>{
 assert!(h.contains("/distribution/test/config"));
 format!("<DistributionConfig>
 <CallerReference>fixture</CallerReference><Comment>test</Comment><Enabled>true</Enabled>
 <Aliases><Quantity>1</Quantity><Items><CNAME>*.example.test</CNAME></Items></Aliases>
 <Origins><Quantity>1</Quantity><Items><Origin><Id>storage</Id><DomainName>test-bucket.s3.us-east-1.amazonaws.com</DomainName><OriginAccessControlId>OAC</OriginAccessControlId></Origin></Items></Origins>
 <DefaultCacheBehavior><TargetOriginId>storage</TargetOriginId><ViewerProtocolPolicy>https-only</ViewerProtocolPolicy>
 <FunctionAssociations><Quantity>1</Quantity><Items><FunctionAssociation><FunctionARN>{FUNCTION}</FunctionARN><EventType>viewer-request</EventType></FunctionAssociation></Items></FunctionAssociations></DefaultCacheBehavior>
 </DistributionConfig>")
 },
 3=>{
 assert!(h.contains("/origin-access-control/oac"));
 "<OriginAccessControl><Id>OAC</Id><OriginAccessControlConfig><Name>private</Name><SigningBehavior>always</SigningBehavior><SigningProtocol>sigv4</SigningProtocol><OriginAccessControlOriginType>s3</OriginAccessControlOriginType></OriginAccessControlConfig></OriginAccessControl>".into()
 },
 _=>{
 assert!(h.contains("stage=live"));
 format!("<FunctionSummary><Name>router</Name><FunctionConfig><Comment>test</Comment><Runtime>cloudfront-js-2.0</Runtime><KeyValueStoreAssociations><Quantity>1</Quantity><Items><KeyValueStoreAssociation><KeyValueStoreARN>{STORE}</KeyValueStoreARN></KeyValueStoreAssociation></Items></KeyValueStoreAssociations></FunctionConfig><FunctionMetadata><FunctionARN>{FUNCTION}</FunctionARN><Stage>LIVE</Stage><LastModifiedTime>2020-01-01T00:00:00Z</LastModifiedTime></FunctionMetadata></FunctionSummary>")
 }
 };
            (
                "Content-Type: application/xml\r\nETag: test\r\n".into(),
                xml,
            )
        },
        5,
    );
    s.inspect("site.example.test", false).await.unwrap();
    worker.join().unwrap()
}

// Keep the SDK's SigV4a settings while forcing the final request URL to
// loopback. endpoint_url alone prefixes the endpoint with an account ID.
#[derive(Debug)]
struct Loopback(String);
use kv::config::endpoint::{DefaultResolver, EndpointFuture, Params, ResolveEndpoint};
impl ResolveEndpoint for Loopback {
    fn resolve_endpoint<'a>(&'a self, p: &'a Params) -> EndpointFuture<'a> {
        EndpointFuture::new(async move {
            let resolved = ResolveEndpoint::resolve_endpoint(&DefaultResolver::new(), p).await?;
            Ok(resolved.into_builder().url(self.0.clone()).build())
        })
    }
}
