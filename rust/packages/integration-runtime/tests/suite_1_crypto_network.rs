use serde_json::json;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use ubeeq_integration_contracts::*;
use ubeeq_integration_runtime::*;

#[tokio::test]
async fn suite_1_crypto_envelope_parity_rotation_digest_and_redaction() {
    // 1. Cross-repo parity vector from video reconciliation envelope
    let fixture =
        "v1.AQEBAQEBAQEBAQEB.UuhQNjjnwYLQxJuKp240Jg.tno2QWmdTM6AV23QYm9OwMjVOwcD0QCsFLYnaWQWcbG4";
    let digest = Sha256::digest(b"fixture-secret");
    let mut key = [0u8; 32];
    key.copy_from_slice(&digest);
    let plain = decrypt_v1_envelope(&key, b"", fixture).expect("parity vector decrypts");
    let val: serde_json::Value = serde_json::from_slice(&plain).unwrap();
    assert_eq!(val["accessToken"], "synthetic-token");

    // 2. Roundtrip, tamper, wrong-key, oversized, bad-IV, bad-tag rejections
    let enc = encrypt_v1_envelope(&key, b"aad:t1", b"{\"secret\":42}").unwrap();
    assert!(enc.starts_with("v1."));
    assert_eq!(
        decrypt_v1_envelope(&key, b"aad:t1", &enc).unwrap(),
        b"{\"secret\":42}"
    );
    assert!(decrypt_v1_envelope(&key, b"aad:t2", &enc).is_err());
    let mut wrong_key = key;
    wrong_key[0] ^= 0xff;
    assert!(decrypt_v1_envelope(&wrong_key, b"aad:t1", &enc).is_err());

    let mut tampered = enc.clone();
    let last = tampered.pop().unwrap();
    tampered.push(if last == 'A' { 'B' } else { 'A' });
    assert!(decrypt_v1_envelope(&key, b"aad:t1", &tampered).is_err());

    let oversized = format!(
        "v1.{}.{}.{}",
        "A".repeat(16),
        "B".repeat(22),
        "C".repeat(70_000)
    );
    assert!(decrypt_v1_envelope(&key, b"", &oversized).is_err());
    assert!(decrypt_v1_envelope(&key, b"", "v2.a.b.c").is_err());
    assert!(decrypt_v1_envelope(&key, b"", "v1.AQ.AQEBAQEBAQEBAQEBAQEBAQ.AQ").is_err());
    assert!(decrypt_v1_envelope(&key, b"", "v1.AQEBAQEBAQEBAQEB.AQ.AQ").is_err());

    // 3. LocalAesSecretVault key rotation + tenant/cell custody + revocation
    let vault = LocalAesSecretVault::new("k1", key);
    let scope_a = ScopeKey::new(
        ProductCode::Ub,
        TenantId::try_new("t1").unwrap(),
        CellId::try_new("cell-a").unwrap(),
    );
    let scope_b = ScopeKey::new(
        ProductCode::Ub,
        TenantId::try_new("t2").unwrap(),
        CellId::try_new("cell-a").unwrap(),
    );
    let scope_other_cell = ScopeKey::new(
        ProductCode::Ub,
        TenantId::try_new("t1").unwrap(),
        CellId::try_new("cell-b").unwrap(),
    );
    let sref = vault
        .put_secret(&scope_a, "con_1", "oauth_grant", b"secret-v1")
        .await
        .unwrap();
    assert_eq!(vault.entry_key_id(&sref).as_deref(), Some("k1"));
    assert!(
        vault
            .inspect_raw_envelope(&sref)
            .unwrap()
            .starts_with("v1.")
    );
    assert_eq!(
        vault.get_secret(&scope_a, &sref).await.unwrap(),
        b"secret-v1"
    );

    // Cross-tenant and cross-cell reads & revokes fail
    assert!(vault.get_secret(&scope_b, &sref).await.is_err());
    assert!(vault.get_secret(&scope_other_cell, &sref).await.is_err());
    assert!(vault.revoke_secret(&scope_b, &sref).await.is_err());

    // Master key rotation: prior secret remains readable, rotated secret uses k2
    let mut key2 = [0u8; 32];
    key2.copy_from_slice(&Sha256::digest(b"new-master-key-2"));
    vault.rotate_master_key("k2", key2);
    assert_eq!(
        vault.get_secret(&scope_a, &sref).await.unwrap(),
        b"secret-v1"
    );

    let sref2 = vault
        .rotate_secret(&scope_a, &sref, b"secret-v2")
        .await
        .unwrap();
    assert_eq!(vault.entry_key_id(&sref2).as_deref(), Some("k2"));
    assert_eq!(
        vault.get_secret(&scope_a, &sref2).await.unwrap(),
        b"secret-v2"
    );
    assert!(vault.get_secret(&scope_a, &sref).await.is_err());

    vault.revoke_secret(&scope_a, &sref2).await.unwrap();
    assert!(vault.get_secret(&scope_a, &sref2).await.is_err());

    // 4. Canonical JSON SHA-256 digest parity (ryu-js, array indices first, UTF-16 key order)
    let a = json!({ "b": 1.0, "2": "two", "a": -0.0, "10": "ten" });
    let b = json!({ "10": "ten", "a": 0, "b": 1, "2": "two" });
    assert_eq!(
        canonical_json_sha256(&a).unwrap(),
        canonical_json_sha256(&b).unwrap()
    );
    assert!(constant_time_eq(b"abc123", b"abc123"));
    assert!(!constant_time_eq(b"abc123", b"abc124"));

    // 5. Redaction
    let raw_msg = format!(
        "Authorization: Bearer secret_tok_999 access_token=at_123 refresh_token=rt_456 \"clientSecret\":\"cs_789\" {enc}"
    );
    let redacted = redact_sensitive_text(&raw_msg);
    assert!(!redacted.contains("secret_tok_999"));
    assert!(!redacted.contains("at_123"));
    assert!(!redacted.contains("rt_456"));
    assert!(!redacted.contains("cs_789"));
    assert!(!redacted.contains(enc.split('.').nth(3).unwrap()));
    assert!(redacted.contains("[REDACTED]"));
}

