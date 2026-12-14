//! Loopback-only comparison of the actual SDK-backed account implementation.
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpStream,
};
use ubeeq_aws_identity::{Accounts, Client, SubjectIdMode};
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut text = String::new();
    std::io::stdin().read_to_string(&mut text)?;
    let input: Value = serde_json::from_str(&text)?;
    let endpoint = input["endpoint"].as_str().unwrap();
    let port = endpoint
        .strip_prefix("http://127.0.0.1:")
        .and_then(|s| s.strip_suffix('/'))
        .and_then(|s| s.parse::<u16>().ok())
        .expect("Explicit loopback endpoint is required");
    let mut output = Vec::new();
    for (index, c) in input["cases"].as_array().unwrap().iter().enumerate() {
        let body = json!({"index":index,"language":"rust"}).to_string();
        let mut socket = TcpStream::connect(("127.0.0.1", port))?;
        write!(
            socket,
            "POST /__control HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )?;
        let mut response = String::new();
        socket.read_to_string(&mut response)?;
        assert!(response.starts_with("HTTP/1.1 200"));
        let result = async {
            let mode = SubjectIdMode::parse(c.get("mode").and_then(Value::as_str))?;
            let config = aws_sdk_cognitoidentityprovider::config::Builder::new()
                .behavior_version(
                    aws_sdk_cognitoidentityprovider::config::BehaviorVersion::latest(),
                )
                .region(aws_sdk_cognitoidentityprovider::config::Region::new(
                    "us-east-2",
                ))
                .credentials_provider(aws_sdk_cognitoidentityprovider::config::Credentials::new(
                    "SYNTHETIC",
                    "SYNTHETIC",
                    None,
                    None,
                    "fixture",
                ))
                .endpoint_url(endpoint)
                .retry_config(
                    aws_sdk_cognitoidentityprovider::config::retry::RetryConfig::standard()
                        .with_max_attempts(if c["operation"] == "password" {
                            3
                        } else {
                            c["attempts"].as_u64().unwrap_or(1) as u32
                        }),
                )
                .build();
            let reader = Accounts::new(Client::from_conf(config), "us-east-2_fixture".into(), mode);
            let id = c["subjectId"].as_str().unwrap();
            if c["operation"] == "password" {
                use ubeeq_aws_identity::passwords::Failure;
                let invalid = c["invalidToken"] == true;
                let previous = (c["initial"] != true).then_some("Synthetic password 1!");
                let permit = reader
                    .prepare_password(
                        "client",
                        id,
                        "operation",
                        previous,
                        "Synthetic password 2!",
                        async |token, subject, username| {
                            !invalid
                                && token == "fixture"
                                && subject == "actor"
                                && username == "actor"
                        },
                    )
                    .await;
                let outcome = match permit {
                    Ok(p) => p.send().await,
                    Err(e) => Err(e),
                };
                Ok(Some(match outcome {
                    Ok(mut effect) => {
                        assert!(
                            time::OffsetDateTime::parse(
                                effect["appliedAt"].as_str().unwrap(),
                                &time::format_description::well_known::Rfc3339
                            )
                            .is_ok()
                        );
                        effect.as_object_mut().unwrap().remove("appliedAt");
                        effect
                    }
                    Err(e) => {
                        if c["id"].as_str().unwrap().starts_with("password-uncertain") {
                            assert_eq!(e, Failure::Unknown);
                        }
                        let failure = match e {
                            Failure::Unknown | Failure::Unavailable => "unavailable",
                            Failure::Requirements => "invalid_password",
                            Failure::AlreadySet => "password_already_set",
                            Failure::InvalidCredentials => "invalid_credentials",
                            Failure::StandardSignInRequired => "standard_sign_in_required",
                        };
                        json!({"failure":failure})
                    }
                }))
            } else if c["operation"] == "customer" {
                reader.current_customer("client", id).await
            } else if c["operation"] == "subject" {
                reader.get_authorization_subject(id).await
            } else {
                reader.get_account(id).await
            }
        }
        .await;
        output.push(match result {
            Ok(value) => json!({"ok":true,"value":value}),
            Err(e) => json!({"ok":false,"error":{"name":e.name,"message":e.message}}),
        });
    }
    println!("{}", serde_json::to_string(&output)?);
    Ok(())
}
