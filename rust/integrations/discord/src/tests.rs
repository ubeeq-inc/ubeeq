use super::*;
use serde_json::json;
use std::{
    io::{Read, Write},
    net::TcpListener,
};
struct TestLock(bool);
impl Locks for TestLock {
    type Guard = Self;
    fn acquire_role(&self, _: &str) -> Result<Self> {
        Ok(Self(self.0))
    }
}
impl Lease for TestLock {
    fn verify(&self) -> Result<()> {
        if self.0 {
            Ok(())
        } else {
            Err(Error::StaleRevision)
        }
    }
}
#[test]
fn hierarchy_and_permissions() {
    let roles = |bits: &str| {
        json!([
        {"id":"10","position":0,"managed":false,"permissions":bits},
        {"id":"20","position":1,"managed":false},
        {"id":"21","position":1,"managed":false},
        {"id":"22","position":0,"managed":true},
        {"id":"23","position":2,"managed":false}
        ])
    };
    let check = |bits: &str, role: &str| {
        manageable(roles(bits).as_array().unwrap(), &["20".into()], "10", role)
    };
    assert_eq!(check("0", "21"), Err((Failure::ManageRoles, 0)));
    for role in ["10", "20", "22", "23", "99"] {
        assert_eq!(check("8", role), Err((Failure::Hierarchy, 0)));
    }
    assert_eq!(check("268435456", "21"), Ok(()));
    assert_eq!(check("8", "21"), Ok(()));
}
#[test]
fn transport() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut bot = Bot::new(TestLock(true), rt.handle().clone(), "12", "fixture").unwrap();
    bot.base = format!("http://{}/api/v10", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let check = |method: &str, path: &str, status: u16, body: &str| {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut raw = Vec::new();
            while !raw.ends_with(b"\r\n\r\n") {
                let mut b = [0];
                stream.read_exact(&mut b).unwrap();
                raw.push(b[0]);
            }
            let headers = String::from_utf8(raw).unwrap();
            assert!(headers.starts_with(&format!("{method} /api/v10/guilds/10/{path} HTTP/1.1")));
            assert!(
                headers
                    .to_lowercase()
                    .contains("authorization: bot fixture\r\n")
            );
            write!(stream,"HTTP/1.1 {status} test\r\nContent-Length: {}\r\nRetry-After: 3.1\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
        };
        for (status, body) in [
            (404, ""),
            (429, ""),
            (403, ""),
            (302, ""),
            (200, r#"{"roles":[7]}"#),
        ] {
            check("GET", "members/111", status, body)
        }
        for method in ["PUT", "DELETE", "lost"] {
            check(
                "GET",
                "roles",
                200,
                r#"[{"id":"20","position":1,"managed":false},{"id":"30","position":2,"permissions":"8"}]"#,
            );
            check("GET", "members/12", 200, r#"{"roles":["30"]}"#);
            if method != "lost" {
                check(method, "members/111/roles/20", 204, "")
            }
        }
    });
    let member = || rt.block_on(bot.roles("10", "111"));
    assert_eq!(member(), Ok(None));
    assert_eq!(member(), Err((Failure::RateLimited, 4)));
    assert_eq!(member(), Err((Failure::Permissions, 4)));
    assert_eq!(member(), Err((Failure::Unavailable, 4)));
    assert_eq!(member(), Err(INVALID));
    for present in [true, false] {
        assert_eq!(
            bot.lock("fixture")
                .unwrap()
                .write("10", "111", "20", present),
            Ok(())
        );
    }
    bot.locks = TestLock(false);
    assert_eq!(
        bot.lock("fixture").unwrap().write("10", "111", "20", true),
        Err((Failure::Unavailable, 0))
    );
    server.join().unwrap();
}

#[test]
fn rejects_single_thread_runtime() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    assert!(matches!(
        Bot::new(TestLock(true), runtime.handle().clone(), "12", "fixture"),
        Err(Error::InvalidRecord)
    ));
}