#[tokio::test]
async fn suite_2_outbound_network_and_proxy_guard() {
    let policy = AllowedHostPolicy::https_exact(["api.vimeo.com", ".example.invalid"]);

    // Allowed
    assert!(validate_outbound_url("https://api.vimeo.com/videos/123", &policy).is_ok());
    assert!(validate_outbound_url("https://sub.example.invalid/upload", &policy).is_ok());

    // Rejected URLs
    let bad_urls = [
        "http://api.vimeo.com/videos/123",
        "https://user:pass@api.vimeo.com/videos/123",
        "https://api.vimeo.com:8443/videos/123",
        "https://api.vimeo.com/videos/123#frag",
        "https://127.0.0.1/videos/123",
        "https://[::1]/videos/123",
        "https://169.254.169.254/latest/meta-data",
        "https://10.0.0.1/internal",
        "https://localhost/admin",
        "https://vimeo.com.evil.test/steal",
    ];
    for url in bad_urls {
        assert!(
            validate_outbound_url(url, &policy).is_err(),
            "URL {url} must be rejected by network policy"
        );
    }

    // Bridge enforces follow_redirects=false, blocks 3xx, enforces max_response_bytes,
    // and injects auth without leaking adapter-supplied Authorization across origins.
    let mock_http = Arc::new(MockOutboundHttpPort::new());
    let bridge = AuthorizedHttpBridge::new(
        Arc::clone(&mock_http) as Arc<dyn OutboundHttpPort>,
        policy,
        Some("Bearer runtime_injected_tok".to_string()),
    );

    let mut req_redir = ProviderHttpRequest::new(HttpMethod::Get, "https://api.vimeo.com/me");
    req_redir.follow_redirects = true;
    assert!(matches!(
        bridge.execute(req_redir).await,
        Err(TransportError::PolicyRejected { .. })
    ));

    // 3xx redirect blocked
    mock_http.push_response(Ok(ProviderHttpResponse {
        status: 302,
        headers: [("location".to_string(), "https://evil.test/".to_string())]
            .into_iter()
            .collect(),
        body: vec![],
    }));
    let mut req1 = ProviderHttpRequest::new(HttpMethod::Get, "https://api.vimeo.com/me");
    req1.headers.insert(
        "Authorization".to_string(),
        "Bearer forged_by_adapter".to_string(),
    );
    assert!(matches!(
        bridge.execute(req1).await,
        Err(TransportError::RedirectBlocked { status: 302, .. })
    ));
    let sent = mock_http.captured_requests();
    assert_eq!(
        sent[0].headers.get("authorization").map(String::as_str),
        Some("Bearer runtime_injected_tok")
    );

    // Oversized response rejected
    mock_http.push_response(Ok(ProviderHttpResponse {
        status: 200,
        headers: Default::default(),
        body: vec![b'x'; 2048],
    }));
    let mut req2 = ProviderHttpRequest::new(HttpMethod::Get, "https://api.vimeo.com/me");
    req2.max_response_bytes = 512;
    assert!(matches!(
        bridge.execute(req2).await,
        Err(TransportError::ResponseTooLarge { max_bytes: 512 })
    ));
}
