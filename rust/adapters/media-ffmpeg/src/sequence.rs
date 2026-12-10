//! Owned-source sequence rendering. Limits are injected by the host; pricing,
//! entitlement, authorization, persistence and remote URLs are not renderer inputs.
use crate::{
    Error,
    processing::{js_space, number, safe, truthy},
};
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    future::Future,
    path::{Path, PathBuf},
};
use tokio::io::AsyncWriteExt;
mod native;
pub use native::{CommandError, NativeSequenceTools};
const SAFE_FORMATS: &str = "mov,matroska,webm,avi,mpegts,mpegvideo,png_pipe,jpeg_pipe,mjpeg,image2";
#[derive(Clone)]
pub struct Limits {
    pub min_width: u32,
    pub max_width: u32,
    pub min_height: u32,
    pub max_height: u32,
    pub max_clips: usize,
    pub max_duration_seconds: f64,
    pub frame_rates: Vec<[u32; 2]>,
    pub min_gain_db: f64,
    pub max_gain_db: f64,
}
impl Limits {
    fn validate(&self) -> Result<(), Error> {
        if self.min_width == 0
            || self.min_height == 0
            || self.min_width > self.max_width
            || self.min_height > self.max_height
            || self.max_clips == 0
            || self.frame_rates.is_empty()
            || self.frame_rates.iter().any(|r| r[0] == 0 || r[1] == 0)
            || !self.max_duration_seconds.is_finite()
            || self.max_duration_seconds <= 0.
            || !self.min_gain_db.is_finite()
            || !self.max_gain_db.is_finite()
            || self.min_gain_db > self.max_gain_db
        {
            return Err("Explicit bounded sequence limits are required".into());
        }
        Ok(())
    }
}
fn js(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(v) => v.to_string(),
        Value::Number(n) => numeric(n.as_f64().unwrap_or(f64::NAN)),
        Value::String(s) => s.clone(),
        Value::Array(a) => a
            .iter()
            .map(|v| if v.is_null() { String::new() } else { js(v) })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".into(),
    }
}
fn numeric(n: f64) -> String {
    if n.is_nan() {
        "NaN".into()
    } else if n == f64::INFINITY {
        "Infinity".into()
    } else if n == f64::NEG_INFINITY {
        "-Infinity".into()
    } else {
        ryu_js::Buffer::new().format(n).into()
    }
}
fn fixed6(value: f64) -> String {
    if value >= 1e21 {
        return numeric(value);
    }
    if value == 0. {
        return "0.000000".into();
    }
    // Exact binary64 to decimal rounding (ties upward for nonnegative frame
    // times), avoiding double rounding at the six-place trim boundary.
    let bits = value.to_bits();
    let exponent = ((bits >> 52) & 0x7ff) as i32 - 1023 - 52;
    let scaled = u128::from((bits & ((1 << 52) - 1)) | (1 << 52)) * 1_000_000;
    let rounded = if exponent >= 0 {
        scaled << exponent
    } else {
        let shift = (-exponent) as u32;
        if shift >= 128 {
            0
        } else {
            let whole = scaled >> shift;
            let remainder = scaled - (whole << shift);
            whole + u128::from(shift > 0 && remainder >= (1u128 << (shift - 1)))
        }
    };
    format!("{}.{:06}", rounded / 1_000_000, rounded % 1_000_000)
}
fn background_allowed(s: &str) -> bool {
    let s = s.trim_matches(js_space);
    if s.is_empty() {
        return true;
    }
    let (base, opacity) = s
        .split_once('@')
        .map(|(a, b)| (a, Some(b)))
        .unwrap_or((s, None));
    if let Some(o) = opacity {
        let valid = if o == "0" || o == "1" {
            true
        } else if let Some(tail) = o.strip_prefix("0.") {
            !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit())
        } else if let Some(tail) = o.strip_prefix("1.") {
            !tail.is_empty() && tail.bytes().all(|b| b == b'0')
        } else {
            false
        };
        if !valid {
            return false;
        }
    }
    let hex = base.strip_prefix('#').unwrap_or(base);
    ((3..=8).contains(&hex.len()) && hex.bytes().all(|b| b.is_ascii_hexdigit()))
        || (!base.is_empty() && base.bytes().all(|b| b.is_ascii_alphabetic()))
}
pub fn normalize_background(value: Option<&str>) -> String {
    let Some(value) = value.filter(|s| !s.is_empty()) else {
        return "#000000".into();
    };
    let s = value.trim_matches(js_space);
    if !s.starts_with('#') && (3..=6).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit())
    {
        format!("#{s}")
    } else {
        s.into()
    }
}
/// An owned validated snapshot. Validation grants no rights to source assets.
#[derive(Clone)]
pub struct Composition {
    value: Value,
    fps: f64,
    total_frames: f64,
}
impl Composition {
    pub fn capture(value: &Value, limits: &Limits) -> Result<Self, Error> {
        limits.validate()?;
        let output = value.get("output").ok_or("Missing sequence output")?;
        for (key, min, max) in [
            ("width", limits.min_width, limits.max_width),
            ("height", limits.min_height, limits.max_height),
        ] {
            let n = output.get(key).map(number).unwrap_or(f64::NAN);
            if n < (min as f64) || n > (max as f64) || n % 2. != 0. {
                return Err("Invalid sequence dimensions".into());
            }
        }
        let fps = &output["fps"];
        if !limits.frame_rates.iter().any(|rate| {
            fps["num"].as_f64() == Some(rate[0] as f64)
                && fps["den"].as_f64() == Some(rate[1] as f64)
        }) {
            return Err("Unsupported sequence frame rate".into());
        }
        let fps = fps["num"].as_f64().unwrap() / fps["den"].as_f64().unwrap();
        let clips = value["clips"].as_array().ok_or("Invalid sequence clips")?;
        if clips.is_empty() || clips.len() > limits.max_clips {
            return Err("Invalid sequence clip count".into());
        }
        let mut total_frames = 0.;
        for c in clips {
            if !safe(&c["inFrame"], 0.)
                || !safe(&c["outFrame"], 0.)
                || number(&c["outFrame"]) <= number(&c["inFrame"])
            {
                return Err("Invalid sequence frame range".into());
            }
            total_frames += number(&c["outFrame"]) - number(&c["inFrame"]);
            if let Some(a) = c.get("audio").filter(|a| truthy(a))
                && (a.get("gainDb").is_some_and(|v| {
                    v.as_f64().is_none_or(|n| {
                        !n.is_finite() || !(limits.min_gain_db..=limits.max_gain_db).contains(&n)
                    })
                }) || a.get("muted").is_some_and(|v| !v.is_boolean()))
            {
                return Err("Invalid sequence audio options".into());
            }
        }
        if total_frames / fps > limits.max_duration_seconds {
            return Err("Sequence exceeds duration limit".into());
        }
        if output
            .get("audioSampleRate")
            .is_some_and(|v| v.as_f64() != Some(48000.))
            || output
                .get("audioChannels")
                .is_some_and(|v| v.as_f64() != Some(2.))
            || output.get("colorMode").is_some_and(|v| v != "sdr-rec709")
        {
            return Err("Unsupported sequence output format".into());
        }
        if output
            .get("background")
            .is_some_and(|v| v.as_str().is_none_or(|s| !background_allowed(s)))
        {
            return Err("Invalid sequence background".into());
        }
        Ok(Self {
            value: value.clone(),
            fps,
            total_frames,
        })
    }
    pub fn compile(&self, mut has_audio: impl FnMut(usize) -> bool) -> Value {
        let o = &self.value["output"];
        let rate = format!("{}/{}", js(&o["fps"]["num"]), js(&o["fps"]["den"]));
        let width = js(&o["width"]);
        let height = js(&o["height"]);
        let background = normalize_background(o.get("background").and_then(Value::as_str));
        let mut chains = Vec::new();
        let mut concat = String::new();
        for (i, c) in self.value["clips"].as_array().unwrap().iter().enumerate() {
            let start = number(&c["inFrame"]);
            let end = number(&c["outFrame"]);
            let duration = (end - start) / self.fps;
            let samples =
                (duration * o.get("audioSampleRate").map(number).unwrap_or(f64::NAN)).round();
            chains.push(format!("[{i}:v:0]setpts=PTS-STARTPTS,fps=fps={rate}:start_time=0:round=near,trim=start_frame={}:end_frame={},setpts=PTS-STARTPTS,scale=trunc(iw*sar/2)*2:ih,setsar=1,scale={width}:{height}:force_original_aspect_ratio=decrease:force_divisible_by=2:out_color_matrix=bt709,pad={width}:{height}:(ow-iw)/2:(oh-ih)/2:color={background},setsar=1,format=yuv420p,settb=AVTB[v{i}]",numeric(start),numeric(end)));
            let audio = c.get("audio").filter(|a| truthy(a));
            let muted = audio.is_none_or(|a| a.get("muted").is_some_and(truthy));
            if !muted && has_audio(i) {
                let gain = audio
                    .and_then(|a| a.get("gainDb"))
                    .filter(|v| !v.is_null())
                    .map(js)
                    .unwrap_or_else(|| "0".into());
                chains.push(format!("[{i}:a:0]asetpts=PTS-STARTPTS,aresample=48000:async=1:first_pts=0,aformat=sample_rates=48000:channel_layouts=stereo,apad,atrim=start={}:end={},asetpts=PTS-STARTPTS,volume={gain}dB,alimiter=limit=0.95:level=false:latency=true,apad,atrim=end_sample={}[a{i}]",fixed6(start/self.fps),fixed6(end/self.fps),numeric(samples)));
            } else {
                chains.push(format!(
                    "anullsrc=r=48000:cl=stereo,atrim=end_sample={},asetpts=PTS-STARTPTS[a{i}]",
                    numeric(samples)
                ));
            }
            concat.push_str(&format!("[v{i}][a{i}]"));
        }
        let clips = self.value["clips"].as_array().unwrap().len();
        chains.push(format!("{concat}concat=n={clips}:v=1:a=1[v][a]"));
        json!({"filtergraph":chains.join(";"),"videoOutputs":(0..clips).map(|i|format!("v{i}")).collect::<Vec<_>>(),"audioOutputs":(0..clips).map(|i|format!("a{i}")).collect::<Vec<_>>(),"outputLabel":{"video":"v","audio":"a"},"totalDurationSeconds":self.total_frames/self.fps})
    }
}
#[derive(Clone, Copy, Debug)]
pub enum Tool {
    Probe,
    Encode,
}
pub trait SequenceTools {
    fn execute(
        &self,
        tool: Tool,
        args: &[OsString],
    ) -> impl Future<Output = Result<Vec<u8>, CommandError>>;
}
pub struct Source {
    pub bytes: Vec<u8>,
    pub mime_type: String,
}
/// Borrow already verified source bytes without duplicating a large asset for
/// every clip that reuses it. This is byte ownership only, not source authority.
pub struct SourceRef<'a> {
    pub bytes: &'a [u8],
    pub mime_type: &'a str,
}
pub struct Rendered {
    pub bytes: Vec<u8>,
    pub width: Value,
    pub height: Value,
    pub duration_seconds: f64,
}
impl Rendered {
    pub fn to_json(&self) -> Value {
        json!({"bytes":self.bytes,"mimeType":"video/mp4","width":self.width,"height":self.height,"durationSeconds":self.duration_seconds})
    }
}
pub struct Renderer<T> {
    tools: T,
    limits: Limits,
    temp_root: Option<PathBuf>,
}
impl<T: SequenceTools> Renderer<T> {
    pub fn new(tools: T, limits: Limits, temp_root: Option<PathBuf>) -> Result<Self, Error> {
        limits.validate()?;
        Ok(Self {
            tools,
            limits,
            temp_root,
        })
    }
    pub async fn render(
        &self,
        composition: &Value,
        sources: Vec<Source>,
        max_output_bytes: u64,
    ) -> Result<Rendered, Error> {
        let sources = sources
            .iter()
            .map(|source| SourceRef {
                bytes: &source.bytes,
                mime_type: &source.mime_type,
            })
            .collect::<Vec<_>>();
        self.render_refs(composition, &sources, max_output_bytes)
            .await
    }
    /// The source buffers remain borrowed until all staging and commands end.
    /// Preserve clip order; repeated clips may share the same buffer.
    pub async fn render_refs(
        &self,
        composition: &Value,
        sources: &[SourceRef<'_>],
        max_output_bytes: u64,
    ) -> Result<Rendered, Error> {
        let c = Composition::capture(composition, &self.limits)?;
        let clips = c.value["clips"].as_array().unwrap();
        if sources.len() != clips.len()
            || sources.is_empty()
            || sources.len() > self.limits.max_clips
        {
            return Err("Every sequence clip requires an owned source".into());
        }
        if max_output_bytes == 0 || max_output_bytes > 9_007_199_254_740_991 {
            return Err("A positive render output limit is required".into());
        }
        let directory = crate::attempt::directory("ubeeq-sequence-", self.temp_root.as_deref())?;
        let mut args = strings(&["-hide_banner", "-loglevel", "error", "-nostdin", "-y"]);
        let mut audio = Vec::new();
        for (i, source) in sources.iter().enumerate() {
            if source.bytes.is_empty()
                || !["video/", "image/"]
                    .iter()
                    .any(|p| source.mime_type.starts_with(p))
            {
                return Err("Sequences require nonempty video or image sources".into());
            }
            let file = directory.path().join(format!("source-{i}"));
            private_write(&file, source.bytes).await?;
            let mut probe = strings(&[
                "-v",
                "error",
                "-protocol_whitelist",
                "file,pipe",
                "-format_whitelist",
                SAFE_FORMATS,
                "-show_entries",
                "stream=codec_type",
                "-of",
                "json",
            ]);
            probe.push(file.clone().into());
            let value: Value =
                serde_json::from_slice(&self.tools.execute(Tool::Probe, &probe).await?)?;
            if !has_stream(&value, "video")? {
                return Err("A sequence source has no video frames".into());
            }
            audio.push(has_stream(&value, "audio")?);
            args.extend(strings(&[
                "-protocol_whitelist",
                "file,pipe",
                "-format_whitelist",
                SAFE_FORMATS,
            ]));
            if source.mime_type.starts_with("image/") {
                args.extend(strings(&[
                    "-loop",
                    "1",
                    "-framerate",
                    &format!(
                        "{}/{}",
                        js(&c.value["output"]["fps"]["num"]),
                        js(&c.value["output"]["fps"]["den"])
                    ),
                    "-t",
                    &numeric(number(&clips[i]["outFrame"]) / c.fps),
                ]));
            }
            args.push("-i".into());
            args.push(file.into());
        }
        let compiled = c.compile(|i| audio[i]);
        let graph = directory.path().join("filtergraph.txt");
        private_write(&graph, compiled["filtergraph"].as_str().unwrap().as_bytes()).await?;
        let output = directory.path().join("render.mp4");
        let graph_index = args.len();
        args.push("-/filter_complex".into());
        args.push(graph.into());
        args.extend(strings(&[
            "-map",
            "[v]",
            "-map",
            "[a]",
            "-c:v",
            "libx264",
            "-preset",
            "veryfast",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-ar",
            "48000",
            "-ac",
            "2",
            "-movflags",
            "+faststart",
            "-fs",
            &numeric(max_output_bytes as f64 + 1.),
            "-f",
            "mp4",
        ]));
        args.push(output.clone().into());
        if let Err(error) = self.tools.execute(Tool::Encode, &args).await {
            if !legacy_rejection(&error.stderr) {
                return Err(error.into());
            }
            match tokio::fs::metadata(&output).await {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                _ => return Err(error.into()),
            }
            args[graph_index] = "-filter_complex_script".into();
            self.tools.execute(Tool::Encode, &args).await?;
        }
        let size = tokio::fs::metadata(&output).await?.len();
        if size == 0 || size > max_output_bytes {
            return Err("Sequence output exceeded its reserved storage limit".into());
        }
        let mut args = strings(&[
            "-v",
            "error",
            "-protocol_whitelist",
            "file,pipe",
            "-show_entries",
            "stream=codec_type,width,height:format=duration",
            "-of",
            "json",
        ]);
        args.push(output.clone().into());
        let value: Value = serde_json::from_slice(&self.tools.execute(Tool::Probe, &args).await?)?;
        let streams = value["streams"]
            .as_array()
            .ok_or("Invalid output streams")?;
        let mut video = None;
        for s in streams {
            if s.is_null() {
                return Err("Invalid output stream".into());
            }
            if s["codec_type"] == "video" {
                video = Some(s);
                break;
            }
        }
        let video = video.ok_or("Missing output video")?;
        let duration = value
            .get("format")
            .and_then(|v| v.get("duration"))
            .map(number)
            .unwrap_or(f64::NAN);
        let dimensions = ["width", "height"].iter().all(|key| {
            video[*key].is_number()
                && c.value["output"][*key].is_number()
                && video[*key].as_f64() == c.value["output"][*key].as_f64()
        });
        if !dimensions
            || !duration.is_finite()
            || (duration - c.total_frames / c.fps).abs() > 0.12f64.max(2. / c.fps)
        {
            return Err("Sequence output dimensions or duration failed verification".into());
        }
        Ok(Rendered {
            bytes: tokio::fs::read(output).await?,
            width: video["width"].clone(),
            height: video["height"].clone(),
            duration_seconds: duration,
        })
    }
}
fn strings(args: &[&str]) -> Vec<OsString> {
    args.iter().map(OsString::from).collect()
}
async fn private_write(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    let mut options = tokio::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options.open(path).await?;
    complete_write(&mut file, bytes).await
}
// Tokio may accept the bytes into its buffer before the blocking write ends.
// The next probe/encoder opens this path independently, so await visibility and
// any deferred I/O error before handing that path to another process.
async fn complete_write(file: &mut tokio::fs::File, bytes: &[u8]) -> Result<(), Error> {
    file.write_all(bytes).await?;
    file.flush().await?;
    Ok(())
}
fn has_stream(value: &Value, kind: &str) -> Result<bool, Error> {
    let streams = value["streams"]
        .as_array()
        .ok_or("Invalid source streams")?;
    for s in streams {
        if s.is_null() {
            return Err("Invalid source stream".into());
        }
        if s["codec_type"] == kind {
            return Ok(true);
        }
    }
    Ok(false)
}
fn legacy_rejection(stderr: &[u8]) -> bool {
    let text = String::from_utf8_lossy(stderr).replace('\r', "");
    let mut clean = String::new();
    let bytes = text.as_bytes();
    let mut n = 0;
    while n < bytes.len() {
        if bytes[n] == 0x1b && bytes.get(n + 1) == Some(&b'[') {
            let mut end = n + 2;
            while bytes
                .get(end)
                .is_some_and(|b| b.is_ascii_digit() || *b == b';')
            {
                end += 1;
            }
            if bytes.get(end) == Some(&b'm') {
                n = end + 1;
                continue;
            }
        }
        let ch = text[n..].chars().next().unwrap();
        clean.push(ch);
        n += ch.len_utf8();
    }
    clean.split(['\n', '\u{2028}', '\u{2029}']).any(|line| {
        line == "Unrecognized option '/filter_complex'"
            || line == "Unrecognized option '/filter_complex'."
    }) && clean.contains("Error splitting the argument list: Option not found")
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{cell::RefCell, os::unix::fs::PermissionsExt, time::Duration};
    struct PendingSource(RefCell<Option<PathBuf>>);
    impl SequenceTools for &PendingSource {
        async fn execute(&self, _: Tool, args: &[OsString]) -> Result<Vec<u8>, CommandError> {
            self.0.replace(Some(PathBuf::from(args.last().unwrap())));
            std::future::pending().await
        }
    }
    #[test]
    fn json_gain_keeps_the_retained_binary64_filtergraph_value() {
        let c:Value=serde_json::from_str(r#"{"output":{"width":64,"height":64,"fps":{"num":24,"den":1},"audioSampleRate":48000},"clips":[{"inFrame":0,"outFrame":24,"audio":{"gainDb":-1.2190687403296039}}]}"#).unwrap();
        let limits = Limits {
            min_width: 2,
            max_width: 256,
            min_height: 2,
            max_height: 256,
            max_clips: 4,
            max_duration_seconds: 5.,
            frame_rates: vec![[24, 1]],
            min_gain_db: -80.,
            max_gain_db: 12.,
        };
        let compiled = Composition::capture(&c, &limits).unwrap().compile(|_| true);
        assert!(
            compiled["filtergraph"]
                .as_str()
                .unwrap()
                .contains("volume=-1.2190687403296039dB")
        );
    }
    #[test]
    fn a_queued_file_write_must_finish_before_its_path_is_exposed() {
        use std::{
            future::Future,
            sync::mpsc,
            task::{Context, Poll, Waker},
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .max_blocking_threads(1)
            .build()
            .unwrap();
        runtime.block_on(async {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("source");
            let mut file = tokio::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
                .await
                .unwrap();
            let (started_tx, started_rx) = mpsc::channel();
            let (release_tx, release_rx) = mpsc::channel();
            // Occupy the only blocking worker after opening. The real file
            // write is queued behind this gate; an accepted buffer is not yet
            // readable by a separately opening probe or encoder.
            let blocker = tokio::task::spawn_blocking(move || {
                started_tx.send(()).unwrap();
                let _ = release_rx.recv();
            });
            started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            let bytes = vec![0x5a; 256 * 1024];
            let mut write = std::pin::pin!(complete_write(&mut file, &bytes));
            let mut context = Context::from_waker(Waker::noop());
            assert!(matches!(write.as_mut().poll(&mut context), Poll::Pending));
            assert!(std::fs::read(&path).unwrap().is_empty());
            release_tx.send(()).unwrap();
            write.await.unwrap();
            blocker.await.unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
        });
    }
    #[tokio::test]
    async fn deferred_file_write_errors_reach_the_renderer_before_any_probe() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("read-only-handle");
        std::fs::write(&path, b"original").unwrap();
        let mut file = tokio::fs::File::from_std(std::fs::File::open(&path).unwrap());
        assert!(complete_write(&mut file, b"replacement").await.is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"original");
    }
    #[tokio::test]
    async fn cancelling_a_sequence_removes_its_owned_private_source_attempt() {
        let root = tempfile::tempdir().unwrap();
        let tools = PendingSource(RefCell::new(None));
        let limits = Limits {
            min_width: 2,
            max_width: 256,
            min_height: 2,
            max_height: 256,
            max_clips: 4,
            max_duration_seconds: 5.,
            frame_rates: vec![[24, 1]],
            min_gain_db: -80.,
            max_gain_db: 12.,
        };
        let renderer = Renderer::new(&tools, limits, Some(root.path().into())).unwrap();
        let c = json!({"output":{"width":64,"height":64,"fps":{"num":24,"den":1},"audioSampleRate":48000},"clips":[{"inFrame":0,"outFrame":24}]});
        let mut render = Box::pin(renderer.render(
            &c,
            vec![Source {
                bytes: vec![1, 2, 3],
                mime_type: "video/mp4".into(),
            }],
            1024,
        ));
        let path=tokio::time::timeout(Duration::from_secs(5),async{loop{tokio::select!{r=&mut render=>panic!("sequence ended before cancellation: {}",r.err().unwrap()),_ = tokio::time::sleep(Duration::from_millis(10))=>{if let Some(path)=tools.0.borrow().clone(){break path;}}}}}).await.unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), vec![1, 2, 3]);
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            std::fs::metadata(path.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        drop(render);
        assert!(!path.exists());
        assert!(std::fs::read_dir(root.path()).unwrap().next().is_none());
    }
}
