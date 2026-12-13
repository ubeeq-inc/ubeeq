// SPDX-License-Identifier: Apache-2.0
// Sharp compatibility: see LICENSE.Sharp and NOTICE.Sharp.
//! Caller-sized SVG rasterization through the reviewed native image library.
//! No font, asset catalogue, product canvas, credit policy or remote resolver.
use super::{Vips, native::Preload};
use crate::render::Error;
use std::sync::Arc;
#[derive(Clone, Copy)]
pub enum Format {
    Png,
    Jpeg,
    Webp,
}
#[derive(Clone, Copy)]
pub struct Options {
    pub width: u32,
    pub height: u32,
    pub density: f64,
    pub format: Format,
    pub quality: u8,
}
#[derive(Clone, Copy)]
pub struct Limits {
    pub max_source_bytes: usize,
    pub max_input_pixels: u64,
    pub max_output_pixels: u64,
    pub max_output_bytes: usize,
}
#[derive(Clone)]
pub struct Processor {
    vips: Vips,
    limits: Limits,
}
pub struct Output {
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub mime_type: &'static str,
}
impl Processor {
    pub fn new(vips: Vips, limits: Limits) -> Result<Self, Error> {
        if limits.max_source_bytes == 0
            || limits.max_input_pixels == 0
            || limits.max_output_pixels == 0
            || limits.max_output_bytes == 0
        {
            return Err("Explicit SVG raster budgets are required".into());
        }
        Ok(Self { vips, limits })
    }
    pub fn process(&self, bytes: Vec<u8>, options: Options) -> Result<Output, Error> {
        self.process_inner(bytes, options, None)
    }

    /// Set the lossless PNG compression level (0 through 9). The ordinary
    /// process method retains its original level and output bytes.
    pub fn process_png(
        &self,
        bytes: Vec<u8>,
        options: Options,
        level: u8,
    ) -> Result<Output, Error> {
        if !matches!(options.format, Format::Png) || level > 9 {
            return Err("Expected PNG format and compression level 0 through 9".into());
        }
        self.process_inner(bytes, options, Some(level))
    }

    fn process_inner(
        &self,
        bytes: Vec<u8>,
        options: Options,
        compression: Option<u8>,
    ) -> Result<Output, Error> {
        if bytes.is_empty() || bytes.len() > self.limits.max_source_bytes {
            return Err("SVG source exceeds byte budget".into());
        }
        if options.width == 0
            || options.height == 0
            || options.width > 32767
            || options.height > 32767
            || u64::from(options.width) * u64::from(options.height) > self.limits.max_output_pixels
            || !options.density.is_finite()
            || !(1.0..=2400.0).contains(&options.density)
            || !(1..=100).contains(&options.quality)
        {
            return Err("SVG raster options exceed execution limits".into());
        }
        let source: Arc<[u8]> = bytes.into();
        if self.vips.loader(&source)? != "svg" {
            return Err("SVG rasterization requires SVG bytes".into());
        }
        let mut image = self.vips.open(
            source.clone(),
            2,
            Preload::Svg {
                density: options.density,
                scale: 1.,
            },
        )?;
        let (w, h) = image.dimensions()?;
        if u64::from(w) * u64::from(h) > self.limits.max_input_pixels {
            return Err("Input image exceeds pixel limit".into());
        }
        let shrink = (w as f64 / options.width as f64).min(h as f64 / options.height as f64);
        if shrink != 1. {
            image = self.vips.open(
                source,
                2,
                Preload::Svg {
                    density: options.density,
                    scale: 1. / shrink,
                },
            )?;
        }
        let (w, h) = image.dimensions()?;
        if w > 32767 || h > 32767 || u64::from(w) * u64::from(h) > self.limits.max_output_pixels {
            return Err("Scaled SVG image exceeds execution limits".into());
        }
        let shrink = (w as f64 / options.width as f64).min(h as f64 / options.height as f64);
        image = image
            .prepare_colour()?
            .resample(shrink, shrink)?
            .output_srgb()?;
        let (w, h) = image.dimensions()?;
        if w < options.width || h < options.height {
            return Err("The SVG raster dimensions require reconciliation".into());
        }
        if w != options.width || h != options.height {
            image = image.extract(
                (w - options.width) / 2,
                (h - options.height) / 2,
                options.width,
                options.height,
            )?;
        }
        let encoded = if let Some(level) = compression {
            image.png_compressed(self.limits.max_output_bytes, level)?
        } else {
            image.encode_raster(
                options.format,
                options.quality,
                self.limits.max_output_bytes,
            )?
        };
        Ok(Output {
            bytes: encoded,
            width: options.width,
            height: options.height,
            mime_type: match options.format {
                Format::Png => "image/png",
                Format::Jpeg => "image/jpeg",
                Format::Webp => "image/webp",
            },
        })
    }
}
