//! Source-bound audio/video derivatives. Profiles and limits are injected by
//! callers; authorization, persistence, durable jobs and publication stay outside
//! this adapter. No output is returned until the encoded result is verified.
use crate::Error;
use serde_json::{Value, json};
use std::{future::Future, path::Path};
use tokio::io::AsyncReadExt;

pub trait MediaTools {
    fn probe(&self, path: &Path) -> impl Future<Output = Result<Value, Error>>;
    fn encode_audio(
        &self,
        _source: &Path,
        _output: &Path,
        _limits: &Value,
    ) -> impl Future<Output = Result<(), Error>> {
        async { Err("Audio encoding is unavailable".into()) }
    }
    fn encode_video(
        &self,
        _source: &Path,
        _output: &Path,
        _limits: &Value,
    ) -> impl Future<Output = Result<(), Error>> {
        async { Err("Video encoding is unavailable".into()) }
    }
    fn extract_frame(
        &self,
        _source: &Path,
        _output: &Path,
        _timestamp_ms: u64,
    ) -> impl Future<Output = Result<(), Error>> {
        async { Err("Frame extraction is unavailable".into()) }
    }
}
/// Owned input snapshots bytes and lineage before asynchronous adapter work.
pub struct MediaInput {
    pub content_type: String,
    pub source_version_id: String,
    pub source: Vec<u8>,
    pub square_crop: Option<Value>,
}
pub struct Rendition {
    pub id: String,
    pub source_version_id: String,
    pub role: &'static str,
    pub content_type: &'static str,
    pub body: Vec<u8>,
}
pub struct ProcessedMedia {
    pub metadata: Value,
    pub renditions: Vec<Rendition>,
}
impl ProcessedMedia {
    /// Existing MediaProcessor response contract, with explicit byte arrays for
    /// protocol tests/bridges. Native callers can consume the owned byte vectors.
    pub fn to_json(&self) -> Value {
        json!({"metadata":self.metadata,"renditions":self.renditions.iter().map(|r|json!({"id":r.id,"sourceVersionId":r.source_version_id,"role":r.role,"contentType":r.content_type,"byteLength":r.body.len(),"body":r.body})).collect::<Vec<_>>(),"measuredUnits":1})
    }
}
fn fail<T>(message: &'static str) -> Result<T, Error> {
    Err(message.into())
}
pub(crate) fn js_space(c: char) -> bool {
    matches!(c,'\u{0009}'..='\u{000d}'|'\u{0020}'|'\u{00a0}'|'\u{1680}'|'\u{2000}'..='\u{200a}'|'\u{2028}'|'\u{2029}'|'\u{202f}'|'\u{205f}'|'\u{3000}'|'\u{feff}')
}
fn nonempty(v: &Value) -> bool {
    v.as_str()
        .is_some_and(|s| !s.trim_matches(js_space).is_empty())
}
pub(crate) fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::String(s) => !s.is_empty(),
        Value::Number(n) => n.as_f64().is_some_and(|n| n != 0.0),
        _ => true,
    }
}
pub(crate) fn number(v: &Value) -> f64 {
    match v {
        Value::Null => 0.,
        Value::Bool(v) => u8::from(*v) as f64,
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::String(s) => {
            let s = s.trim_matches(js_space);
            if s.is_empty() {
                return 0.;
            }
            for (prefix, base) in [
                ("0x", 16),
                ("0X", 16),
                ("0b", 2),
                ("0B", 2),
                ("0o", 8),
                ("0O", 8),
            ] {
                if let Some(s) = s.strip_prefix(prefix) {
                    return if s.is_empty() {
                        f64::NAN
                    } else {
                        s.chars()
                            .try_fold(0., |v, c| {
                                c.to_digit(base).map(|d| v * (base as f64) + d as f64)
                            })
                            .unwrap_or(f64::NAN)
                    };
                }
            }
            if matches!(s, "Infinity" | "+Infinity") {
                return f64::INFINITY;
            }
            if s == "-Infinity" {
                return f64::NEG_INFINITY;
            }
            if s.bytes()
                .any(|c| !c.is_ascii_digit() && !b"+-.eE".contains(&c))
            {
                return f64::NAN;
            }
            s.parse().unwrap_or(f64::NAN)
        }
        Value::Array(a) if a.is_empty() => 0.,
        Value::Array(a) if a.len() == 1 => match &a[0] {
            Value::Null => 0.,
            Value::String(_) | Value::Number(_) => number(&a[0]),
            Value::Array(_) => number(&a[0]),
            _ => f64::NAN,
        },
        _ => f64::NAN,
    }
}
pub(crate) fn safe(v: &Value, min: f64) -> bool {
    v.as_f64().is_some_and(|v| {
        v.is_finite() && v.fract() == 0. && v >= min && v <= 9_007_199_254_740_991.
    })
}
fn positive(v: &Value) -> bool {
    v.as_f64().is_some_and(|v| v.is_finite() && v > 0.)
}
fn list(v: &Value) -> bool {
    v.as_array()
        .is_some_and(|v| !v.is_empty() && v.iter().all(nonempty))
}
fn contains(v: &Value, item: &Value) -> bool {
    v.as_array().is_some_and(|a| a.contains(item))
}
fn decimal(v: &Value) -> Result<f64, Error> {
    let s = v
        .as_str()
        .ok_or("Missing or invalid audio duration or sample rate.")?;
    let mut dots = 0;
    let mut digits = 0;
    for c in s.bytes() {
        if c == b'.' {
            dots += 1;
        } else if c.is_ascii_digit() {
            digits += 1;
        } else {
            return fail("Missing or invalid audio duration or sample rate.");
        }
    }
    if dots > 1 || digits == 0 {
        return fail("Missing or invalid audio duration or sample rate.");
    }
    let n = s.parse::<f64>().unwrap_or(f64::NAN);
    if !n.is_finite() || n <= 0. {
        return fail("Missing or invalid audio duration or sample rate.");
    }
    Ok(n)
}
/// Metadata admission, never proof of a complete media decode.
pub fn validate_audio(probe: &Value, p: &Value) -> Result<Value, Error> {
    if !nonempty(&p["profile"])
        || !positive(&p["maxDurationSeconds"])
        || !["maxChannels", "maxSampleRate", "maxStreams"]
            .iter()
            .all(|k| safe(&p[*k], 1.))
        || !list(&p["allowedContainers"])
        || !list(&p["allowedAudioCodecs"])
        || p.get("allowAttachedPicture")
            .is_some_and(|v| !v.is_boolean())
    {
        return fail("Invalid audio validation profile.");
    }
    let streams = probe["streams"]
        .as_array()
        .ok_or("Invalid audio stream set.")?;
    if streams.is_empty()
        || streams.len() as f64 > number(&p["maxStreams"])
        || streams.iter().any(|v| !v.is_object() && !v.is_array())
    {
        return fail("Invalid audio stream set.");
    }
    let mut indexes = Vec::new();
    for s in streams {
        if !safe(&s["index"], 0.) || indexes.contains(&number(&s["index"])) {
            return fail("Audio stream indexes must be unique non-negative integers.");
        }
        indexes.push(number(&s["index"]));
    }
    let audios = streams
        .iter()
        .filter(|s| s["codec_type"] == "audio")
        .collect::<Vec<_>>();
    if audios.len() != 1 {
        return fail("Exactly one audio stream is required.");
    }
    let other = streams
        .iter()
        .filter(|s| s["codec_type"] != "audio")
        .collect::<Vec<_>>();
    if other.iter().any(|s| {
        p["allowAttachedPicture"] != true
            || s["codec_type"] != "video"
            || (!s["disposition"]["attached_pic"].is_number()
                || number(&s["disposition"]["attached_pic"]) != 1.)
    }) {
        return fail("Unexpected non-audio stream.");
    }
    let s = audios[0];
    let container = &probe["format"]["format_name"];
    if !container.is_string() || !contains(&p["allowedContainers"], container) {
        return fail("Unsupported audio container.");
    }
    if !s["codec_name"].is_string() || !contains(&p["allowedAudioCodecs"], &s["codec_name"]) {
        return fail("Unsupported audio codec.");
    }
    let duration = decimal(&probe["format"]["duration"])?;
    let stream_duration = match s.get("duration") {
        None => duration,
        Some(v) if v == "N/A" => duration,
        Some(v) => decimal(v)?,
    };
    let duration = duration.max(stream_duration);
    if duration > number(&p["maxDurationSeconds"]) {
        return fail("Audio duration exceeds the active validation profile.");
    }
    let rate = decimal(&s["sample_rate"])?;
    if rate.fract() != 0.
        || rate > 9_007_199_254_740_991.
        || rate > number(&p["maxSampleRate"])
        || !safe(&s["channels"], 1.)
        || number(&s["channels"]) > number(&p["maxChannels"])
    {
        return fail("Audio channel or sample-rate limit exceeded.");
    }
    Ok(
        json!({"validationProfile":p["profile"],"durationSeconds":duration,"container":container,"audioCodec":s["codec_name"],"streamIndex":s["index"],"channels":s["channels"],"sampleRate":rate,"hasAttachedPicture":!other.is_empty()}),
    )
}
pub fn frame_plan(duration: f64, interval: f64, max_frames: f64) -> Result<Vec<u64>, Error> {
    if !duration.is_finite() || duration <= 0. || !interval.is_finite() || interval <= 0. {
        return fail("Frame timing must be positive");
    }
    let duration_ms = (duration * 1000. + 0.5).floor();
    let interval_ms = (interval * 1000. + 0.5).floor();
    if ![duration_ms, interval_ms]
        .iter()
        .all(|v| v.is_finite() && *v <= 9_007_199_254_740_991.)
        || interval_ms < 1.
        || max_frames < 1.
        || max_frames.fract() != 0.
        || max_frames > 9_007_199_254_740_991.
    {
        return fail("Frame timing or budget must fit safe integer precision");
    }
    let final_ms = (duration_ms - 1.).max(0.);
    let count = (duration_ms / interval_ms).ceil();
    let append = count == 0. || (count - 1.) * interval_ms != final_ms;
    if count + u8::from(append) as f64 > max_frames {
        return fail("Frame plan exceeds the frame budget");
    }
    let mut plan = (0..count as u64)
        .map(|n| (n as f64 * interval_ms) as u64)
        .collect::<Vec<_>>();
    if append {
        plan.push(final_ms as u64);
    }
    Ok(plan)
}
fn find_stream<'a>(streams: &'a [Value], kind: &str) -> Result<Option<&'a Value>, Error> {
    for stream in streams {
        if stream.is_null() {
            return fail("Malformed video stream");
        }
        if stream["codec_type"] == kind {
            return Ok(Some(stream));
        }
    }
    Ok(None)
}
pub fn validate_video(probe: &Value, p: &Value) -> Result<Value, Error> {
    if !truthy(&p["profile"])
        || !positive(&p["maxDurationSeconds"])
        || !["maxWidth", "maxHeight"].iter().all(|k| safe(&p[*k], 1.))
        || !p["allowedContainers"].is_array()
        || !p["allowedVideoCodecs"].is_array()
    {
        return fail("Invalid video validation profile");
    }
    let streams = probe["streams"]
        .as_array()
        .ok_or("Malformed video streams")?;
    let video = find_stream(streams, "video")?
        .ok_or("Malformed video or missing decodable video stream")?;
    let audio = find_stream(streams, "audio")?;
    let duration = probe["format"]
        .get("duration")
        .map(number)
        .unwrap_or(f64::NAN);
    if !duration.is_finite() || duration <= 0. {
        return fail("Malformed video or missing decodable video stream");
    }
    if duration > number(&p["maxDurationSeconds"]) {
        return fail("Video duration exceeds the active validation profile");
    }
    let container = if truthy(&probe["format"]["format_name"]) {
        probe["format"]["format_name"].clone()
    } else {
        json!("")
    };
    if !contains(&p["allowedContainers"], &container) {
        return fail("Unsupported video container");
    }
    if !truthy(&video["codec_name"]) || !contains(&p["allowedVideoCodecs"], &video["codec_name"]) {
        return fail("Unsupported video codec");
    }
    if !["width", "height"].iter().all(|k| {
        safe(&video[*k], 1.)
            && number(&video[*k]) <= number(&p[format!("max{}{}", k[..1].to_uppercase(), &k[1..])])
    }) {
        return fail("Video dimensions exceed the active validation profile");
    }
    let mut side_rotation = None;
    match video.get("side_data_list") {
        None | Some(Value::Null) => {}
        Some(Value::Array(entries)) => {
            for entry in entries {
                if entry.is_null() {
                    return fail("Malformed video rotation");
                }
                if entry["rotation"].is_number() {
                    side_rotation = Some(&entry["rotation"]);
                    break;
                }
            }
        }
        _ => return fail("Malformed video rotation"),
    }
    let rotation = side_rotation
        .or_else(|| video["tags"].get("rotate"))
        .map(number)
        .unwrap_or(0.);
    let bitrate = probe["format"]
        .get("bit_rate")
        .map(number)
        .unwrap_or(f64::NAN);
    let frames = frame_plan(
        duration,
        p["frameIntervalSeconds"].as_f64().unwrap_or(f64::NAN),
        p.get("maxFrames")
            .map(number)
            .filter(|_| p.get("maxFrames").is_some_and(Value::is_number))
            .unwrap_or(if p.get("maxFrames").is_none() {
                10_000.
            } else {
                f64::NAN
            }),
    )?;
    let mut out = json!({"validationProfile":p["profile"],"durationSeconds":duration,"container":container,"videoCodec":video["codec_name"],"width":video["width"],"height":video["height"],"rotation":if rotation.is_finite(){rotation}else{0.},"hasAudio":audio.is_some(),"frameTimestampsMs":frames});
    if bitrate.is_finite() && bitrate >= 0. {
        out["bitrate"] = json!(bitrate);
    }
    if let Some(codec) = audio.and_then(|a| a.get("codec_name")) {
        out["audioCodec"] = codec.clone();
    }
    Ok(out)
}
#[derive(Clone, Copy)]
pub struct ByteLimits {
    pub max_source_bytes: u64,
    pub max_output_bytes: u64,
}
#[derive(Clone, Copy)]
pub struct VideoLimits {
    pub bytes: ByteLimits,
    pub max_width: u64,
    pub max_height: u64,
}
fn valid_limit(n: u64) -> bool {
    n > 0 && n <= 9_007_199_254_740_991
}
fn admit(input: &MediaInput, kind: &str, max: u64) -> Result<(), Error> {
    if !input.content_type.starts_with(kind)
        || !nonempty(&json!(input.source_version_id))
        || input.source.is_empty()
        || input.source.len() as u64 > max
        || input.square_crop.is_some()
    {
        return fail("A bounded versioned source without image crop is required.");
    }
    Ok(())
}
fn directory() -> Result<tempfile::TempDir, Error> {
    crate::attempt::directory("ubeeq-media-", None)
}
async fn stage(directory: &Path, bytes: &[u8]) -> Result<std::path::PathBuf, Error> {
    use tokio::io::AsyncWriteExt;
    let path = directory.join("source");
    let mut options = tokio::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options.open(&path).await?;
    file.write_all(bytes).await?;
    file.flush().await?;
    Ok(path)
}
async fn output(path: &Path, min: u64, max: u64) -> Result<Vec<u8>, Error> {
    let size = tokio::fs::metadata(path).await?.len();
    if size < min || size > max {
        return fail("Output exceeds byte budget.");
    }
    let mut bytes = Vec::new();
    tokio::fs::File::open(path)
        .await?
        .take(max.saturating_add(1))
        .read_to_end(&mut bytes)
        .await?;
    if bytes.len() as u64 != size {
        return fail("Output changed after size verification.");
    }
    Ok(bytes)
}
fn result(
    input: &MediaInput,
    metadata: Value,
    role: &'static str,
    kind: &str,
    mime: &'static str,
    body: Vec<u8>,
) -> ProcessedMedia {
    ProcessedMedia {
        metadata,
        renditions: vec![Rendition {
            id: format!("{kind}:{}", input.source_version_id),
            source_version_id: input.source_version_id.clone(),
            role,
            content_type: mime,
            body,
        }],
    }
}
pub struct AudioProcessor<T> {
    tools: T,
    profile: Value,
    limits: ByteLimits,
}
impl<T: MediaTools> AudioProcessor<T> {
    pub fn new(tools: T, profile: Value, limits: ByteLimits) -> Result<Self, Error> {
        if !valid_limit(limits.max_source_bytes) || !valid_limit(limits.max_output_bytes) {
            return fail("Audio byte budgets must be positive safe integers.");
        }
        Ok(Self {
            tools,
            profile,
            limits,
        })
    }
    pub async fn process(&self, input: MediaInput) -> Result<ProcessedMedia, Error> {
        admit(&input, "audio/", self.limits.max_source_bytes)?;
        let directory = directory()?;
        let source = stage(directory.path(), &input.source).await?;
        let target = directory.path().join("audio.mp3");
        let mut metadata = validate_audio(&self.tools.probe(&source).await?, &self.profile)?;
        self.tools.encode_audio(&source,&target,&json!({"streamIndex":metadata["streamIndex"],"maxDurationSeconds":metadata["durationSeconds"],"maxOutputBytes":self.limits.max_output_bytes})).await?;
        let body = output(&target, 1, self.limits.max_output_bytes).await?;
        if body.len() < 3 || !(body.starts_with(b"ID3") || (body[0] == 255 && body[1] & 224 == 224))
        {
            return fail("Audio tool did not produce MP3 bytes.");
        }
        let duration = number(&metadata["durationSeconds"]);
        let out = validate_audio(
            &self.tools.probe(&target).await?,
            &json!({"profile":"mp3-output-v1","maxDurationSeconds":duration+0.15,"maxChannels":2,"maxSampleRate":44100,"maxStreams":1,"allowedContainers":["mp3"],"allowedAudioCodecs":["mp3"]}),
        )?;
        if number(&out["channels"]) != 2.
            || number(&out["sampleRate"]) != 44100.
            || (number(&out["durationSeconds"]) - duration).abs() > 0.15
        {
            return fail("Audio output duration or encoding does not match the admitted source.");
        }
        metadata["contentType"] = json!(input.content_type);
        metadata["renditionDurationSeconds"] = out["durationSeconds"].clone();
        Ok(result(
            &input,
            metadata,
            "preview",
            "audio",
            "audio/mpeg",
            body,
        ))
    }
}
pub struct VideoProcessor<T> {
    tools: T,
    profile: Value,
    limits: VideoLimits,
}
impl<T: MediaTools> VideoProcessor<T> {
    pub fn new(tools: T, profile: Value, limits: VideoLimits) -> Result<Self, Error> {
        if !valid_limit(limits.bytes.max_source_bytes)
            || !valid_limit(limits.bytes.max_output_bytes)
            || !valid_limit(limits.max_width)
            || !valid_limit(limits.max_height)
            || limits.max_width < 2
            || limits.max_height < 2
            || !profile["allowedAudioCodecs"].is_array()
            || !safe(&profile["maxAudioChannels"], 1.)
            || !safe(&profile["maxAudioSampleRate"], 1.)
        {
            return fail("Invalid video rendition budgets.");
        }
        Ok(Self {
            tools,
            profile,
            limits,
        })
    }
    pub async fn process(&self, input: MediaInput) -> Result<ProcessedMedia, Error> {
        admit(&input, "video/", self.limits.bytes.max_source_bytes)?;
        let directory = directory()?;
        let source = stage(directory.path(), &input.source).await?;
        let target = directory.path().join("video.mp4");
        let probe = self.tools.probe(&source).await?;
        let metadata = validate_video(&probe, &self.profile)?;
        let streams = probe["streams"]
            .as_array()
            .ok_or("Invalid video stream set")?;
        let video = streams
            .iter()
            .filter(|s| s["codec_type"] == "video")
            .collect::<Vec<_>>();
        let audio = streams
            .iter()
            .filter(|s| s["codec_type"] == "audio")
            .collect::<Vec<_>>();
        if video.len() != 1
            || truthy(&video[0]["disposition"]["attached_pic"])
            || audio.len() > 1
            || streams.len() != video.len() + audio.len()
        {
            return fail("Video rendition requires one video and at most one audio stream.");
        }
        if let Some(a) = audio.first() {
            let rate = number(a.get("sample_rate").unwrap_or(&json!("undefined")));
            if !contains(&self.profile["allowedAudioCodecs"], &a["codec_name"])
                || !safe(&a["channels"], 1.)
                || number(&a["channels"]) > number(&self.profile["maxAudioChannels"])
                || !rate.is_finite()
                || rate.fract() != 0.
                || rate < 1.
                || rate > 9_007_199_254_740_991.
                || rate > number(&self.profile["maxAudioSampleRate"])
            {
                return fail("Audio stream exceeds video rendition profile.");
            }
        }
        self.tools.encode_video(&source,&target,&json!({"maxSourceBytes":self.limits.bytes.max_source_bytes,"maxOutputBytes":self.limits.bytes.max_output_bytes,"maxWidth":self.limits.max_width,"maxHeight":self.limits.max_height,"maxDurationSeconds":metadata["durationSeconds"],"hasAudio":!audio.is_empty()})).await?;
        let body = output(&target, 12, self.limits.bytes.max_output_bytes).await?;
        if &body[4..8] != b"ftyp" {
            return fail("Video tool did not produce MP4 bytes.");
        }
        let duration = number(&metadata["durationSeconds"]);
        let output_probe = self.tools.probe(&target).await?;
        let out = validate_video(
            &output_probe,
            &json!({"profile":"mp4-output-v1","maxDurationSeconds":duration+0.25,"maxWidth":self.limits.max_width,"maxHeight":self.limits.max_height,"allowedContainers":["mov,mp4,m4a,3gp,3g2,mj2"],"allowedVideoCodecs":["h264"],"frameIntervalSeconds":duration+1.,"maxFrames":2}),
        )?;
        let out_streams = output_probe["streams"]
            .as_array()
            .ok_or("Invalid video output streams")?;
        let out_audio = out_streams
            .iter()
            .filter(|s| s["codec_type"] == "audio")
            .collect::<Vec<_>>();
        if (number(&out["durationSeconds"]) - duration).abs() > 0.25
            || number(&out["rotation"]) != 0.
            || number(&out["width"]) % 2. != 0.
            || number(&out["height"]) % 2. != 0.
            || out_streams.len() != if audio.is_empty() { 1 } else { 2 }
            || out_audio.len() != audio.len()
            || !audio.is_empty()
                && (out_audio[0]["codec_name"] != "aac"
                    || number(&out_audio[0]["channels"]) != 2.
                    || number(&out_audio[0]["sample_rate"]) != 48000.)
        {
            return fail("Video output does not match the admitted encoding.");
        }
        let mut metadata = metadata;
        metadata.as_object_mut().unwrap().remove("bitrate");
        metadata.as_object_mut().unwrap().remove("audioCodec");
        metadata
            .as_object_mut()
            .unwrap()
            .remove("frameTimestampsMs");
        metadata["contentType"] = json!(input.content_type);
        metadata["renditionWidth"] = out["width"].clone();
        metadata["renditionHeight"] = out["height"].clone();
        metadata["renditionDurationSeconds"] = out["durationSeconds"].clone();
        Ok(result(
            &input,
            metadata,
            "preview",
            "video",
            "video/mp4",
            body,
        ))
    }
}
pub struct PosterProcessor<T> {
    tools: T,
    profile: Value,
    max_output_bytes: u64,
}
impl<T: MediaTools> PosterProcessor<T> {
    pub fn new(tools: T, profile: Value, max_output_bytes: u64) -> Result<Self, Error> {
        if !valid_limit(max_output_bytes) {
            return fail("Poster byte budget must be a positive integer");
        }
        Ok(Self {
            tools,
            profile,
            max_output_bytes,
        })
    }
    pub async fn process(&self, input: MediaInput) -> Result<ProcessedMedia, Error> {
        if !input.content_type.starts_with("video/")
            || input.source.is_empty()
            || !nonempty(&json!(input.source_version_id))
        {
            return fail("A versioned video source is required");
        }
        let directory = directory()?;
        let source = stage(directory.path(), &input.source).await?;
        let target = directory.path().join("poster.jpg");
        let mut metadata = validate_video(&self.tools.probe(&source).await?, &self.profile)?;
        self.tools.extract_frame(&source, &target, 0).await?;
        let body = output(&target, 1, self.max_output_bytes).await?;
        if !body.starts_with(&[255, 216, 255]) {
            return fail("Video tool did not produce a JPEG poster");
        }
        metadata.as_object_mut().unwrap().remove("bitrate");
        metadata.as_object_mut().unwrap().remove("audioCodec");
        metadata
            .as_object_mut()
            .unwrap()
            .remove("frameTimestampsMs");
        metadata["contentType"] = json!(input.content_type);
        Ok(result(
            &input,
            metadata,
            "poster",
            "poster",
            "image/jpeg",
            body,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    struct PendingProbe(Arc<Mutex<Option<std::path::PathBuf>>>);
    impl MediaTools for PendingProbe {
        async fn probe(&self, path: &Path) -> Result<Value, Error> {
            *self.0.lock().unwrap() = Some(path.parent().unwrap().to_path_buf());
            std::future::pending().await
        }
    }
    #[tokio::test]
    async fn cancelled_processing_removes_the_private_source_attempt() {
        let path = Arc::new(Mutex::new(None));
        let processor = AudioProcessor::new(
            PendingProbe(path.clone()),
            json!({}),
            ByteLimits {
                max_source_bytes: 10,
                max_output_bytes: 10,
            },
        )
        .unwrap();
        let mut future = Box::pin(processor.process(MediaInput {
            content_type: "audio/wav".into(),
            source_version_id: "v1".into(),
            source: vec![1, 2, 3],
            square_crop: None,
        }));
        let captured=tokio::time::timeout(std::time::Duration::from_secs(5),async {
            tokio::select! {
                _=&mut future=>panic!("Expected a pending media tool"),
                path=async {loop{if let Some(path)=path.lock().unwrap().clone(){break path;}tokio::time::sleep(std::time::Duration::from_millis(1)).await;}}=>path,
            }
        }).await.unwrap();
        assert!(captured.join("source").exists());
        drop(future);
        assert!(!captured.exists());
    }
}
