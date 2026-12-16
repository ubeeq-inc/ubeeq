// SPDX-License-Identifier: Apache-2.0
// Sharp compatibility: see LICENSE.Sharp and NOTICE.Sharp.
//! Exact, oriented still renditions. Callers own layout, overlay design,
//! supported input formats and all storage or policy decisions.
use super::{
    Vips,
    native::Preload,
    raster::{Format, Limits, Output},
};
use crate::render::Error;
use sha2::Digest;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceFormat {
    Jpeg,
    Png,
    Webp,
    Heif,
    Tiff,
    Gif,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub format: SourceFormat,
    /// Encoded dimensions before applying orientation, for one page.
    pub width: u32,
    pub height: u32,
    pub orientation: u8,
    pub pages: u32,
}
impl Header {
    pub fn oriented_size(&self) -> (u32, u32) {
        if matches!(self.orientation, 5..=8) {
            (self.height, self.width)
        } else {
            (self.width, self.height)
        }
    }
    pub fn pixels(&self) -> Result<u64, Error> {
        (u64::from(self.width) * u64::from(self.height))
            .checked_mul(u64::from(self.pages))
            .ok_or_else(|| "Image pixel count overflow".into())
    }
}

#[derive(Debug, Clone, Copy)]
pub enum Encoding {
    Webp {
        quality: u8,
    },
    /// Adaptive filtering and an independent raw-pixel round trip.
    Png {
        compression: u8,
    },
}
#[derive(Debug, Clone, Copy)]
pub struct Options {
    pub width: u32,
    pub height: u32,
    pub encoding: Encoding,
}

/// This reads the container header only. Never infer full decode success from it.
pub fn inspect(vips: &Vips, bytes: Arc<[u8]>, maximum: usize) -> Result<Header, Error> {
    if bytes.is_empty() || bytes.len() > maximum {
        return Err("Invalid source byte count".into());
    }
    let format = match vips.loader(&bytes)?.as_str() {
        "jpeg" => SourceFormat::Jpeg,
        "png" => SourceFormat::Png,
        "gif" => SourceFormat::Gif,
        "webp" => SourceFormat::Webp,
        "heif" => SourceFormat::Heif,
        "tiff" => SourceFormat::Tiff,
        _ => return Err("Unsupported rendition format".into()),
    };
    let header = vips.open(bytes, 3, Preload::None)?;
    let (width, height) = header.dimensions()?;
    let orientation = header.orientation()?;
    if !(1..=8).contains(&orientation) {
        return Err("Invalid source orientation".into());
    }
    Ok(Header {
        format,
        width,
        height,
        orientation: orientation as u8,
        pages: header.pages()?,
    })
}

