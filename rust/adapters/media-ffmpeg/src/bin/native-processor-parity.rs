//! Explicit local-tool qualification driver. Inputs and binaries are synthetic
//! fixtures supplied by the test orchestrator; no ambient credentials or network.
use serde_json::{Value, json};
use std::{
    io::{self, Read},
    path::PathBuf,
};
use ubeeq_media_ffmpeg::{
    Error,
    processing::{
        AudioProcessor, ByteLimits, MediaInput, PosterProcessor, VideoLimits, VideoProcessor,
    },
    tools::NativeTools,
};
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Error> {
    let mut text = String::new();
    io::stdin().read_to_string(&mut text)?;
    let input: Value = serde_json::from_str(&text)?;
    let ffmpeg = PathBuf::from(input["ffmpeg"].as_str().unwrap());
    let ffprobe = PathBuf::from(input["ffprobe"].as_str().unwrap());
    assert!(ffmpeg.is_absolute() && ffprobe.is_absolute());
    let mut out = Vec::new();
    for c in input["cases"].as_array().unwrap() {
        let tools = NativeTools::new(ffmpeg.clone(), ffprobe.clone(), 10_000, 320)?;
        let l = &c["limits"];
        let bytes = ByteLimits {
            max_source_bytes: l["maxSourceBytes"].as_u64().unwrap(),
            max_output_bytes: l["maxOutputBytes"].as_u64().unwrap(),
        };
        let i = &c["input"];
        let input = MediaInput {
            source: serde_json::from_value(i["source"].clone())?,
            content_type: i["contentType"].as_str().unwrap().into(),
            source_version_id: i["sourceVersionId"].as_str().unwrap().into(),
            square_crop: None,
        };
        let result = match c["operation"].as_str().unwrap() {
            "audio" => {
                AudioProcessor::new(tools, c["profile"].clone(), bytes)?
                    .process(input)
                    .await
            }
            "video" => {
                VideoProcessor::new(
                    tools,
                    c["profile"].clone(),
                    VideoLimits {
                        bytes,
                        max_width: 64,
                        max_height: 64,
                    },
                )?
                .process(input)
                .await
            }
            "poster" => {
                PosterProcessor::new(tools, c["profile"].clone(), bytes.max_output_bytes)?
                    .process(input)
                    .await
            }
            _ => return Err("Unknown native fixture".into()),
        };
        out.push(match result {
            Ok(v) => json!({"ok":true,"result":v.to_json()}),
            Err(_) => json!({"ok":false}),
        });
    }
    println!("{}", serde_json::to_string(&out)?);
    Ok(())
}
