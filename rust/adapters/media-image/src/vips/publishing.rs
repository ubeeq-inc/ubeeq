// SPDX-License-Identifier: Apache-2.0
// Sharp compatibility: see LICENSE.Sharp and NOTICE.Sharp.
//! Fit an image into an externally supplied delivery budget.
//! Authorization, source selection and storage stay with the caller.
use super::{
    Vips,
    native::{Compression, Preload},
    preparation::{Encoding, Fit, Options, oriented},
    raster::{Format, Limits, Output},
    rendition::{SourceFormat, verify_pages},
};
use crate::render::Error;
use std::sync::Arc;

#[derive(Clone, Copy, Default)]
pub struct Requirements {
    pub max_width: Option<u32>,
    pub max_height: Option<u32>,
    /// Exact geometry must preserve the original aspect ratio. Never
    /// enlarge or silently crop to satisfy an exact-size request.
    pub exact: Option<(u32, u32)>,
    pub format: Option<Format>,
}

pub struct Fitted {
    pub image: Output,
    /// False means every original byte, including metadata, is retained.
    pub changed: bool,
}

fn mime(format: Format) -> &'static str {
    match format {
        Format::Jpeg => "image/jpeg",
        Format::Png => "image/png",
        Format::Webp => "image/webp",
    }
}

impl Requirements {
    fn scale(self, w: u32, h: u32) -> Result<f64, Error> {
        let mw = self.max_width.unwrap_or(w);
        let mh = self.max_height.unwrap_or(h);
        if mw == 0 || mh == 0 {
            return Err("Expected nonzero dimensions".into());
        }
        let (x, y) = self.exact.unwrap_or((mw, mh));
        if self.exact.is_some()
            && (x == 0
                || y == 0
                || x > w
                || y > h
                || x > mw
                || y > mh
                || u64::from(w) * u64::from(y) != u64::from(h) * u64::from(x))
        {
            return Err("An exact size requires a matching, sufficiently large source".into());
        }
        Ok(1f64
            .min(f64::from(x) / f64::from(w))
            .min(f64::from(y) / f64::from(h)))
    }
}

/// Verify every frame of a JPEG, PNG, WebP or GIF. Pass through a compliant
/// source unchanged. For a still, try successively smaller dimensions and
/// fixed quality levels within the supplied byte and pixel budgets.
/// This function is not a metadata scrubber.
pub fn fit(
    vips: &Vips,
    bytes: Vec<u8>,
    requirements: Requirements,
    limits: Limits,
    max_pages: u32,
) -> Result<Fitted, Error> {
    if bytes.is_empty()
        || bytes.len() > limits.max_source_bytes
        || limits.max_output_bytes == 0
        || limits.max_output_pixels == 0
        || max_pages == 0
    {
        return Err("Invalid source or image budgets".into());
    }
    let source: Arc<[u8]> = bytes.into();
    let info = verify_pages(vips, source.clone(), limits, max_pages)?;
    let original_mime = match info.format {
        SourceFormat::Jpeg => "image/jpeg",
        SourceFormat::Png => "image/png",
        SourceFormat::Gif => "image/gif",
        SourceFormat::Webp => "image/webp",
        _ => return Err("Unsupported publishing image".into()),
    };
    let (width, height) = info.oriented_size();
    let scale = requirements.scale(width, height)?;
    if source.len() <= limits.max_output_bytes
        && scale == 1.0
        && requirements.format.is_none_or(|f| mime(f) == original_mime)
    {
        if info.pixels()? > limits.max_output_pixels {
            return Err("Output exceeds pixel budget".into());
        }
        return Ok(Fitted {
            image: Output {
                bytes: source.to_vec(),
                width,
                height,
                mime_type: original_mime,
            },
            changed: false,
        });
    }
    if info.pages > 1 || info.format == SourceFormat::Gif {
        return Err("A smaller animation must be provided explicitly".into());
    }
    let raw = vips.open(source.clone(), 3, Preload::None)?;
    let alpha = raw.has_alpha();
    let format = requirements
        .format
        .unwrap_or(if alpha { Format::Png } else { Format::Jpeg });
    if alpha && matches!(format, Format::Jpeg) {
        let maximum = usize::try_from(info.pixels()?)?
            .checked_mul(4)
            .ok_or("Invalid pixel budget")?;
        let pixels = raw.prepare_colour()?.output_srgb()?.pixels(maximum)?;
        if pixels.bands != 4 || pixels.bytes.as_chunks::<4>().0.iter().any(|p| p[3] != 255) {
            return Err("JPEG would discard transparency".into());
        }
    }
    let qualities: &[u8] = match format {
        Format::Png => &[100],
        Format::Webp if alpha => &[100],
        _ => &[92, 86, 80],
    };
    let compression = Compression::Publishing {
        lossless_webp: alpha,
    };
    for step in 0..16 {
        let factor = scale * 0.82_f64.powi(step);
        let size = |n| ((f64::from(n) * factor).floor() as u32).max(1);
        let (x, y) = requirements
            .exact
            .unwrap_or_else(|| (size(width), size(height)));
        for &quality in qualities {
            let options = Options {
                width: x,
                height: y,
                fit: Fit::Inside,
                encoding: Encoding::PreserveAlpha,
                jpeg_quality: quality,
                subsample: true,
            };
            // Reopen for each sequential encode. A consumed native pipeline
            // cannot safely be used as the input to another quality attempt.
            let (image, _) = oriented(vips, source.clone(), options, limits)?;
            let (w, h) = image.dimensions()?;
            if requirements.exact.is_some_and(|v| v != (w, h)) || w > x || h > y {
                return Err("Decoder cannot meet the requested geometry".into());
            }
            if let Some(bytes) =
                image.candidate(format, quality, limits.max_output_bytes, compression)?
            {
                return Ok(Fitted {
                    image: Output {
                        bytes,
                        width: w,
                        height: h,
                        mime_type: mime(format),
                    },
                    changed: true,
                });
            }
        }
        if requirements.exact.is_some() || x.max(y) <= 256 {
            break;
        }
    }
    Err("No image fits the supplied budget".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dimensions_preserve_the_source() {
        let scale = |exact| {
            Requirements {
                exact,
                ..Default::default()
            }
            .scale(120, 90)
        };
        assert_eq!(scale(None).unwrap(), 1.0);
        assert_eq!(scale(Some((60, 45))).unwrap(), 0.5);
        assert!(scale(Some((120, 89))).is_err());
        assert!(scale(Some((240, 180))).is_err());
        assert!(scale(Some((0, 0))).is_err());
        assert!(
            Requirements {
                max_width: Some(10),
                exact: Some((60, 45)),
                ..Default::default()
            }
            .scale(120, 90)
            .is_err()
        );
    }
}
