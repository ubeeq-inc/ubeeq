# Credential envelopes

This library reads and writes the same v1 UTF-8 records as the integration package.
The four fields are `v1.nonce.tag.ciphertext`. Binary fields use canonical unpadded
base64url. AES-256-GCM uses a fresh random 12-byte nonce and a 16-byte tag. The
final field can be empty.

Supply the original 32-byte key through `Key::new`. The host owns key derivation,
isolation, rotation, and the authorization of every read. Version 1 does not bind
context such as the account, tenant or purpose to the ciphertext. Check those
bindings independently before calling `open_with`. The callback receives text
only after successful authentication. Protect any data copied from that callback.
Never log records or their contents.

Run from the repository root with a built integration package and the locked
Cargo dependencies available locally.

```sh
cargo test --locked --offline --manifest-path rust/integrations/credential-envelope/Cargo.toml
node scripts/verify-credential-envelope-rust.mjs
```

The interoperability example uses only a fixed synthetic key. It accepts test
envelopes on stdin and returns newly sealed records or a rejection marker.
