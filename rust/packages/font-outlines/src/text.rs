use crate::font::{Font, Result};
use serde::{Deserialize, Serialize};
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Options {
    pub max_width: f64,
    pub max_height: Option<f64>,
    pub initial_size: Option<f64>,
    pub min_size: Option<f64>,
    pub max_lines: Option<f64>,
    pub letter_spacing: Option<f64>,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Fit {
    pub lines: Vec<String>,
    pub size: f64,
    pub line_height: f64,
    pub total_height: f64,
}
pub(crate) fn whitespace(c: char) -> bool {
    matches!(c,'\u{0009}'..='\u{000d}'|'\u{0020}'|'\u{00a0}'|'\u{1680}'|'\u{2000}'..='\u{200a}'|'\u{2028}'|'\u{2029}'|'\u{202f}'|'\u{205f}'|'\u{3000}'|'\u{feff}')
}
pub fn measure(text: &str, font: &Font<'_>, size: f64, spacing: f64) -> Result<f64> {
    if text.is_empty() {
        return Ok(0.);
    }
    Ok(
        font.advance_width(text, size)?
            + (text.encode_utf16().count() as f64 - 1.) * spacing * size,
    )
}
pub fn wrap(text: &str, font: &Font<'_>, size: f64, width: f64) -> Result<Vec<String>> {
    let mut words = text.split(whitespace).filter(|s| !s.is_empty());
    let Some(first) = words.next() else {
        return Ok(vec![]);
    };
    let mut current = first.to_owned();
    let mut lines = vec![];
    for word in words {
        let candidate = format!("{current} {word}");
        if measure(&candidate, font, size, 0.)? <= width {
            current = candidate;
        } else {
            lines.push(current);
            current = word.into();
        }
    }
    lines.push(current);
    Ok(lines)
}
pub fn fit(text: &str, font: &Font<'_>, options: &Options) -> Result<Fit> {
    let or =
        |v: Option<f64>, fallback: f64| v.filter(|n| *n != 0. && !n.is_nan()).unwrap_or(fallback);
    let mut size = or(options.initial_size, 64.);
    let minimum = or(options.min_size, 12.);
    let height = or(options.max_height, f64::INFINITY);
    let count = or(options.max_lines, 4.);
    if !size.is_finite() || !minimum.is_finite() || ((size - minimum) * 2.) > 100_000. {
        return Err("Text fitting exceeds its execution budget.".into());
    }
    while size >= minimum {
        let lines = wrap(text, font, size, options.max_width)?;
        if lines.len() as f64 <= count {
            let mut fits = true;
            for line in &lines {
                if measure(line, font, size, 0.)? > options.max_width {
                    fits = false;
                    break;
                }
            }
            let line_height = size * 1.2;
            let total_height = lines.len() as f64 * line_height;
            if fits && total_height <= height {
                return Ok(Fit {
                    lines,
                    size,
                    line_height,
                    total_height,
                });
            }
        }
        size -= 0.5;
    }
    let line_height = minimum * 1.2;
    Ok(Fit {
        lines: vec![text.into()],
        size: minimum,
        line_height,
        total_height: line_height,
    })
}
