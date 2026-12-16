use super::*;

// Same synthetic key, fixed IV and text as the Node compatibility test.
// The public API only accepts system-generated nonces for encryption.
const EXAMPLE: &str = "v1.AwMDAwMDAwMDAwMD.qn3Gk5w2vhb3s0NOWMVgaw.SZvEYjlRczYVKyYy";
#[test]
fn historical_node_input() {
    let key = Key::new(&[7; 32]).unwrap();
    assert_eq!(key.open_with(EXAMPLE, |s| s == "legacy-token"), Ok(true));
}

#[test]
fn fresh_nonces_and_text_round_trip() {
    let material = [7; 32];
    let key = Key::new(&material).unwrap();
    for value in ["", "token-☃-🎨", "a\0b", "{\"nested\":true}"] {
        let first = key.seal(value).unwrap();
        let second = key.seal(value).unwrap();
        assert_ne!(first.split('.').nth(1), second.split('.').nth(1));
        assert_eq!(key.open_with(&first, |s| s == value), Ok(true));
        assert_eq!(key.open_with(&second, |s| s == value), Ok(true));
    }
    assert_eq!(material, [7; 32]);
}

fn rejected(key: &Key, value: &str) {
    let mut invoked = false;
    let err = key.open_with(value, |_| invoked = true).unwrap_err();
    assert_eq!(err, InvalidEnvelope);
    assert!(!invoked);
    assert_eq!(
        err.to_string(),
        "Credential envelope is invalid or could not be authenticated."
    );
}
#[test]
fn no_callback_for_a_failed_authentication() {
    rejected(&Key::new(&[8; 32]).unwrap(), EXAMPLE);
    let key = Key::new(&[7; 32]).unwrap();
    for field in 1..4 {
        let mut parts: Vec<_> = EXAMPLE.split('.').map(str::to_owned).collect();
        let mut raw = URL.decode(&parts[field]).unwrap();
        raw[0] ^= 1;
        parts[field] = URL.encode(raw);
        rejected(&key, &parts.join("."));
    }
}

#[test]
fn malformed_or_noncanonical_text() {
    let key = Key::new(&[7; 32]).unwrap();
    for value in [
        "v1.a.b.c".to_owned(),
        format!("{EXAMPLE}."),
        format!("{EXAMPLE}="),
        EXAMPLE.replace("v1.", "v2."),
        EXAMPLE.replace("gaw.", "gax."),
        EXAMPLE.replace("AwMD", ""),
        EXAMPLE.replace("SZv", "SZ/"),
        EXAMPLE.replace("qn3G", ""),
        EXAMPLE.replace("gaw.", "ga=."),
    ] {
        rejected(&key, &value);
    }
    for size in [0, 16, 31, 33] {
        assert!(matches!(Key::new(&vec![3; size]), Err(Error::KeyLength)));
    }
}
