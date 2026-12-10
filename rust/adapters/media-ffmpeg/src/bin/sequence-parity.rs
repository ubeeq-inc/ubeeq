//! Offline mechanism driver. Limits, owned bytes and scripted process outcomes
//! come from the test orchestrator; no product repository or credentials loaded.
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    ffi::OsString,
    io::{self, Read},
    path::PathBuf,
};
use ubeeq_media_ffmpeg::{
    Error,
    sequence::{
        CommandError, Composition, Limits, NativeSequenceTools, Renderer, SequenceTools, Source,
        Tool,
    },
};
#[derive(Default)]
struct ScriptTools {
    steps: RefCell<Vec<Value>>,
    calls: RefCell<Vec<Value>>,
}
impl SequenceTools for &ScriptTools {
    async fn execute(&self, tool: Tool, args: &[OsString]) -> Result<Vec<u8>, CommandError> {
        let args = args
            .iter()
            .map(|s| s.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        let last = std::path::Path::new(args.last().unwrap());
        let dir = last.parent().unwrap();
        let mut row = json!({"tool":match tool{Tool::Probe=>"probe",Tool::Encode=>"encode"},"args":args.iter().map(|s|s.replace(&dir.to_string_lossy().to_string(),"[attempt]")).collect::<Vec<_>>()});
        let step = {
            let mut steps = self.steps.borrow_mut();
            if steps.is_empty() {
                json!({"error":"No scripted step"})
            } else {
                steps.remove(0)
            }
        };
        if matches!(tool, Tool::Encode) {
            if let Ok(graph) = tokio::fs::read_to_string(dir.join("filtergraph.txt")).await {
                row["graph"] = json!(graph);
            }
            if step["outputKind"] == "directory" {
                tokio::fs::create_dir(last).await.unwrap();
            }
            if let Some(bytes) = step.get("bytes") {
                let bytes: Vec<u8> = serde_json::from_value(bytes.clone()).unwrap();
                tokio::fs::write(last, bytes).await.unwrap();
            }
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            row["directoryMode"] =
                json!(std::fs::metadata(dir).unwrap().permissions().mode() & 0o777);
            if matches!(tool, Tool::Probe) && last.file_name().unwrap() != "render.mp4" {
                row["sourceBytes"] = json!(std::fs::read(last).unwrap());
                row["sourceMode"] =
                    json!(std::fs::metadata(last).unwrap().permissions().mode() & 0o777);
            }
            if matches!(tool, Tool::Encode) {
                row["graphMode"] = json!(
                    std::fs::metadata(dir.join("filtergraph.txt"))
                        .unwrap()
                        .permissions()
                        .mode()
                        & 0o777
                );
            }
        }
        self.calls.borrow_mut().push(row);
        if let Some(error) = step.get("error") {
            return Err(CommandError {
                message: error.as_str().unwrap().into(),
                stderr: step["stderr"].as_str().unwrap_or("").as_bytes().to_vec(),
            });
        }
        Ok(if let Some(text) = step["stdout"].as_str() {
            text.as_bytes().to_vec()
        } else {
            serde_json::to_vec(&step["stdout"]).unwrap()
        })
    }
}
fn limits(v: &Value) -> Limits {
    Limits {
        min_width: v["minWidth"].as_u64().unwrap() as u32,
        max_width: v["maxWidth"].as_u64().unwrap() as u32,
        min_height: v["minHeight"].as_u64().unwrap() as u32,
        max_height: v["maxHeight"].as_u64().unwrap() as u32,
        max_clips: v["maxClips"].as_u64().unwrap() as usize,
        max_duration_seconds: v["maxDurationSeconds"].as_f64().unwrap(),
        frame_rates: serde_json::from_value(v["frameRates"].clone()).unwrap(),
        min_gain_db: v["minGainDb"].as_f64().unwrap(),
        max_gain_db: v["maxGainDb"].as_f64().unwrap(),
    }
}
async fn render<T: SequenceTools>(
    tools: T,
    c: &Value,
    limits: Limits,
    root: PathBuf,
) -> Result<Value, Error> {
    let sources = c["sources"]
        .as_array()
        .ok_or("Missing sources")?
        .iter()
        .map(|s| {
            Ok(Source {
                bytes: serde_json::from_value(s["bytes"].clone())?,
                mime_type: s["mimeType"].as_str().ok_or("Missing mime")?.into(),
            })
        })
        .collect::<Result<Vec<_>, Error>>()?;
    let max = &c["maxOutputBytes"];
    let max = max
        .as_f64()
        .filter(|v| v.is_finite() && v.fract() == 0. && *v > 0. && *v <= 9_007_199_254_740_991.)
        .ok_or("Invalid output budget")? as u64;
    Ok(Renderer::new(tools, limits, Some(root))?
        .render(&c["composition"], sources, max)
        .await?
        .to_json())
}
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Error> {
    let mut text = String::new();
    io::stdin().read_to_string(&mut text)?;
    let input: Value = serde_json::from_str(&text)?;
    let l = limits(&input["limits"]);
    let mut out = Vec::new();
    for c in input["cases"].as_array().unwrap() {
        if c["operation"] == "compile" {
            let result = Composition::capture(&c["composition"], &l).map(|v| {
                v.compile(|i| {
                    c.get("audio")
                        .map(|a| a[i].as_bool().unwrap_or(false))
                        .unwrap_or(true)
                })
            });
            out.push(match result {
                Ok(v) => json!({"ok":true,"result":v}),
                Err(_) => json!({"ok":false}),
            });
            continue;
        }
        let root = tempfile::tempdir()?;
        if input["native"].as_bool().unwrap_or(false) {
            let t = NativeSequenceTools::new(
                PathBuf::from(input["ffmpeg"].as_str().unwrap()),
                PathBuf::from(input["ffprobe"].as_str().unwrap()),
                input["timeoutMs"].as_u64().unwrap_or(30000),
            )?;
            let result = render(t, c, l.clone(), root.path().into()).await;
            out.push(match result {
                Ok(v) => json!({"ok":true,"result":v}),
                Err(e) => json!({"ok":false,"diagnostic":e.to_string()}),
            });
        } else {
            let t = ScriptTools {
                steps: RefCell::new(c["steps"].as_array().unwrap().clone()),
                calls: RefCell::new(Vec::new()),
            };
            let result = render(&t, c, l.clone(), root.path().into()).await;
            out.push(match result{Ok(v)=>json!({"ok":true,"result":v,"calls":t.calls.take(),"cleaned":std::fs::read_dir(root.path())?.next().is_none()}),Err(_)=>json!({"ok":false,"calls":t.calls.take(),"cleaned":std::fs::read_dir(root.path())?.next().is_none()})});
        }
    }
    println!("{}", serde_json::to_string(&out)?);
    Ok(())
}
