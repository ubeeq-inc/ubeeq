// SPDX-License-Identifier: Apache-2.0
// Sharp compatibility: see LICENSE.Sharp and NOTICE.Sharp.
//! Oriented still-image preparation. Callers choose geometry, encoding and
//! allocation budgets. Only the first frame of an animated input is read.
use super::{
    Vips,
    native::Preload,
    raster::{Format, Limits, Output},
};
use crate::render::Error;
use std::sync::Arc;

#[derive(Clone, Copy)]
pub enum Fit {
    /// Preserve aspect ratio and never enlarge a smaller input.
    Inside,
    /// Fill the target and crop around its centre.
    Cover,
}
#[derive(Clone, Copy)]
pub enum Encoding {
    /// Preserve transparent input as PNG, otherwise use JPEG.
    PreserveAlpha,
    /// Composite transparent pixels before resampling.
    Jpeg { background: [u8; 3] },
}
#[derive(Clone, Copy)]
pub struct Options {
    pub width: u32,
    pub height: u32,
    pub fit: Fit,
    pub encoding: Encoding,
    pub jpeg_quality: u8,
    pub subsample: bool,
}

pub(super) fn checked_ratio(
    target: (u32, u32),
    fit: Fit,
    w: u32,
    h: u32,
    rotated: bool,
    max_pixels: u64,
) -> Result<f64, Error> {
    let (x, y) = if rotated {
        (target.1, target.0)
    } else {
        (target.0, target.1)
    };
    let horizontal = f64::from(w) / f64::from(x);
    let vertical = f64::from(h) / f64::from(y);
    let ratio = match fit {
        Fit::Inside => horizontal.max(vertical).max(1.),
        Fit::Cover => horizontal.min(vertical),
    };
    let scaled = |n: u32| (f64::from(n) / ratio).round().max(1.) as u64;
    let (width, height) = (scaled(w), scaled(h));
    if width.max(height) > i32::MAX as u64 || width * height > max_pixels {
        return Err("Resized image exceeds pixel limit".into());
    }
    Ok(ratio)
}

/// Reject oversized intermediate images before asking the native decoder to
/// enlarge a narrow input for a centre crop.
pub fn prepare(
    vips: &Vips,
    bytes: Vec<u8>,
    options: Options,
    limits: Limits,
) -> Result<Output, Error> {
    prepare_inner(vips, bytes, options, limits, OutputFormat::Automatic)
}

/// Orient a still image, fit within the given bounds without enlarging it,
/// and encode lossy WebP while preserving transparency. Quality is 1 to 100.
pub fn prepare_webp(
    vips: &Vips,
    bytes: Vec<u8>,
    width: u32,
    height: u32,
    quality: u8,
    limits: Limits,
) -> Result<Output, Error> {
    prepare_inner(
        vips,
        bytes,
        Options {
            width,
            height,
            fit: Fit::Inside,
            encoding: Encoding::PreserveAlpha,
            jpeg_quality: quality,
            subsample: false,
        },
        limits,
        OutputFormat::Webp,
    )
}

/// Create a metadata-free progressive JPEG like an auto-oriented inside-fit
/// preview with the optimized MozJPEG settings. Decode the first frame,
/// preserve the source color under alpha until JPEG encoding and never
/// enlarge. The host supplies both the dimensions and the decode budgets.
pub fn prepare_jpeg_preview(
    vips: &Vips,
    bytes: Vec<u8>,
    width: u32,
    height: u32,
    quality: u8,
    limits: Limits,
) -> Result<Output, Error> {
    prepare_inner(
        vips,
        bytes,
        Options {
            width,
            height,
            fit: Fit::Inside,
            encoding: Encoding::PreserveAlpha,
            jpeg_quality: quality,
            subsample: true,
        },
        limits,
        OutputFormat::ProgressiveJpeg,
    )
}

enum OutputFormat {
    Automatic,
    Webp,
    ProgressiveJpeg,
}

