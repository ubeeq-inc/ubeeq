//! Explicit local native-library qualification driver. No environment, provider
//! connection, shell renderer or personal credential is accessed here.
use serde_json::{Value, json};
use std::{
    io::{self, Read},
    path::Path,
};
use ubeeq_media_image::{
    render::Error,
    vips::{Input, Processor, ReviewedBuild, Vips},
};
fn main() -> Result<(), Error> {
    let mut text = String::new();
    io::stdin().read_to_string(&mut text)?;
    let input: Value = serde_json::from_str(&text)?;
    // The orchestrator supplies the same deployment-qualified library used by the
    // Node oracle. This CLI never accepts a remote library or downloads one.
    let vips = unsafe {
        Vips::load(
            Path::new(input["library"].as_str().unwrap()),
            ReviewedBuild {
                vips_version: input["version"]
                    .as_str()
                    .ok_or("Missing vips version")?
                    .into(),
                rsvg_version: serde_json::from_value(input["rsvgVersion"].clone())?,
                sha256: serde_json::from_value(input["sha256"].clone())?,
            },
        )?
    };
    let cases = input["cases"].as_array().ok_or("Missing cases")?;
    let run = |c: &Value| -> Value {
        let result = (|| {
            let p = Processor::new(vips.clone(), c["options"].clone())?;
            let i = &c["input"];
            p.process(Input {
                asset_id: i["assetId"].as_str().unwrap_or("").into(),
                source_version: i["sourceVersionId"].as_str().unwrap_or("").into(),
                content_type: i["contentType"].as_str().unwrap_or("").into(),
                bytes: serde_json::from_value(i["bytes"].clone())?,
                square_crop: i.get("squareCrop").cloned(),
            })
        })();
        match result {
            Ok(v) => {
                // Decode every emitted JPEG through the independent Rust decoder,
                // not the native codec which produced it. A malformed result is
                // a qualification failure, never an expected input rejection.
                for rendition in &v.renditions {
                    let decoded = image::load_from_memory_with_format(
                        &rendition.bytes,
                        image::ImageFormat::Jpeg,
                    )
                    .expect("independent full JPEG decode");
                    assert!(decoded.width() > 0 && decoded.height() > 0);
                }
                let units = v.renditions.len();
                let renditions = v
                    .renditions
                    .into_iter()
                    .map(|r| {
                        let mut row = r.lineage;
                        row["body"] = json!(r.bytes);
                        row
                    })
                    .collect::<Vec<_>>();
                json!({"ok":true,"result":{"metadata":v.metadata,"renditions":renditions,"measuredUnits":units}})
            }
            Err(error) => json!({"ok":false,"diagnostic":error.to_string()}),
        }
    };
    // Concurrent independent operations exercise native caches/source ownership
    // across threads. Bounded workers avoid spawning one OS thread per image.
    let results = if input["parallel"].as_bool().unwrap_or(false) {
        let workers = 4;
        std::thread::scope(|scope| {
            let handles = (0..workers)
                .map(|offset| {
                    let run = &run;
                    scope.spawn(move || {
                        cases
                            .iter()
                            .enumerate()
                            .filter(|(i, _)| i % workers == offset)
                            .map(|(i, c)| (i, run(c)))
                            .collect::<Vec<_>>()
                    })
                })
                .collect::<Vec<_>>();
            let mut all = handles
                .into_iter()
                .flat_map(|h| h.join().expect("native image worker"))
                .collect::<Vec<_>>();
            all.sort_by_key(|(i, _)| *i);
            all.into_iter().map(|(_, v)| v).collect::<Vec<_>>()
        })
    } else {
        cases.iter().map(run).collect()
    };
    println!("{}", serde_json::to_string(&results)?);
    Ok(())
}
