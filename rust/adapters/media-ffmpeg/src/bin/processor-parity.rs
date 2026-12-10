//! Synthetic media adapter protocol driver. No environment or provider access.
use serde_json::{Value, json};
use std::{
    io::{self, Read},
    path::Path,
    sync::{Arc, Mutex},
};
use ubeeq_media_ffmpeg::{
    Error,
    processing::{
        self, AudioProcessor, ByteLimits, MediaInput, MediaTools, PosterProcessor, VideoLimits,
        VideoProcessor,
    },
};
#[derive(Clone)]
struct ScriptTools {
    case: Value,
    trace: Arc<Mutex<Vec<Value>>>,
    directories: Arc<Mutex<Vec<std::path::PathBuf>>>,
}
impl ScriptTools {
    fn record(&self, row: Value) -> Result<(), Error> {
        let mut trace = self.trace.lock().unwrap();
        trace.push(row);
        if self.case["failAt"].as_u64() == Some(trace.len() as u64) {
            return Err("Synthetic media tool failure".into());
        }
        Ok(())
    }
    async fn encode(
        &self,
        op: &str,
        source: &Path,
        target: &Path,
        options: &Value,
    ) -> Result<(), Error> {
        let source_bytes = tokio::fs::read(source).await?;
        #[cfg(unix)]
        let mode = {
            use std::os::unix::fs::PermissionsExt;
            tokio::fs::metadata(source).await?.permissions().mode() & 0o777
        };
        #[cfg(not(unix))]
        let mode = 0o600;
        self.record(json!({"op":op,"source":source_bytes,"mode":mode,"options":options}))?;
        let bytes: Vec<u8> = serde_json::from_value(self.case["body"].clone())?;
        tokio::fs::write(target, bytes).await?;
        Ok(())
    }
}
impl MediaTools for ScriptTools {
    async fn probe(&self, path: &Path) -> Result<Value, Error> {
        self.directories
            .lock()
            .unwrap()
            .push(path.parent().unwrap().into());
        let source = path.file_name().unwrap() == "source";
        self.record(json!({"op":"probe","path":if source{"source"}else{path.file_name().unwrap().to_str().unwrap()}}))?;
        Ok(self.case[if source { "sourceProbe" } else { "outputProbe" }].clone())
    }
    async fn encode_audio(&self, s: &Path, t: &Path, l: &Value) -> Result<(), Error> {
        self.encode("audio", s, t, l).await
    }
    async fn encode_video(&self, s: &Path, t: &Path, l: &Value) -> Result<(), Error> {
        self.encode("video", s, t, l).await
    }
    async fn extract_frame(&self, s: &Path, t: &Path, at: u64) -> Result<(), Error> {
        self.encode("frame", s, t, &json!({"timestampMs":at})).await
    }
}
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Error> {
    let mut input = String::new();
    io::stdin().read_to_string(&mut input)?;
    let cases: Vec<Value> = serde_json::from_str(&input)?;
    let mut output = Vec::new();
    for case in cases {
        let trace = Arc::new(Mutex::new(Vec::new()));
        let directories = Arc::new(Mutex::new(Vec::new()));
        let tools = ScriptTools {
            case: case.clone(),
            trace: trace.clone(),
            directories: directories.clone(),
        };
        let p = case["profile"].clone();
        let l = &case["limits"];
        let bytes = ByteLimits {
            max_source_bytes: l["maxSourceBytes"].as_u64().unwrap_or(0),
            max_output_bytes: l["maxOutputBytes"].as_u64().unwrap_or(0),
        };
        let v = &case["input"];
        let input = MediaInput {
            source: serde_json::from_value(v["source"].clone())?,
            source_version_id: v["sourceVersionId"].as_str().unwrap_or("").into(),
            content_type: v["contentType"].as_str().unwrap_or("").into(),
            square_crop: v.get("squareCrop").cloned(),
        };
        let result = match case["operation"].as_str().unwrap() {
            "audio" => match AudioProcessor::new(tools, p, bytes) {
                Ok(v) => v.process(input).await,
                Err(e) => Err(e),
            },
            "video" => match VideoProcessor::new(
                tools,
                p,
                VideoLimits {
                    bytes,
                    max_width: l["maxWidth"].as_u64().unwrap_or(0),
                    max_height: l["maxHeight"].as_u64().unwrap_or(0),
                },
            ) {
                Ok(v) => v.process(input).await,
                Err(e) => Err(e),
            },
            "poster" => match PosterProcessor::new(tools, p, bytes.max_output_bytes) {
                Ok(v) => v.process(input).await,
                Err(e) => Err(e),
            },
            "audio-metadata" => {
                processing::validate_audio(&case["sourceProbe"], &p).map(|metadata| {
                    processing::ProcessedMedia {
                        metadata,
                        renditions: Vec::new(),
                    }
                })
            }
            "video-metadata" => {
                processing::validate_video(&case["sourceProbe"], &p).map(|metadata| {
                    processing::ProcessedMedia {
                        metadata,
                        renditions: Vec::new(),
                    }
                })
            }
            _ => return Err("Unknown synthetic processor".into()),
        };
        let cleaned = directories
            .lock()
            .unwrap()
            .iter()
            .all(|path| !path.exists());
        let mut row = match result {
            Ok(v) => json!({"ok":true,"result":v.to_json()}),
            Err(_) => json!({"ok":false}),
        };
        row["trace"] = json!(*trace.lock().unwrap());
        row["cleaned"] = json!(cleaned);
        output.push(row);
    }
    println!("{}", serde_json::to_string(&output)?);
    Ok(())
}
