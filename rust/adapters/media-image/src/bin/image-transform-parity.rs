//! Local owned-byte comparison driver, never an application/authority factory.
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    io::{self, Read},
    path::Path,
};
use ubeeq_media_image::{
    render::Error,
    vips::{
        ReviewedBuild, Vips,
        transforms::{
            Adjustments, GraphicWatermark, Input, Limits, Position, Processor, TextWatermark,
            text_svg,
        },
    },
};

fn bytes(value: &Value) -> Result<Vec<u8>, Error> {
    value
        .as_array()
        .ok_or("Expected fixture bytes")?
        .iter()
        .map(|n| {
            n.as_u64()
                .filter(|n| *n <= 255)
                .map(|n| n as u8)
                .ok_or_else(|| "Invalid fixture byte".into())
        })
        .collect()
}
fn position(value: &Value) -> Result<Position, Error> {
    Ok(match value.as_str() {
        None | Some("bottom-right") => Position::BottomRight,
        Some("bottom-left") => Position::BottomLeft,
        Some("top-right") => Position::TopRight,
        Some("top-left") => Position::TopLeft,
        Some("center") => Position::Center,
        Some("tiled") => Position::Tiled,
        _ => return Err("Invalid fixture position".into()),
    })
}
fn setting(value: &Value, key: &str) -> Result<Option<f64>, Error> {
    value
        .get(key)
        .map(|n| n.as_f64().ok_or_else(|| "Invalid fixture number".into()))
        .transpose()
}
fn text(value: &Value) -> Result<TextWatermark, Error> {
    Ok(TextWatermark {
        text: value["text"]
            .as_str()
            .ok_or("Expected fixture text")?
            .into(),
        opacity: setting(value, "opacity")?,
        position: position(&value["position"])?,
    })
}
fn main() -> Result<(), Error> {
    let mut input = String::new();
    io::stdin()
        .take(64 * 1024 * 1024)
        .read_to_string(&mut input)?;
    let input: Value = serde_json::from_str(&input)?;
    let path = Path::new(
        input["library"]
            .as_str()
            .ok_or("Expected reviewed library")?,
    );
    if !path.is_absolute() {
        return Err("An absolute reviewed library path is required".into());
    }
    let digest = input["sha256"].as_str().ok_or("Expected library digest")?;
    if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Invalid library digest".into());
    }
    let mut sha256 = [0; 32];
    for (i, n) in sha256.iter_mut().enumerate() {
        *n = u8::from_str_radix(&digest[i * 2..i * 2 + 2], 16)?;
    }
    let mut rsvg = [0; 3];
    for (i, n) in rsvg.iter_mut().enumerate() {
        *n = input["rsvgVersion"][i]
            .as_u64()
            .ok_or("Expected SVG version")?
            .try_into()?;
    }
    let vips = unsafe {
        Vips::load(
            path,
            ReviewedBuild {
                vips_version: input["vipsVersion"]
                    .as_str()
                    .ok_or("Expected image version")?
                    .into(),
                rsvg_version: rsvg,
                sha256,
            },
        )
    }?;
    let mut results = Vec::new();
    let directory = input
        .get("outputDirectory")
        .map(|v| v.as_str().ok_or("Expected fixture output directory"))
        .transpose()?;
    if let Some(directory) = directory {
        let directory = Path::new(directory);
        if !directory.is_absolute() || !directory.is_dir() {
            return Err("An existing absolute fixture directory is required".into());
        }
    }
    for (index, c) in input["cases"]
        .as_array()
        .ok_or("Expected transform fixtures")?
        .iter()
        .enumerate()
    {
        let result = (|| -> Result<Value, Error> {
            if c["mode"] == "svg" {
                let output = text_svg(
                    c["width"].as_u64().ok_or("Expected width")?.try_into()?,
                    c["height"].as_u64().ok_or("Expected height")?.try_into()?,
                    &text(&c["textWatermark"])?,
                )?;
                return Ok(json!({"ok":true,"svg":String::from_utf8(output)?}));
            }
            let p = Processor::new(
                vips.clone(),
                Limits {
                    max_pixels: c["maxPixels"].as_u64().unwrap_or(60_000_000),
                    max_source_bytes: c["maxSourceBytes"]
                        .as_u64()
                        .unwrap_or(50 * 1024 * 1024)
                        .try_into()?,
                    max_output_bytes: c["maxOutputBytes"]
                        .as_u64()
                        .unwrap_or(50 * 1024 * 1024)
                        .try_into()?,
                },
            )?;
            let spec = &c["graphicWatermark"];
            let graphic = if spec.is_null() {
                None
            } else {
                Some(GraphicWatermark {
                    bytes: bytes(&c["watermarkBytes"])?,
                    scale: setting(spec, "scale")?,
                    margin_percent: setting(spec, "marginPercent")?,
                    opacity: setting(spec, "opacity")?,
                    position: position(&spec["position"])?,
                })
            };
            let a = &c["adjustments"];
            let output = p.process(Input {
                source: bytes(&c["sourceBytes"])?,
                adjustments: Adjustments {
                    brightness: setting(a, "brightness")?.unwrap_or(0.),
                    contrast: setting(a, "contrast")?.unwrap_or(0.),
                    auto_luminance: a["autoLuminance"] == true,
                },
                graphic,
                text: if c["textWatermark"].is_null() {
                    None
                } else {
                    Some(text(&c["textWatermark"])?)
                },
            })?;
            if let Some(directory) = directory {
                use std::io::Write;
                let path = Path::new(directory).join(format!("{index}.png"));
                let mut file = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&path)?;
                file.write_all(&output)?;
                Ok(
                    json!({"ok":true,"path":path,"byteLength":output.len(),"sha256":Sha256::digest(&output).iter().map(|n|format!("{n:02x}")).collect::<String>(),"mimeType":"image/png"}),
                )
            } else {
                Ok(json!({"ok":true,"bytes":output,"mimeType":"image/png"}))
            }
        })();
        results.push(result.unwrap_or_else(|e| json!({"ok":false,"error":e.to_string()})));
    }
    println!("{}", serde_json::to_string(&results)?);
    Ok(())
}
