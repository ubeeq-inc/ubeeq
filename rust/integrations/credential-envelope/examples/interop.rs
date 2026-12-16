//! Synthetic v1 interop fixture for scripts/verify-credential-envelope-rust.mjs.
//! Test key only. Never use this fixture with real records.
use std::io::{self, BufRead};
use ubeeq_credential_envelope::{Error, Key};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let key = Key::new(&[7; 32])?;
    for line in io::stdin().lock().lines() {
        match key.open_with(&line?, |text| key.seal(text)) {
            Ok(sealed) => println!("{}", sealed?),
            Err(Error::InvalidEnvelope) => println!("-"),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}
