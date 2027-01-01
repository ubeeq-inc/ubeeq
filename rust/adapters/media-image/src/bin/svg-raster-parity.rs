//! Local owned-byte comparison driver, never an application/authority factory.
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    io::{self, Read},
    path::Path,
};
use ubeeq_media_image::{
    render::Error,
    vips::{ReviewedBuild, Vips},
};

fn checksum(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>()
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
    assert_eq!(vips.library_sha256(), sha256);
    let mut results = Vec::new();
    for c in input["cases"].as_array().ok_or("Expected SVG fixtures")? {
        let result = (|| -> Result<Value, Error> {
            let limits = ubeeq_media_image::vips::raster::Limits {
                max_source_bytes: c["maxSourceBytes"].as_u64().unwrap_or(50 * 1024 * 1024) as usize,
                max_input_pixels: c["maxInputPixels"].as_u64().unwrap_or(40_000_000),
                max_output_pixels: c["maxOutputPixels"].as_u64().unwrap_or(40_000_000),
                max_output_bytes: c["maxOutputBytes"].as_u64().unwrap_or(50 * 1024 * 1024) as usize,
            };
            if let Some(spec) = c.get("publishing") {
                use ubeeq_media_image::vips::{
                    publishing::{Requirements, fit},
                    raster::Format,
                };
                let required = match spec["format"].as_str() {
                    Some("jpeg") => Some(Format::Jpeg),
                    Some("png") => Some(Format::Png),
                    Some("webp") => Some(Format::Webp),
                    None => None,
                    _ => return Err("Unknown format".into()),
                };
                let r = Requirements {
                    max_width: serde_json::from_value(spec["maxWidth"].clone())?,
                    max_height: serde_json::from_value(spec["maxHeight"].clone())?,
                    exact: serde_json::from_value(spec["exact"].clone())?,
                    format: required,
                };
                let fitted = fit(
                    &vips,
                    serde_json::from_value(c["bytes"].clone())?,
                    r,
                    limits,
                    c["maxPages"].as_u64().unwrap_or(100).try_into()?,
                )?;
                let o = fitted.image;
                let sha = checksum(&o.bytes);
                return Ok(
                    json!({"id":c["id"],"ok":true,"changed":fitted.changed,"width":o.width,"height":o.height,"mimeType":o.mime_type,"sha256":sha,"size":o.bytes.len()}),
                );
            }
            if let Some(max) = c.get("maxPages") {
                use ubeeq_media_image::vips::rendition::verify_pages;
                let bytes = serde_json::from_value::<Vec<u8>>(c["bytes"].clone())?.into();
                let info = verify_pages(
                    &vips,
                    bytes,
                    limits,
                    max.as_u64().ok_or("Expected a page limit")?.try_into()?,
                )?;
                return Ok(
                    json!({"id":c["id"],"ok":true,"width":info.width,"height":info.height,"pages":info.pages,"pixels":info.pixels()?}),
                );
            }
            let output = if let Some(spec) = c.get("rawCrop") {
                use ubeeq_media_image::{
                    crops::{Crop, ImageSize},
                    vips::crop::Source,
                };
                let [x, y, width, height]: [u32; 4] = serde_json::from_value(spec["crop"].clone())?;
                let target = ImageSize {
                    width: serde_json::from_value(spec["width"].clone())?,
                    height: serde_json::from_value(spec["height"].clone())?,
                };
                let source = Source::new(
                    &vips,
                    serde_json::from_value::<Vec<u8>>(c["bytes"].clone())?.into(),
                    limits,
                    serde_json::from_value(spec["maxPages"].clone())?,
                )?;
                let info = source.header();
                let [w, h]: [u32; 2] = serde_json::from_value(spec["rawSize"].clone())?;
                if (w, h) != (info.width, info.height) {
                    return Err("Unexpected raw dimensions".into());
                }
                let crop = Crop {
                    x,
                    y,
                    width,
                    height,
                };
                let quality = serde_json::from_value(spec["quality"].clone())?;
                let render = || match (spec["png"] == true, spec.get("padding")) {
                    (true, Some(rgb)) => {
                        source.contain_png(target, serde_json::from_value(rgb.clone())?)
                    }
                    (true, None) => source.cover_png(crop, target),
                    (false, Some(rgb)) => {
                        source.contain_jpeg(target, serde_json::from_value(rgb.clone())?, quality)
                    }
                    (false, None) => source.cover_jpeg(crop, target, quality),
                };
                let output = render()?;
                if spec["repeat"] == true && render()?.bytes != output.bytes {
                    return Err("Repeated crop result changed".into());
                }
                output
            } else if let Some(spec) = c.get("preview") {
                use ubeeq_media_image::vips::preview::{Options, Overlay, render};
                let generate = |_: u32, _: u32| -> Result<Vec<u8>, Error> {
                    Ok(serde_json::from_value(c["overlay"].clone())?)
                };
                render(
                    &vips,
                    serde_json::from_value(c["bytes"].clone())?,
                    Options {
                        max_width: serde_json::from_value(spec["maxWidth"].clone())?,
                        max_height: serde_json::from_value(spec["maxHeight"].clone())?,
                        blur: serde_json::from_value(spec["blur"].clone())?,
                    },
                    limits,
                    c.get("overlay").map(|_| &generate as &Overlay<'_>),
                )?
            } else if c["fit"] == "exact" {
                use ubeeq_media_image::vips::rendition::{self, Encoding, Options};
                let source: std::sync::Arc<[u8]> =
                    serde_json::from_value::<Vec<u8>>(c["bytes"].clone())?.into();
                let encoding = match c["format"].as_str() {
                    Some("webp") => Encoding::Webp {
                        quality: c["quality"].as_u64().unwrap_or(85).try_into()?,
                    },
                    Some("png") => Encoding::Png {
                        compression: c["compressionLevel"].as_u64().unwrap_or(9).try_into()?,
                    },
                    _ => return Err("Expected explicit encoding".into()),
                };
                let overlay = c
                    .get("overlay")
                    .map(|v| serde_json::from_value::<Vec<u8>>(v.clone()))
                    .transpose()?
                    .map(Into::into);
                let options = Options {
                    width: c["width"].as_u64().ok_or("Expected width")?.try_into()?,
                    height: c["height"].as_u64().ok_or("Expected height")?.try_into()?,
                    encoding,
                };
                rendition::verify_still(&vips, source.clone(), limits)?;
                rendition::render(&vips, source, overlay, options, limits)?
            } else if c.get("bytes").is_some()
                && (c["format"] == "webp" || c["format"] == "jpeg-preview")
            {
                use ubeeq_media_image::vips::preparation::{prepare_jpeg_preview, prepare_webp};
                let prepare = if c["format"] == "webp" {
                    prepare_webp
                } else {
                    prepare_jpeg_preview
                };
                prepare(
                    &vips,
                    serde_json::from_value(c["bytes"].clone())?,
                    c["width"].as_u64().ok_or("Expected width")?.try_into()?,
                    c["height"].as_u64().ok_or("Expected height")?.try_into()?,
                    c["quality"]
                        .as_u64()
                        .ok_or("Expected quality")?
                        .try_into()?,
                    limits,
                )?
            } else if let Some(source) = c.get("bytes") {
                use ubeeq_media_image::vips::preparation::{Encoding, Fit, Options, prepare};
                prepare(
                    &vips,
                    serde_json::from_value(source.clone())?,
                    Options {
                        width: c["width"].as_u64().ok_or("Expected width")?.try_into()?,
                        height: c["height"].as_u64().ok_or("Expected height")?.try_into()?,
                        jpeg_quality: c["quality"]
                            .as_u64()
                            .ok_or("Expected quality")?
                            .try_into()?,
                        fit: match c["fit"].as_str() {
                            Some("cover") => Fit::Cover,
                            Some("inside") => Fit::Inside,
                            _ => return Err("Expected resize mode".into()),
                        },
                        encoding: match c.get("background") {
                            Some(rgb) => Encoding::Jpeg {
                                background: serde_json::from_value(rgb.clone())?,
                            },
                            None => Encoding::PreserveAlpha,
                        },
                        subsample: c["subsample"]
                            .as_bool()
                            .ok_or("Expected subsampling setting")?,
                    },
                    limits,
                )?
            } else {
                let processor =
                    ubeeq_media_image::vips::raster::Processor::new(vips.clone(), limits)?;
                let format = match c["format"].as_str() {
                    Some("png") => ubeeq_media_image::vips::raster::Format::Png,
                    Some("jpeg") => ubeeq_media_image::vips::raster::Format::Jpeg,
                    Some("webp") => ubeeq_media_image::vips::raster::Format::Webp,
                    _ => return Err("Expected raster format".into()),
                };
                let bytes = c["svg"].as_str().ok_or("Expected SVG")?.as_bytes().to_vec();
                let options = ubeeq_media_image::vips::raster::Options {
                    width: c["width"].as_u64().ok_or("Expected width")?.try_into()?,
                    height: c["height"].as_u64().ok_or("Expected height")?.try_into()?,
                    density: c["density"].as_f64().unwrap_or(72.),
                    format,
                    quality: c["quality"].as_u64().unwrap_or(90).try_into()?,
                };
                if let Some(level) = c.get("compressionLevel") {
                    processor.process_png(
                        bytes,
                        options,
                        level
                            .as_u64()
                            .ok_or("Expected compression level")?
                            .try_into()?,
                    )?
                } else {
                    processor.process(bytes, options)?
                }
            };
            let decoded = image::load_from_memory(&output.bytes)?;
            if (decoded.width(), decoded.height()) != (output.width, output.height) {
                return Err("Independent raster decode disagrees".into());
            }
            let sha = checksum(&output.bytes);
            Ok(
                json!({"id":c["id"],"ok":true,"bytes":output.bytes,"sha256":sha,"width":output.width,"height":output.height,"mimeType":output.mime_type}),
            )
        })();
        results.push(match result {
            Ok(v) => v,
            Err(e) => {
                let mut error = json!({"id":c["id"],"ok":false,"error":e.to_string()});
                if let Some(reason) =
                    e.downcast_ref::<ubeeq_media_image::vips::publishing::FitRejection>()
                {
                    error["fitRejection"] = json!(format!("{reason:?}"));
                }
                error
            }
        });
    }
    println!("{}", serde_json::to_string(&results)?);
    Ok(())
}
