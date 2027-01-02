use super::*;
use std::{
    io::{Read, Write},
    net::TcpListener,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
pub(super) fn run(task: impl std::future::Future<Output = ()>) {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(task);
}
pub(super) fn ok(v: Value) -> String {
    let body = v.to_string();
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
}
pub(super) fn ready() -> Vec<(String, String)> {
    vec![
        ("/users/@me".into(), ok(me())),
        ("/applications/@me".into(), ok(app())),
    ]
}
pub(super) fn start(rows: Vec<(String, String)>) -> (Transport<'static>, JoinHandle<()>) {
    exchange(
        rows.into_iter()
            .map(|(path, reply)| Step::read(path, reply))
            .collect(),
    )
}
pub(super) struct Step {
    pub method: &'static str,
    pub path: String,
    pub body: Option<Value>,
    pub reply: String,
}
impl Step {
    pub fn read(path: String, reply: String) -> Self {
        Self {
            method: "GET",
            path,
            body: None,
            reply,
        }
    }
}
pub(super) fn exchange(rows: Vec<Step>) -> (Transport<'static>, JoinHandle<()>) {
    authorized(rows.into_iter().map(|row| (row, Auth::Bot)).collect())
}
pub(super) enum Auth {
    Bot,
    Bearer(&'static str),
    Grant {
        header: &'static str,
        form: &'static str,
    },
}
pub(super) fn authorized(rows: Vec<(Step, Auth)>) -> (Transport<'static>, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let mut transport = Transport::new(TOKEN).unwrap();
    transport.base = format!("http://{}/api/v10", listener.local_addr().unwrap());
    assert!(transport.auth.is_sensitive());
    let handle = thread::spawn(move || {
        for (
            Step {
                method,
                path,
                body,
                reply,
            },
            auth,
        ) in rows
        {
            let expires = Instant::now() + Duration::from_secs(5);
            let mut socket = loop {
                match listener.accept() {
                    Ok((client, _)) => break client,
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < expires =>
                    {
                        thread::sleep(Duration::from_millis(2))
                    }
                    _ => panic!("missing request for {path}"),
                }
            };
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut req = vec![];
            while !req.windows(4).any(|chunk| chunk == b"\r\n\r\n") {
                let mut buf = [0; 1024];
                let n = socket.read(&mut buf).unwrap();
                assert!(n > 0 && req.len() + n < 8192);
                req.extend_from_slice(&buf[..n]);
            }
            let offset = req.windows(4).position(|b| b == b"\r\n\r\n").unwrap() + 4;
            let head = std::str::from_utf8(&req[..offset]).unwrap();
            let size: usize = head
                .lines()
                .find_map(|h| {
                    h.to_lowercase()
                        .strip_prefix("content-length: ")
                        .map(|s| s.parse().unwrap())
                })
                .unwrap_or(0);
            assert!(size < 65536);
            let got = req.len();
            assert!(got <= offset + size);
            req.resize(offset + size, 0);
            socket.read_exact(&mut req[got..]).unwrap();
            let req = String::from_utf8(req).unwrap();
            if let Auth::Grant { form, .. } = &auth {
                assert!(
                    req[..offset].contains("content-type: application/x-www-form-urlencoded\r\n")
                );
                assert_eq!(&req[offset..], *form);
            } else if let Some(body) = body {
                assert!(req[..offset].contains("content-type: application/json\r\n"));
                let sent: Value = serde_json::from_str(&req[offset..]).unwrap();
                assert_eq!(sent, body);
            } else {
                assert_eq!(size, 0);
            }
            assert_eq!(
                req[..offset].contains("x-audit-log-reason:"),
                method != "GET" && matches!(auth, Auth::Bot)
            );
            assert_eq!(
                req.lines().next().unwrap(),
                format!("{method} /api/v10{path} HTTP/1.1")
            );
            assert_eq!(
                req.lines()
                    .filter(|s| s.to_lowercase().starts_with("authorization:"))
                    .collect::<Vec<_>>(),
                [match auth {
                    Auth::Bot => format!("authorization: Bot {TOKEN}"),
                    Auth::Bearer(key) => format!("authorization: Bearer {key}"),
                    Auth::Grant { header, .. } => format!("authorization: Basic {header}"),
                }]
            );
            assert_eq!(
                req.matches(TOKEN).count(),
                usize::from(matches!(auth, Auth::Bot))
            );
            // Over-limit responses may be abandoned by the client.
            let _ = socket.write_all(reply.as_bytes());
        }
    });
    (transport, handle)
}