fn prepare_inner(
    vips: &Vips,
    bytes: Vec<u8>,
    options: Options,
    limits: Limits,
    output: OutputFormat,
) -> Result<Output, Error> {
    if bytes.is_empty()
        || bytes.len() > limits.max_source_bytes
        || limits.max_output_bytes == 0
        || options.width == 0
        || options.height == 0
        || !(1..=100).contains(&options.jpeg_quality)
    {
        return Err("Invalid image bounds or encoding".into());
    }
    let (image, alpha) = oriented(vips, bytes.into(), options, limits)?;
    let (width, height) = image.dimensions()?;
    if matches!(output, OutputFormat::ProgressiveJpeg) {
        return Ok(Output {
            bytes: image.jpeg(options.jpeg_quality, limits.max_output_bytes)?,
            width,
            height,
            mime_type: "image/jpeg",
        });
    }
    let (format, mime_type) = if matches!(output, OutputFormat::Webp) {
        (Format::Webp, "image/webp")
    } else if alpha && matches!(options.encoding, Encoding::PreserveAlpha) {
        (Format::Png, "image/png")
    } else {
        (Format::Jpeg, "image/jpeg")
    };
    let bytes = image.encode_with_subsampling(
        format,
        options.jpeg_quality,
        limits.max_output_bytes,
        options.subsample,
    )?;
    Ok(Output {
        bytes,
        width,
        height,
        mime_type,
    })
}

pub(super) fn oriented(
    vips: &Vips,
    source: Arc<[u8]>,
    options: Options,
    limits: Limits,
) -> Result<(super::native::Image, bool), Error> {
    let format = vips.loader(&source)?;
    if !matches!(format.as_str(), "jpeg" | "png" | "gif" | "webp" | "heif") {
        return Err("Unsupported still image format".into());
    }
    let metadata = vips.open(source.clone(), 3, Preload::None)?;
    let (w, h) = metadata.dimensions()?;
    if u64::from(w) * u64::from(h) > limits.max_input_pixels {
        return Err("Input image exceeds pixel limit".into());
    }
    let alpha = metadata.has_alpha();
    let rotated = matches!(metadata.orientation()?, 5..=8);
    let ratio = checked_ratio(
        (options.width, options.height),
        options.fit,
        w,
        h,
        rotated,
        limits.max_output_pixels,
    )?;
    let shrink = ratio.min(f64::from(w.min(h)));
    let preload = match format.as_str() {
        "jpeg" if shrink >= 2. => {
            let mut factor = if shrink >= 8. {
                8
            } else if shrink >= 4. {
                4
            } else {
                2
            };
            if shrink as i32 == factor {
                factor /= 2;
            }
            Preload::Jpeg(factor)
        }
        "webp" if shrink > 1. => Preload::Scale(1. / shrink),
        _ => Preload::None,
    };
    let mut image = vips.open(source, 3, preload)?.prepare_colour()?;
    let (w, h) = image.dimensions()?;
    // Decoder shrink can round each dimension independently.
    let ratio = checked_ratio(
        (options.width, options.height),
        options.fit,
        w,
        h,
        rotated,
        limits.max_output_pixels,
    )?;
    if alpha && let Encoding::Jpeg { background } = options.encoding {
        image = image.flatten_rgb(background)?;
    }
    image = image
        .resample(ratio.min(w as f64), ratio.min(h as f64))?
        .oriented()?;
    let (w, h) = image.dimensions()?;
    if u64::from(w) * u64::from(h) > limits.max_output_pixels {
        return Err("Resized image exceeds pixel limit".into());
    }
    if matches!(options.fit, Fit::Cover) {
        if w < options.width || h < options.height {
            return Err("Resized image does not cover target".into());
        }
        image = image.extract(
            (w - options.width).div_ceil(2),
            (h - options.height).div_ceil(2),
            options.width,
            options.height,
        )?;
    }
    let image = image.output_srgb()?;
    Ok((image, alpha))
}
