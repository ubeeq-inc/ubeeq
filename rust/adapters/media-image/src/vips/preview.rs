// SPDX-License-Identifier: Apache-2.0
// Sharp compatibility: see LICENSE.Sharp and NOTICE.Sharp.
//! Private still previews for an approved image recipe. The host controls
//! watermark policy, obtains verified bytes, and owns persistence.
use super::{
    Vips,
    native::Preload,
    preparation::{Fit, checked_ratio},
    raster::{Limits, Output},
    rendition::{decoder_shrink, verify_still},
};
use crate::render::Error;
use std::sync::Arc;

#[derive(Clone, Copy, Default)]
pub struct Options {
    pub max_width: Option<u32>,
    pub max_height: Option<u32>,
    pub blur: f64,
}
impl Options {
    fn validate(self) -> Result<(), Error> {
        if [self.max_width, self.max_height]
            .into_iter()
            .flatten()
            .any(|n| !(1..=10_000).contains(&n))
            || !(0.0..=100.0).contains(&self.blur)
        {
            return Err("Invalid image preview recipe".into());
        }
        Ok(())
    }
}
/// Generate a trusted full-frame graphic for these exact output dimensions.
/// Input is host-generated PNG or SVG. Do not accept client markup or URLs.
pub type Overlay<'a> = dyn Fn(u32, u32) -> Result<Vec<u8>, Error> + 'a;

/// Decode only still images, orient, fit inside the requested box without
/// enlargement and produce metadata-free private PNG bytes. The caller
/// should run this synchronous operation on a bounded worker pool. Pass
/// `None` only after verifying that no protection is required.
pub fn render(
    vips: &Vips,
    source: Vec<u8>,
    options: Options,
    limits: Limits,
    overlay: Option<&Overlay<'_>>,
) -> Result<Output, Error> {
    options.validate()?;
    if source.is_empty() || source.len() > limits.max_source_bytes || limits.max_output_bytes == 0 {
        return Err("Invalid preview file size".into());
    }
    let source: Arc<[u8]> = source.into();
    let budget = Limits {
        max_input_pixels: limits.max_input_pixels.min(100_000_000),
        ..limits
    };
    let info = verify_still(vips, source.clone(), budget)?;
    let (w, h) = (info.width, info.height);
    let rotated = matches!(info.orientation, 5..=8);
    let target = (
        options.max_width.unwrap_or(u32::MAX),
        options.max_height.unwrap_or(u32::MAX),
    );
    let shrink = |x, y| checked_ratio(target, Fit::Inside, x, y, rotated, limits.max_output_pixels);
    let ratio = shrink(w, h)?.min(f64::from(w.min(h)));
    let image = vips
        .open(source, 3, decoder_shrink(info.format, ratio))?
        .prepare_colour()?;
    let (w, h) = image.dimensions()?;
    let ratio = shrink(w, h)?;
    let image = image
        .resample_filtered(
            ratio.min(f64::from(w)),
            ratio.min(f64::from(h)),
            true,
            options.blur,
        )?
        .output_srgb()?;
    let (width, height) = image.dimensions()?;
    if width > target.0
        || height > target.1
        || u64::from(width) * u64::from(height) > limits.max_output_pixels
    {
        return Err("Preview exceeds output dimensions".into());
    }
    // Preserve the original two encodes. Watermarks are drawn over the
    // final 8-bit PNG and never blurred or resampled with the source.
    let mut bytes = image.png(limits.max_output_bytes)?;
    if let Some(generate) = overlay {
        let mark = generate(width, height)?;
        if mark.is_empty()
            || mark.len() > limits.max_source_bytes
            || !matches!(vips.loader(&mark)?.as_str(), "png" | "svg")
        {
            return Err("Invalid preview watermark".into());
        }
        let mark = vips.open(mark.into(), 3, Preload::None)?;
        if mark.pages()? != 1 {
            return Err("Animated preview watermark".into());
        }
        if mark.dimensions()? != (width, height) {
            return Err("Incorrect preview watermark bounds".into());
        }
        let mark = mark.prepare_colour()?.output_srgb()?.ensure_alpha()?;
        let base = vips
            .open(bytes.into(), 3, Preload::None)?
            .prepare_colour()?
            .ensure_alpha()?;
        bytes = base
            .over(&mark, 0, 0)?
            .output_srgb()?
            .png(limits.max_output_bytes)?;
    }
    Ok(Output {
        bytes,
        width,
        height,
        mime_type: "image/png",
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_recipe_bounds() {
        for n in [0, 10_001] {
            assert!(
                Options {
                    max_width: Some(n),
                    ..Options::default()
                }
                .validate()
                .is_err()
            );
            assert!(
                Options {
                    max_height: Some(n),
                    ..Options::default()
                }
                .validate()
                .is_err()
            );
        }
        for blur in [f64::NAN, f64::INFINITY, -1.0, 100.01] {
            assert!(
                Options {
                    blur,
                    ..Options::default()
                }
                .validate()
                .is_err()
            );
        }
        for blur in [0., 0.01, 100.] {
            Options {
                max_width: Some(1),
                max_height: Some(10000),
                blur,
            }
            .validate()
            .unwrap();
        }
    }
}