pub(super) fn decoder_shrink(format: SourceFormat, shrink: f64) -> Preload {
    if shrink > 1.0 {
        match format {
            SourceFormat::Jpeg if shrink >= 2.0 => {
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
            SourceFormat::Webp => Preload::Scale(1. / shrink),
            _ => Preload::None,
        }
    } else {
        Preload::None
    }
}

fn raw_limit(pixels: u64) -> Result<usize, Error> {
    pixels
        .checked_mul(4)
        .and_then(|n| usize::try_from(n).ok())
        .ok_or_else(|| "Raster byte budget overflow".into())
}

/// Fully decode a single frame with the reviewed loader, independent of
/// any later decoder shrink. Truncated sources cannot pass on metadata.
pub fn verify_still(vips: &Vips, bytes: Arc<[u8]>, limits: Limits) -> Result<Header, Error> {
    verify_pages(vips, bytes, limits, 1)
}

/// Verify the full image including every animation frame. The input pixel
/// limit applies to all pages together. Metadata reports the per-page size.
/// Animation is never accepted by the still rendition encoder.
pub fn verify_pages(
    vips: &Vips,
    bytes: Arc<[u8]>,
    limits: Limits,
    max_pages: u32,
) -> Result<Header, Error> {
    let info = inspect(vips, bytes.clone(), limits.max_source_bytes)?;
    let total = info.pixels()?;
    if info.pages > max_pages || total > limits.max_input_pixels {
        return Err("Image exceeds decoder budget".into());
    }
    let height = info
        .height
        .checked_mul(info.pages)
        .filter(|n| *n <= i32::MAX as u32)
        .ok_or("Image height exceeds decoder bounds")?;
    let preload = if info.pages == 1 {
        Preload::None
    } else if matches!(
        info.format,
        SourceFormat::Webp | SourceFormat::Gif | SourceFormat::Heif
    ) {
        Preload::Pages(info.pages.try_into()?)
    } else {
        return Err("Unsupported multi-page input".into());
    };
    let image = vips.open(bytes, 3, preload)?;
    if image.dimensions()? != (info.width, height) || image.pages()? != info.pages {
        return Err("Decoder did not return every frame".into());
    }
    image
        .prepare_colour()?
        .output_srgb()?
        .pixels(raw_limit(total)?)?;
    Ok(info)
}

/// Apply the requested exact dimensions after accounting for EXIF orientation.
/// Optional overlay bytes must be one same-size PNG supplied by the caller.
/// No enlargement, file names, SVG interpretation or remote reads.
pub fn render(
    vips: &Vips,
    source: Arc<[u8]>,
    overlay: Option<Arc<[u8]>>,
    options: Options,
    limits: Limits,
) -> Result<Output, Error> {
    let Options {
        width,
        height,
        encoding,
    } = options;
    let pixels = u64::from(width) * u64::from(height);
    if width == 0
        || height == 0
        || pixels > limits.max_output_pixels
        || limits.max_output_bytes == 0
        || matches!(
            encoding,
            Encoding::Webp { quality: 0 | 101.. } | Encoding::Png { compression: 10.. }
        )
    {
        return Err("Invalid rendition bounds or encoding".into());
    }
    let header = inspect(vips, source.clone(), limits.max_source_bytes)?;
    let (sw, sh) = header.oriented_size();
    if header.pages != 1 || header.pixels()? > limits.max_input_pixels || width > sw || height > sh
    {
        return Err("Expected a bounded still without enlargement".into());
    }
    let (x, y) = if matches!(header.orientation, 5..=8) {
        (height, width)
    } else {
        (width, height)
    };
    let shrinks = |w: u32, h: u32| (f64::from(w) / f64::from(x), f64::from(h) / f64::from(y));
    let (sx, sy) = shrinks(header.width, header.height);
    // Decode at the smaller shrink ratio so the higher-resolution axis
    // still has sufficient samples. Decoder rounding is independent per axis.
    let shrink = sx.min(sy);
    let preload = decoder_shrink(header.format, shrink);
    let image = vips.open(source, 3, preload)?.prepare_colour()?;
    let (w, h) = image.dimensions()?;
    let (x, y) = shrinks(w, h);
    let resized = image.resample(x, y)?.oriented()?.output_srgb()?;
    if resized.dimensions()? != (width, height) {
        return Err("Resize did not produce requested dimensions".into());
    }
    let max_raw = raw_limit(pixels)?;
    let base = vips.open_pixels(resized.pixels(max_raw)?)?;
    let mut layers = Vec::new();
    if let Some(overlay) = overlay {
        let meta = inspect(vips, overlay.clone(), limits.max_source_bytes)?;
        if meta.format != SourceFormat::Png
            || meta.pages != 1
            || (meta.width, meta.height) != (width, height)
        {
            return Err("Expected a matching PNG overlay".into());
        }
        layers.push((
            vips.open(overlay, 3, Preload::None)?
                .prepare_colour()?
                .output_srgb()?
                .ensure_alpha()?,
            0,
            0,
        ));
    }
    let image = if layers.is_empty() {
        base
    } else {
        base.ensure_alpha()?.layers(&layers)?.output_srgb()?
    };
    let maximum = limits.max_output_bytes;
    let (bytes, mime_type) = match encoding {
        Encoding::Webp { quality } => (
            image.encode_raster(Format::Webp, quality, maximum)?,
            "image/webp",
        ),
        Encoding::Png { compression } => {
            let input = image.pixels(max_raw)?;
            let bands = input.bands;
            let hash = sha2::Sha256::digest(&input.bytes);
            let encoded = vips
                .open_pixels(input)?
                .png_filtered(maximum, compression, true)?;
            let decoded = vips
                .open(encoded.as_slice().into(), 3, Preload::None)?
                .output_srgb()?
                .pixels(max_raw)?;
            if (decoded.width, decoded.height, decoded.bands) != (width, height, bands)
                || hash != sha2::Sha256::digest(&decoded.bytes)
            {
                return Err("Lossless output did not round trip".into());
            }
            (encoded, "image/png")
        }
    };
    Ok(Output {
        bytes,
        mime_type,
        width,
        height,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn orientation_only_swaps_the_display_axes() {
        for orientation in 1..=8 {
            let h = Header {
                format: SourceFormat::Jpeg,
                width: 131,
                height: 97,
                orientation,
                pages: 1,
            };
            assert_eq!(
                h.oriented_size(),
                if orientation <= 4 {
                    (131, 97)
                } else {
                    (97, 131)
                }
            );
            assert_eq!(h.pixels().unwrap(), 131 * 97);
        }
    }

    #[test]
    fn frame_and_raw_budgets_are_checked_before_allocation() {
        let frame = Header {
            format: SourceFormat::Webp,
            width: 65536,
            height: 65536,
            orientation: 1,
            pages: 2,
        };
        assert_eq!(frame.pixels().unwrap(), 1 << 33);
        let large = Header {
            width: u32::MAX,
            height: u32::MAX,
            ..frame
        };
        assert!(large.pixels().is_err());
        assert!(raw_limit(u64::MAX / 4 + 1).is_err());
        assert_eq!(raw_limit(12).unwrap(), 48);
    }
}
