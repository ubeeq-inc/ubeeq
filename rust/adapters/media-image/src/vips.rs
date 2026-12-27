// SPDX-License-Identifier: Apache-2.0
// Compatibility behavior derived from Sharp, copyright 2013 Lovell Fuller
// and others. See LICENSE.Sharp and NOTICE.Sharp.
//! Native libvips compatibility for the published rendition-set contract.
//! C calls are isolated in `native`; processing owns its input and policy values.
use crate::{
    render::Error,
    renditions::{Rendition, RenditionSet},
};
use serde_json::{Value, json};
use std::sync::Arc;
pub mod crop;
mod native;
pub mod preparation;
pub mod preview;
pub mod publishing;
pub mod raster;
pub mod rendition;
pub mod transforms;
use native::Preload;
pub use native::{ReviewedBuild, Vips};
const RECIPES: [(&str, u32, bool); 7] = [
    ("w320", 320, false),
    ("w640", 640, false),
    ("w1280", 1280, false),
    ("w1920", 1920, false),
    ("square256", 256, true),
    ("square512", 512, true),
    ("square1024", 1024, true),
];
fn safe_integer(v: &Value) -> Option<u64> {
    v.as_f64()
        .filter(|n| n.is_finite() && n.fract() == 0. && *n >= 1. && *n <= 9_007_199_254_740_991.)
        .map(|v| v as u64)
}
fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::String(s) => !s.is_empty(),
        Value::Number(n) => n.as_f64().is_some_and(|v| v != 0.),
        _ => true,
    }
}
#[derive(Clone)]
pub struct Processor {
    vips: Vips,
    selected: Option<Vec<String>>,
    oriented: bool,
    max_pixels: u64,
    max_source: usize,
    max_output: usize,
    default_crop: Option<Value>,
}
pub struct Input {
    pub asset_id: String,
    pub source_version: String,
    pub content_type: String,
    pub bytes: Vec<u8>,
    pub square_crop: Option<Value>,
}
impl Processor {
    pub fn new(vips: Vips, options: Value) -> Result<Self, Error> {
        if options.is_null() {
            return Err("Image options must not be null".into());
        }
        let oriented = match options.get("coordinateSpace") {
            None => false,
            Some(v) if v == "raw" => false,
            Some(v) if v == "oriented" => true,
            _ => return Err("Invalid image coordinate space".into()),
        };
        let selected = options
            .get("renditionNames")
            .map(|v| -> Result<Vec<String>, Error> {
                let a = v.as_array().ok_or("Invalid image rendition selection")?;
                let mut names = Vec::new();
                for v in a {
                    let name = v.as_str().ok_or("Invalid image rendition selection")?;
                    if !RECIPES.iter().any(|r| r.0 == name) || names.iter().any(|v| v == name) {
                        return Err("Invalid image rendition selection".into());
                    }
                    names.push(name.into());
                }
                if names.is_empty() {
                    return Err("Invalid image rendition selection".into());
                }
                Ok(names)
            })
            .transpose()?;
        let budget = |key, default| {
            options
                .get(key)
                .map(|v| safe_integer(v).ok_or("Image rendition budgets must be positive integers"))
                .unwrap_or(Ok(default))
        };
        let default_crop = options.get("squareCrop").cloned();
        if let Some(v) = &default_crop
            && truthy(v)
        {
            let values = match v {
                Value::Object(o) => o.values().collect::<Vec<_>>(),
                Value::Array(a) => a.iter().collect(),
                Value::String(s) if !s.is_empty() => return Err("Invalid square crop".into()),
                _ => Vec::new(),
            };
            if !values
                .iter()
                .all(|v| v.as_f64().is_some_and(f64::is_finite))
            {
                return Err("Invalid square crop".into());
            }
        }
        Ok(Self {
            vips,
            selected,
            oriented,
            max_pixels: budget("maxInputPixels", 40_000_000)?,
            max_source: budget("maxSourceBytes", 50 * 1024 * 1024)? as usize,
            max_output: budget("maxOutputBytes", 50 * 1024 * 1024)? as usize,
            default_crop,
        })
    }
    pub fn process(&self, input: Input) -> Result<RenditionSet, Error> {
        // Node snapshots an explicitly supplied request crop with object spread.
        // Null/scalars/arrays therefore become objects without x/y/size and fail.
        if input.square_crop.as_ref().is_some_and(|v| !v.is_object()) {
            return Err("Invalid square crop".into());
        }
        let crop = input.square_crop.as_ref().or(self.default_crop.as_ref());
        if let Some(crop) = crop
            && truthy(crop)
            && !["x", "y", "size"]
                .iter()
                .all(|k| crop[*k].as_f64().is_some_and(f64::is_finite))
        {
            return Err("Invalid square crop".into());
        }
        if input.asset_id.is_empty()
            || input.source_version.is_empty()
            || !input.content_type.starts_with("image/")
        {
            return Err(
                "Image processing requires asset identity, image type and source version".into(),
            );
        }
        if input.bytes.is_empty() || input.bytes.len() > self.max_source {
            return Err("Image source exceeds byte budget".into());
        }
        let source: Arc<[u8]> = input.bytes.into();
        let decoded = self.vips.loader(&source)?;
        let metadata_image = self.vips.open(source.clone(), 2, Preload::None)?;
        let (raw_w, raw_h) = metadata_image.dimensions()?;
        if u64::from(raw_w) * u64::from(raw_h) > self.max_pixels {
            return Err("Input image exceeds pixel limit".into());
        }
        let orientation = metadata_image.orientation()?;
        if self.oriented && !(1..=8).contains(&orientation) {
            return Err("Invalid image orientation".into());
        }
        let (width, height) = if self.oriented && orientation >= 5 {
            (raw_h, raw_w)
        } else {
            (raw_w, raw_h)
        };
        let side = width.min(height);
        let (x, y, side) = if let Some(c) = crop.filter(|v| truthy(v)) {
            let side = c["size"].as_f64().unwrap().floor().clamp(1., side as f64) as u32;
            let x = c["x"]
                .as_f64()
                .unwrap()
                .floor()
                .clamp(0., (width - side) as f64) as u32;
            let y = c["y"]
                .as_f64()
                .unwrap()
                .floor()
                .clamp(0., (height - side) as f64) as u32;
            (x, y, side)
        } else {
            ((width - side) / 2, (height - side) / 2, side)
        };
        let mut renditions = Vec::new();
        let mut used = 0;
        for (name, size, square) in RECIPES {
            if self
                .selected
                .as_ref()
                .is_some_and(|names| !names.iter().any(|v| v == name))
            {
                continue;
            }
            let mut shrink = if square {
                side as f64 / size as f64
            } else {
                (raw_w.max(raw_h) as f64 / size as f64).max(1.)
            };
            shrink = shrink.min(raw_w.min(raw_h) as f64);
            let preload = if !square && !self.oriented {
                if decoded == "jpeg" {
                    let mut factor = if shrink >= 8. {
                        8
                    } else if shrink >= 4. {
                        4
                    } else if shrink >= 2. {
                        2
                    } else {
                        1
                    };
                    if factor > 1 && shrink as i32 == factor {
                        factor /= 2;
                    }
                    if factor > 1 {
                        Preload::Jpeg(factor)
                    } else {
                        Preload::None
                    }
                } else if (decoded == "webp" && shrink > 1.) || decoded == "svg" || decoded == "pdf"
                {
                    Preload::Scale(1. / shrink)
                } else {
                    Preload::None
                }
            } else {
                Preload::None
            };
            let mut image = self.vips.open(source.clone(), 3, preload)?;
            if self.oriented {
                image = image.oriented()?;
            }
            if square {
                image = image.extract(x, y, side, side)?;
            }
            let (w, h) = image.dimensions()?;
            shrink = if square {
                w.min(h) as f64 / size as f64
            } else {
                (w.max(h) as f64 / size as f64).max(1.)
            };
            let hshrink = shrink.min(w as f64);
            let vshrink = shrink.min(h as f64);
            if decoded == "svg" && (w > 32767 || h > 32767) {
                return Err("Input SVG image exceeds dimension limits".into());
            }
            image = image
                .prepare_colour()?
                .resample(hshrink, vshrink)?
                .output_srgb()?;
            let bytes = image.jpeg(82, self.max_output - used)?;
            used += bytes.len();
            let label = if name == "w320" { "preview" } else { name };
            renditions.push(Rendition{lineage:json!({"id":format!("{label}:{}:{}",input.asset_id,input.source_version),"sourceVersionId":input.source_version,"contentType":"image/jpeg","role":"preview","byteLength":bytes.len()}),bytes});
        }
        let mut metadata = json!({"contentType":input.content_type,"byteLength":source.len(),"width":width,"height":height,"decodedFormat":decoded,"aspectRatio":aspect(width,height),"squareCropX":x,"squareCropY":y,"squareCropSize":side});
        if self.oriented {
            metadata["coordinateSpace"] = json!("oriented");
            metadata["rawSourceWidth"] = json!(raw_w);
            metadata["rawSourceHeight"] = json!(raw_h);
            metadata["sourceOrientation"] = json!(orientation);
        }
        Ok(RenditionSet {
            metadata,
            renditions,
        })
    }
}
fn aspect(width: u32, height: u32) -> f64 {
    // Round the exact binary64 ratio to five decimal places, ties toward +inf,
    // matching Number((width/height).toFixed(5)) without double rounding.
    let ratio = width as f64 / height as f64;
    let bits = ratio.to_bits();
    let exponent = ((bits >> 52) & 0x7ff) as i32 - 1023 - 52;
    let scaled = u128::from((bits & ((1 << 52) - 1)) | (1 << 52)) * 100_000;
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
    rounded as f64 / 100_000.
}
