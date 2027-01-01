// SPDX-License-Identifier: Apache-2.0
// Sharp compatibility: see LICENSE.Sharp and NOTICE.Sharp.
//! JPEG and PNG renditions with explicit coordinates and orientation.
//! The caller chooses the crop, target, limits and permitted source types.
use super::{
    Vips,
    native::{Compression, Image, Preload},
    preparation::{Fit, checked_ratio},
    raster::{Format, Limits, Output},
    rendition::{Header, decoder_shrink, verify_pages},
};
use crate::{
    crops::{Crop, ImageSize},
    render::Error,
};
use std::sync::Arc;

/// Validated input shared by several independently bounded renders.
/// Decoding a new source for each render avoids reusing a sequential
/// decoder after its cursor has moved.
pub struct Source {
    vips: Vips,
    source: Arc<[u8]>,
    header: Header,
    limits: Limits,
}

fn geometry(source: Header, crop: Crop, target: ImageSize, limit: u64) -> Result<f64, Error> {
    if crop.width == 0
        || crop.height == 0
        || crop
            .x
            .checked_add(crop.width)
            .is_none_or(|r| r > source.width)
        || crop
            .y
            .checked_add(crop.height)
            .is_none_or(|b| b > source.height)
    {
        return Err("Crop must fit inside the raw source".into());
    }
    let size = (target.width.get(), target.height.get());
    checked_ratio(size, Fit::Cover, crop.width, crop.height, false, limit)
}

impl Source {
    /// Verify all frames before rendering the first one. Pass 1 for
    /// `max_pages` to reject animated inputs. Pixel limits cover all pages.
    pub fn new(
        vips: &Vips,
        source: Arc<[u8]>,
        limits: Limits,
        max_pages: u32,
    ) -> Result<Self, Error> {
        if limits.max_output_bytes == 0 || limits.max_output_pixels == 0 || max_pages == 0 {
            return Err("Explicit output and frame limits are required".into());
        }
        let header = verify_pages(vips, source.clone(), limits, max_pages)?;
        Ok(Self {
            vips: vips.clone(),
            source,
            header,
            limits,
        })
    }

    pub fn header(&self) -> Header {
        self.header
    }

    /// Apply orientation before interpreting the selection. Preserve alpha
    /// through resampling. Bounds refer to the oriented first frame.
    pub fn cover_png(&self, crop: Crop, target: ImageSize) -> Result<Output, Error> {
        self.png(self.cropped(crop, target, true)?)
    }

    /// Keep source transparency. Pad the oriented first frame with opaque
    /// background pixels only outside the resized image.
    pub fn contain_png(&self, target: ImageSize, background: [u8; 3]) -> Result<Output, Error> {
        self.png(self.padded(target, background, false)?)
    }

    fn png(&self, image: Image) -> Result<Output, Error> {
        let (width, height) = image.dimensions()?;
        let bytes = image.png(self.limits.max_output_bytes)?;
        Ok(Output {
            bytes,
            width,
            height,
            mime_type: "image/png",
        })
    }

    fn padded(
        &self,
        target: ImageSize,
        background: [u8; 3],
        flatten: bool,
    ) -> Result<Image, Error> {
        let (width, height) = (target.width.get(), target.height.get());
        if width.max(height) > i32::MAX as u32
            || u64::from(width) * u64::from(height) > self.limits.max_output_pixels
        {
            return Err("Invalid padding bounds".into());
        }
        let ratio = |w: u32, h: u32, x: u32, y: u32| {
            (f64::from(w) / f64::from(x)).max(f64::from(h) / f64::from(y))
        };
        // JPEG rotates after resizing and can shrink at decode. PNG
        // selections and padding start from the full oriented frame.
        let (mut image, x, y) = if flatten {
            let h = self.header;
            let (x, y) = if matches!(h.orientation, 5..=8) {
                (height, width)
            } else {
                (width, height)
            };
            let shrink = ratio(h.width, h.height, x, y).min(f64::from(h.width.min(h.height)));
            let preload = decoder_shrink(h.format, shrink);
            let source = self.vips.open(self.source.clone(), 3, preload)?;
            (source, x, y)
        } else {
            let source = self.vips.open(self.source.clone(), 3, Preload::None)?;
            (source.oriented()?, width, height)
        };
        image = image.prepare_colour()?;
        if flatten && image.has_alpha() {
            image = image.flatten_rgb(background)?;
        }
        let (w, h) = image.dimensions()?;
        let factor = ratio(w, h, x, y);
        let scaled = image.resample(factor.min(f64::from(w)), factor.min(f64::from(h)))?;
        let frame = if flatten { scaled.oriented()? } else { scaled };
        frame.output_srgb()?.centered(width, height, background)
    }

