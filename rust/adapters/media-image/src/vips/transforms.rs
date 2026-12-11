//! Owned-byte derivative transforms. Callers resolve and authorize source and
//! watermark bytes before entering this module. No identity, asset lookup,
//! feature entitlement, durable publication or storage authority is granted.
use super::{
    Vips,
    native::{Image, Preload},
};
use crate::render::Error;
use std::sync::Arc;

#[derive(Clone, Copy)]
pub struct Limits {
    pub max_pixels: u64,
    pub max_source_bytes: usize,
    pub max_output_bytes: usize,
}
#[derive(Clone, Copy, Default)]
pub struct Adjustments {
    pub brightness: f64,
    pub contrast: f64,
    pub auto_luminance: bool,
}
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum Position {
    #[default]
    BottomRight,
    BottomLeft,
    TopRight,
    TopLeft,
    Center,
    Tiled,
}
pub struct TextWatermark {
    pub text: String,
    pub opacity: Option<f64>,
    pub position: Position,
}
pub struct GraphicWatermark {
    pub bytes: Vec<u8>,
    pub scale: Option<f64>,
    pub margin_percent: Option<f64>,
    pub opacity: Option<f64>,
    pub position: Position,
}
pub struct Input {
    pub source: Vec<u8>,
    pub adjustments: Adjustments,
    pub graphic: Option<GraphicWatermark>,
    pub text: Option<TextWatermark>,
}
#[derive(Clone)]
pub struct Processor {
    vips: Vips,
    limits: Limits,
}
fn round(value: f64) -> f64 {
    let floor = value.floor();
    floor + if value - floor >= 0.5 { 1. } else { 0. }
}
fn number(value: f64) -> String {
    ryu_js::Buffer::new().format(value).into()
}
impl Processor {
    pub fn new(vips: Vips, limits: Limits) -> Result<Self, Error> {
        if !(1..=200_000_000).contains(&limits.max_pixels)
            || !(1..=1024 * 1024 * 1024).contains(&limits.max_source_bytes)
            || !(1..=1024 * 1024 * 1024).contains(&limits.max_output_bytes)
        {
            return Err("Invalid image transform budgets".into());
        }
        Ok(Self { vips, limits })
    }
    fn allocation(&self) -> usize {
        (self.limits.max_pixels * 4) as usize
    }
    fn open(&self, bytes: Arc<[u8]>) -> Result<Image, Error> {
        if bytes.is_empty() || bytes.len() > self.limits.max_source_bytes {
            return Err("Image source exceeds byte budget".into());
        }
        let image = self.vips.open(bytes, 3, Preload::None)?;
        let (w, h) = image.dimensions()?;
        if u64::from(w) * u64::from(h) > self.limits.max_pixels {
            return Err("Input image exceeds pixel limit".into());
        }
        Ok(image)
    }
    fn sized(
        &self,
        bytes: Arc<[u8]>,
        target_width: f64,
        target_height: f64,
        without_enlargement: bool,
        grey: bool,
    ) -> Result<Image, Error> {
        let original = self.open(bytes.clone())?;
        let (w, h) = original.dimensions()?;
        let ratio = |w: u32, h: u32| {
            let shrink = (f64::from(w) / target_width).max(f64::from(h) / target_height);
            if without_enlargement {
                shrink.max(1.)
            } else {
                shrink
            }
        };
        let shrink = ratio(w, h);
        let format = self.vips.loader(&bytes)?;
        let preload = if format == "jpeg" {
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
        } else if (format == "webp" && shrink > 1.) || format == "svg" || format == "pdf" {
            Preload::Scale(1. / shrink)
        } else {
            Preload::None
        };
        let mut image = match preload {
            Preload::None => original,
            _ => self.vips.open(bytes, 3, preload)?,
        }
        .prepare_colour()?;
        let (decoded_width, decoded_height) = image.dimensions()?;
        if format == "svg" && (decoded_width > 32767 || decoded_height > 32767) {
            return Err("Input SVG image exceeds dimension limits".into());
        }
        if grey {
            image = image.grey()?;
        }
        let (w, h) = image.dimensions()?;
        let shrink = ratio(w, h);
        image.resample(shrink.min(f64::from(w)), shrink.min(f64::from(h)))
    }
    /// Produces PNG bytes from the actual decoded source. Graphic protection
    /// must be resolved by the caller; absence never becomes an unwatermarked
    /// success. Image work is synchronous and belongs on the host's bounded pool.
    pub fn process(&self, input: Input) -> Result<Vec<u8>, Error> {
        if !input.adjustments.brightness.is_finite()
            || !input.adjustments.contrast.is_finite()
            || input
                .text
                .as_ref()
                .and_then(|s| s.opacity)
                .is_some_and(|n| !n.is_finite())
        {
            return Err("Invalid image transform settings".into());
        }
        if let Some(spec) = &input.graphic {
            if [spec.scale, spec.margin_percent, spec.opacity]
                .iter()
                .flatten()
                .any(|n| !n.is_finite())
            {
                return Err("Invalid image transform settings".into());
            }
            // Resolve/decode protection before performing source adjustments.
            self.open(Arc::from(spec.bytes.clone()))?;
        }
        let source: Arc<[u8]> = input.source.into();
        let mut image = self.open(source.clone())?.oriented()?.prepare_colour()?;
        if self.vips.loader(&source)? == "svg" {
            let (width, height) = image.dimensions()?;
            if width > 32767 || height > 32767 {
                return Err("Input SVG image exceeds dimension limits".into());
            }
        }
        let mut brightness = input.adjustments.brightness;
        let mut contrast = input.adjustments.contrast;
        if input.adjustments.auto_luminance {
            let automatic = self.auto_luminance(source)?;
            brightness += automatic.brightness;
            contrast += automatic.contrast;
        }
        brightness = brightness.clamp(-50., 50.);
        contrast = contrast.clamp(-50., 100.);
        if brightness != 0. || contrast != 0. {
            let gain = 1. + contrast / 100.;
            image = image.adjusted(gain, brightness * 2.55 + 128. * (1. - gain))?;
        }
        // Match the raw materialization boundary: adjustments cannot affect
        // composited protection, and no decoder/profile metadata leaks onward.
        let pixels = image.output_srgb()?.pixels(self.allocation())?;
        let (width, height) = (pixels.width, pixels.height);
        let image = self.vips.open_pixels(pixels)?;
        let mut layers = Vec::new();
        if let Some(spec) = input.graphic {
            let (overlay, left, top) = self.graphic(width, height, spec)?;
            layers.push((overlay.ensure_alpha()?, left as i32, top as i32));
        }
        if let Some(spec) = input.text {
            let svg = text_svg(width, height, &spec)?;
            let overlay = self.open(svg.into())?.prepare_colour()?.output_srgb()?;
            layers.push((overlay.ensure_alpha()?, 0, 0));
        }
        let image = if layers.is_empty() {
            image
        } else {
            image.ensure_alpha()?.layers(&layers)?
        };
        image.png(self.limits.max_output_bytes)
    }
    fn auto_luminance(&self, bytes: Arc<[u8]>) -> Result<Adjustments, Error> {
        let image = self.sized(bytes, 512., 512., true, true)?;
        let pixels = image.oriented()?.first_band()?.pixels(self.allocation())?;
        let mut histogram = [0u64; 256];
        for n in &pixels.bytes {
            histogram[*n as usize] += 1;
        }
        let percentile = |fraction: f64| {
            let threshold = pixels.bytes.len() as f64 * fraction;
            let mut total = 0;
            for (n, count) in histogram.iter().enumerate() {
                total += count;
                if total as f64 >= threshold {
                    return n as f64;
                }
            }
            255.
        };
        let low = percentile(0.01);
        let high = percentile(0.99);
        if high - low < 8. {
            return Ok(Adjustments::default());
        }
        let gain = (215. / (high - low)).clamp(0.5, 2.5);
        Ok(Adjustments {
            brightness: round((((127.5 - (low + high) / 2.) * gain) / 2.55).clamp(-50., 50.) * 10.)
                / 10.,
            contrast: round(((gain - 1.) * 100.).clamp(-50., 100.) * 10.) / 10.,
            auto_luminance: false,
        })
    }
    fn graphic(
        &self,
        width: u32,
        height: u32,
        spec: GraphicWatermark,
    ) -> Result<(Image, u32, u32), Error> {
        let scale = spec.scale.unwrap_or(0.15);
        let margin = spec.margin_percent.unwrap_or(0.02);
        if !(0. ..=1.).contains(&scale) || !(0. ..=0.25).contains(&margin) {
            return Err("Invalid image watermark geometry".into());
        }
        let target = f64::from(width).min(round(f64::from(width) * scale).max(32.));
        let mut image = self
            .sized(spec.bytes.into(), target, f64::from(height), false, false)?
            .output_srgb()?;
        let opacity = spec.opacity.unwrap_or(0.85).clamp(0., 1.);
        if opacity < 1. {
            let mut pixels = image.ensure_alpha()?.pixels(self.allocation())?;
            for n in pixels.bytes.chunks_exact_mut(pixels.bands as usize) {
                let alpha = n.len() - 1;
                n[alpha] = round(f64::from(n[alpha]) * opacity) as u8;
            }
            image = self.vips.open_pixels(pixels)?;
        }
        // Original protection is independently encoded/reopened before the
        // composite, preserving its exact channel and resize quantization.
        let png = image.png(self.limits.max_output_bytes)?;
        let image = self.open(png.into())?.prepare_colour()?.output_srgb()?;
        let (w, h) = image.dimensions()?;
        if spec.position == Position::Tiled {
            let background = self.vips.open_pixels(super::native::Pixels {
                bytes: vec![0; width as usize * height as usize * 4],
                width,
                height,
                bands: 4,
            })?;
            let image = background.over(&image.tiled(width, height)?, 0, 0)?;
            let bytes = image.png(self.limits.max_output_bytes)?;
            return Ok((self.open(bytes.into())?.output_srgb()?, 0, 0));
        }
        let mx = round(f64::from(width) * margin);
        let my = round(f64::from(height) * margin);
        let mut left = f64::from(width) - f64::from(w) - mx;
        let mut top = f64::from(height) - f64::from(h) - my;
        match spec.position {
            Position::BottomLeft => left = mx,
            Position::TopRight => top = my,
            Position::TopLeft => {
                left = mx;
                top = my;
            }
            Position::Center => {
                left = round(f64::from(width - w) / 2.);
                top = round(f64::from(height - h) / 2.);
            }
            _ => {}
        }
        Ok((image, left.max(0.) as u32, top.max(0.) as u32))
    }
}
/// Generic SVG protection geometry. Text is element content, never SVG markup;
/// the renderer applies no hosted branding, lookup or entitlement policy.
pub fn text_svg(width: u32, height: u32, spec: &TextWatermark) -> Result<Vec<u8>, Error> {
    if width == 0 || height == 0 || spec.opacity.is_some_and(|n| !n.is_finite()) {
        return Err("Invalid text watermark geometry".into());
    }
    let opacity = spec.opacity.unwrap_or(0.6);
    let font = round(f64::from(width) * 0.03).max(16.);
    let margin = round(f64::from(width) * 0.02);
    let mut x = f64::from(width) - margin;
    let mut y = f64::from(height) - margin;
    let mut anchor = "end";
    if matches!(spec.position, Position::BottomLeft | Position::TopLeft) {
        x = margin;
        anchor = "start";
    }
    if matches!(spec.position, Position::TopLeft | Position::TopRight) {
        y = margin + font;
    }
    if spec.position == Position::Center {
        x = f64::from(width) / 2.;
        y = f64::from(height) / 2.;
        anchor = "middle";
    }
    let text = spec.text.replace('&', "&amp;").replace('<', "&lt;");
    let style = format!(
        "font-family=\"sans-serif\" font-size=\"{}\" font-weight=\"bold\" fill=\"white\" fill-opacity=\"{}\" stroke=\"black\" stroke-width=\"1\" stroke-opacity=\"{}\"",
        number(font),
        number(opacity),
        number(opacity * 0.5)
    );
    let svg = if spec.position == Position::Tiled {
        let w = round(f64::from(width) * 0.35).max(80.);
        let h = (font * 4.).max(40.);
        format!(
            "<svg width=\"{width}\" height=\"{height}\" xmlns=\"http://www.w3.org/2000/svg\"><defs><pattern id=\"watermark\" width=\"{}\" height=\"{}\" patternUnits=\"userSpaceOnUse\"><text x=\"{}\" y=\"{}\" {style}>{text}</text></pattern></defs><rect width=\"100%\" height=\"100%\" fill=\"url(#watermark)\"/></svg>",
            number(w),
            number(h),
            number(margin),
            number(font + margin)
        )
    } else {
        format!(
            "\n    <svg width=\"{width}\" height=\"{height}\" xmlns=\"http://www.w3.org/2000/svg\">\n      <text x=\"{}\" y=\"{}\" {style} text-anchor=\"{anchor}\">\n        {text}\n      </text>\n    </svg>\n  ",
            number(x),
            number(y)
        )
    };
    Ok(svg.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn text_is_element_content_and_odd_center_coordinates_stay_fractional() {
        let svg = String::from_utf8(
            text_svg(
                125,
                83,
                &TextWatermark {
                    text: "<path/> & Æ 🌿".into(),
                    opacity: Some(0.),
                    position: Position::Center,
                },
            )
            .unwrap(),
        )
        .unwrap();
        assert!(svg.contains("x=\"62.5\" y=\"41.5\""));
        assert!(svg.contains("&lt;path/> &amp; Æ 🌿"));
        assert!(!svg.contains("<path/>"));
        assert!(svg.contains("fill-opacity=\"0\""));
    }
    #[test]
    fn invalid_svg_dimensions_and_nonfinite_settings_fail() {
        for (width, height, opacity) in [
            (0, 3, None),
            (3, 0, None),
            (3, 4, Some(f64::NAN)),
            (3, 4, Some(f64::INFINITY)),
        ] {
            assert!(
                text_svg(
                    width,
                    height,
                    &TextWatermark {
                        text: "x".into(),
                        opacity,
                        position: Position::BottomRight
                    }
                )
                .is_err()
            );
        }
    }
    #[test]
    fn signed_half_rounding_and_negative_zero_follow_svg_number_contract() {
        assert_eq!(round(-12.5), -12.);
        assert_eq!(round(12.5), 13.);
        assert_eq!(number(-0.), "0");
    }
}
