//! Deterministic transport for the tests and the local contract comparison.
//! Never constructs an HTTP client. Trace only requests using these fixtures.
use serde_json::{Value, json};
use std::{collections::VecDeque, sync::Mutex};
use ubeeq_youtube::{Progress, Reply, Request, Source, Transport, TransportError};

pub const SESSION: &str = "https://www.googleapis.com/upload/youtube/v3/videos?upload_id=fixture";
pub const TOKEN: &str = "synthetic";
pub struct Mock {
    replies: Mutex<VecDeque<Value>>,
    trace: Mutex<Vec<Value>>,
}
impl Mock {
    pub fn new(replies: Vec<Value>) -> Self {
        Self {
            replies: Mutex::new(replies.into()),
            trace: Mutex::default(),
        }
    }
    pub fn trace(&self) -> Vec<Value> {
        self.trace.lock().unwrap().clone()
    }
}
impl Transport for &Mock {
    async fn send(&self, request: Request) -> Result<Reply, TransportError> {
        let req = request.as_http();
        let auth = &req.headers()["authorization"];
        assert!(auth.is_sensitive());
        assert!(auth == "Bearer synthetic");
        let mut headers = serde_json::Map::new();
        for (name, v) in req.headers() {
            if name != "authorization" {
                headers.insert(name.to_string(), json!(v.to_str().unwrap()));
            }
        }
        let bytes = req
            .body()
            .map(|body| body.as_bytes().unwrap())
            .unwrap_or_default();
        let url = if req.method() == "PUT" {
            assert!(req.url().as_str() == SESSION);
            "session"
        } else {
            req.url().as_str()
        };
        let data = if req.method() == "POST" {
            serde_json::from_slice::<Value>(bytes).unwrap()
        } else {
            json!(bytes.len())
        };
        self.trace
            .lock()
            .unwrap()
            .push(json!({"method":req.method().as_str(),"url":url,"headers":headers,"data":data}));
        let event = self
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .expect("unplanned request");
        if event.is_null() {
            return Err(TransportError::Unavailable);
        }
        let mut headers = reqwest::header::HeaderMap::new();
        if let Some(map) = event["headers"].as_object() {
            for (name, value) in map {
                for v in value
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_else(|| std::slice::from_ref(value))
                {
                    headers.append(
                        name.parse::<reqwest::header::HeaderName>().unwrap(),
                        v.as_str().unwrap().parse().unwrap(),
                    );
                }
            }
        }
        let body = match event.get("body") {
            None => Vec::new(),
            Some(Value::String(text)) => text.as_bytes().to_vec(),
            Some(value) => serde_json::to_vec(value).unwrap(),
        };
        Ok(Reply {
            status: event["status"].as_u64().unwrap().try_into().unwrap(),
            body,
            headers,
        })
    }
}

#[derive(Default)]
pub struct Local {
    pub checks: usize,
    pub reads: Vec<(u64, usize)>,
    pub checkpoints: Vec<Progress>,
    pub refuse: Option<usize>,
    pub truncate: bool,
    pub lose_checkpoint: Option<usize>,
}
impl Source for Local {
    type Error = &'static str;
    async fn authorize(&mut self) -> Result<(), Self::Error> {
        self.checks += 1;
        if self.refuse == Some(self.checks) {
            return Err("revoked");
        }
        Ok(())
    }
    async fn read(&mut self, offset: u64, length: usize) -> Result<Vec<u8>, Self::Error> {
        self.reads.push((offset, length));
        Ok(vec![0; length - usize::from(self.truncate)])
    }
    async fn checkpoint(&mut self, progress: &Progress) -> Result<(), Self::Error> {
        if self.lose_checkpoint == Some(self.checkpoints.len() + 1) {
            return Err("simulated lost checkpoint");
        }
        self.checkpoints.push(progress.clone());
        Ok(())
    }
}