    fn cropped(&self, crop: Crop, target: ImageSize, oriented: bool) -> Result<Image, Error> {
        let mut header = self.header;
        if oriented {
            (header.width, header.height) = header.oriented_size();
        }
        let ratio = geometry(header, crop, target, self.limits.max_output_pixels)?;
        let (width, height) = (target.width.get(), target.height.get());
        // Pre-extraction coordinates must refer to full-resolution input.
        // Shrinking at load time would change the selection.
        let source = self.vips.open(self.source.clone(), 3, Preload::None)?;
        let source = if oriented { source.oriented()? } else { source };
        let mut image = source
            .extract(crop.x, crop.y, crop.width, crop.height)?
            .prepare_colour()?
            .resample(ratio, ratio)?;
        let (w, h) = image.dimensions()?;
        if w < width || h < height || u64::from(w) * u64::from(h) > self.limits.max_output_pixels {
            return Err("Crop resize exceeds the requested bounds".into());
        }
        if (w, h) != (width, height) {
            image = image.extract(
                (w - width).div_ceil(2),
                (h - height).div_ceil(2),
                width,
                height,
            )?;
        }
        image.output_srgb()
    }

    /// Orient the whole first frame, scale to fit (including enlargement)
    /// and center it on an opaque canvas. The same RGB colour composites
    /// transparency before filtering and fills any unused edge pixels.
    pub fn contain_jpeg(
        &self,
        target: ImageSize,
        background: [u8; 3],
        quality: u8,
    ) -> Result<Output, Error> {
        if !(1..=100).contains(&quality) {
            return Err("Invalid JPEG quality".into());
        }
        let (width, height) = (target.width.get(), target.height.get());
        let frame = self.padded(target, background, true)?;
        let bytes = frame.encode_with_subsampling(
            Format::Jpeg,
            quality,
            self.limits.max_output_bytes,
            true,
        )?;
        Ok(Output {
            bytes,
            width,
            height,
            mime_type: "image/jpeg",
        })
    }

    /// Extract before resizing, then centre-crop any excess. No EXIF
    /// orientation transform or background fill is applied. Like the raw
    /// image rendition contract, this can enlarge a small selection.
    pub fn cover_jpeg(&self, crop: Crop, target: ImageSize, quality: u8) -> Result<Output, Error> {
        if !(1..=100).contains(&quality) {
            return Err("Invalid JPEG quality".into());
        }
        let (width, height) = (target.width.get(), target.height.get());
        let bytes = self
            .cropped(crop, target, false)?
            .candidate(
                Format::Jpeg,
                quality,
                self.limits.max_output_bytes,
                Compression::Publishing {
                    lossless_webp: false,
                },
            )?
            .ok_or("Crop output exceeds byte budget")?;
        Ok(Output {
            bytes,
            width,
            height,
            mime_type: "image/jpeg",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vips::rendition::SourceFormat;

    #[test]
    fn coordinates_are_raw_and_must_fit_before_resizing() {
        let source = Header {
            width: 80,
            height: 30,
            pages: 1,
            orientation: 6,
            format: SourceFormat::Jpeg,
        };
        let crop = Crop {
            x: 60,
            y: 15,
            width: 20,
            height: 15,
        };
        let target = ImageSize {
            width: 30.try_into().unwrap(),
            height: 30.try_into().unwrap(),
        };
        // 40 x 30 intermediate pixels are needed for the 30 x 30 result.
        assert_eq!(geometry(source, crop, target, 1200).unwrap(), 0.5);
        assert!(geometry(source, crop, target, 1199).is_err());
        for invalid in [
            Crop {
                x: u32::MAX,
                ..crop
            },
            Crop {
                y: u32::MAX,
                ..crop
            },
            Crop { x: 61, ..crop },
            Crop { y: 16, ..crop },
            Crop { width: 0, ..crop },
            Crop { height: 0, ..crop },
        ] {
            assert!(geometry(source, invalid, target, u64::MAX).is_err());
        }
    }

    #[test]
    fn extreme_aspect_ratio_cannot_exceed_native_dimensions() {
        let source = Header {
            width: 100_000,
            height: 1,
            pages: 1,
            orientation: 1,
            format: SourceFormat::Png,
        };
        let crop = Crop {
            x: 0,
            y: 0,
            width: source.width,
            height: source.height,
        };
        let target = ImageSize {
            width: 1.try_into().unwrap(),
            height: 25_000.try_into().unwrap(),
        };
        assert!(geometry(source, crop, target, u64::MAX).is_err());
    }
}
