//! Font-byte metrics and outline compatibility. Algorithms derived from the
//! MIT-licensed opentype.js2.0.0 layout/path behavior; see LICENSE.Opentype.
use serde::{Deserialize, Serialize};
use ttf_parser::{
    Face, GlyphId, OutlineBuilder, Tag,
    gpos::{PairAdjustment, PositioningSubtable},
    gsub::SubstitutionSubtable,
    opentype_layout::{LayoutTable, LookupSubtable},
};
pub type Result<T> = std::result::Result<T, String>;
#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Options {
    #[serde(default)]
    pub disabled_features: Vec<String>,
    #[serde(default)]
    pub lining_figures: bool,
}
#[derive(Clone, Copy)]
pub struct Limits {
    pub max_font_bytes: usize,
    pub max_text_codepoints: usize,
    pub max_outline_commands: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            max_font_bytes: 64 * 1024 * 1024,
            max_text_codepoints: 20000,
            max_outline_commands: 2_000_000,
        }
    }
}
pub struct Font<'a> {
    face: Face<'a>,
    options: Options,
    limits: Limits,
}
#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(tag = "type")]
pub enum Command {
    M {
        x: f64,
        y: f64,
    },
    L {
        x: f64,
        y: f64,
    },
    Q {
        x1: f64,
        y1: f64,
        x: f64,
        y: f64,
    },
    C {
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
        x: f64,
        y: f64,
    },
}
impl Command {
    pub fn svg(&self) -> Result<String> {
        let (tag, values): (&str, Vec<f64>) = match *self {
            Self::M { x, y } => ("M", vec![x, y]),
            Self::L { x, y } => ("L", vec![x, y]),
            Self::Q { x1, y1, x, y } => ("Q", vec![x1, y1, x, y]),
            Self::C {
                x1,
                y1,
                x2,
                y2,
                x,
                y,
            } => ("C", vec![x1, y1, x2, y2, x, y]),
        };
        let values = values
            .into_iter()
            .map(|v| {
                crate::decimal::coordinate(v, 3).ok_or_else(|| {
                    "This lettering could not be rendered: non-finite coordinate.".into()
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(format!("{tag}{}", values.join(" ")))
    }
}
struct Path {
    commands: Vec<Command>,
    x: f64,
    y: f64,
    scale: f64,
    maximum: usize,
    overflow: bool,
}
impl Path {
    fn push(&mut self, command: Command) {
        if self.commands.len() >= self.maximum {
            self.overflow = true;
        } else {
            self.commands.push(command);
        }
    }
    fn point(&self, x: f32, y: f32) -> (f64, f64) {
        (
            self.x + (x as f64) * self.scale,
            self.y + -(y as f64) * self.scale,
        )
    }
}
impl OutlineBuilder for Path {
    fn move_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.point(x, y);
        self.push(Command::M { x, y });
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.point(x, y);
        self.push(Command::L { x, y });
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (x1, y1) = self.point(x1, y1);
        let (x, y) = self.point(x, y);
        self.push(Command::Q { x1, y1, x, y });
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (x1, y1) = self.point(x1, y1);
        let (x2, y2) = self.point(x2, y2);
        let (x, y) = self.point(x, y);
        self.push(Command::C {
            x1,
            y1,
            x2,
            y2,
            x,
            y,
        });
    }
    // Original un-stroked glyph paths close fill contours implicitly. They do
    // not copy Z commands into the returned getPath().commands array.
    fn close(&mut self) {}
}
fn feature_lookups(table: LayoutTable<'_>, script: Tag, feature: Tag) -> Vec<u16> {
    let Some(language) = table
        .scripts
        .find(script)
        .or_else(|| table.scripts.find(Tag::from_bytes(b"DFLT")))
        .and_then(|s| s.default_language)
    else {
        return vec![];
    };
    language
        .feature_indices
        .into_iter()
        .filter_map(|i| table.features.get(i))
        .filter(|f| f.tag == feature)
        .flat_map(|f| f.lookup_indices.into_iter())
        .collect()
}
struct Kind(u16);
impl<'a> LookupSubtable<'a> for Kind {
    fn parse(_: &'a [u8], kind: u16) -> Option<Self> {
        Some(Self(kind))
    }
}
impl<'a> Font<'a> {
    pub fn new(bytes: &'a [u8], options: Options, limits: Limits) -> Result<Self> {
        if bytes.len() > limits.max_font_bytes
            || limits.max_outline_commands == 0
            || limits.max_text_codepoints == 0
        {
            return Err("Font execution budget is unavailable.".into());
        }
        let face =
            Face::parse(bytes, 0).map_err(|e| format!("The font could not be parsed: {e:?}"))?;
        Ok(Self {
            face,
            options,
            limits,
        })
    }
    pub fn units_per_em(&self) -> u16 {
        self.face.units_per_em()
    }
    fn glyph(&self, c: char) -> GlyphId {
        if self.options.lining_figures && c.is_ascii_digit() {
            let name = [
                "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine",
            ][c as usize - '0' as usize];
            if let Some(id) = self
                .face
                .glyph_index_by_name(&format!("{name}.lf"))
                .filter(|id| id.0 > 0)
            {
                return id;
            }
        }
        self.face
            .tables()
            .cmap
            .and_then(|cmap| {
                (0..cmap.subtables.len())
                    .rev()
                    .filter_map(|i| cmap.subtables.get(i))
                    .find(|s| match s.platform_id {
                        ttf_parser::PlatformId::Unicode => {
                            matches!(s.encoding_id, 0 | 1 | 2 | 3 | 4 | 6)
                        }
                        ttf_parser::PlatformId::Windows => matches!(s.encoding_id, 0 | 1 | 10),
                        ttf_parser::PlatformId::Macintosh => s.encoding_id == 0,
                        _ => false,
                    })
            })
            .and_then(|s| s.glyph_index(c as u32))
            .unwrap_or(GlyphId(0))
    }
    pub fn glyphs(&self, text: &str) -> Result<Vec<GlyphId>> {
        self.layout(text, true)
    }
    fn layout(&self, text: &str, latin_ligatures: bool) -> Result<Vec<GlyphId>> {
        let chars = text.chars().collect::<Vec<_>>();
        if chars.len() > self.limits.max_text_codepoints {
            return Err("Text exceeds the font execution budget.".into());
        }
        let mut glyphs = chars
            .iter()
            .map(|&c| Some(self.glyph(c)))
            .collect::<Vec<_>>();
        if chars.len() > 1
            && !self.options.disabled_features.iter().any(|s| s == "ccmp")
            && let Some(gsub) = self.face.tables().gsub
        {
            for index in 0..chars.len() {
                for lookup in
                    feature_lookups(gsub, Tag::from_bytes(b"delf"), Tag::from_bytes(b"ccmp"))
                {
                    if self.substitute(gsub, lookup, &mut glyphs, 0, chars.len(), index, 0)? {
                        break;
                    }
                }
            }
        }
        if latin_ligatures
            && !self.options.disabled_features.iter().any(|s| s == "liga")
            && let Some(gsub) = self.face.tables().gsub
        {
            let lookups = feature_lookups(gsub, Tag::from_bytes(b"latn"), Tag::from_bytes(b"liga"));
            // Preserve the original [A-z] word contexts and original token
            // positions. Deleted ligature components stay as gaps until
            // the final glyph inventory is produced.
            let mut start = 0;
            while start < chars.len() {
                if !('A'..='z').contains(&chars[start]) {
                    start += 1;
                    continue;
                }
                let mut end = start + 1;
                while end < chars.len() && ('A'..='z').contains(&chars[end]) {
                    end += 1;
                }
                for index in start..end {
                    for &lookup in &lookups {
                        if self.substitute(gsub, lookup, &mut glyphs, start, end, index, 0)? {
                            break;
                        }
                    }
                }
                start = end;
            }
        }
        // The retained tokenizer reverses each Arabic sentence, including
        // inter-word whitespace when another Arabic character occurs ahead.
        let mut start = 0;
        while start < chars.len() {
            if !arabic(chars[start]) && !tashkeel(chars[start]) {
                start += 1;
                continue;
            }
            let mut end = start + 1;
            while end < chars.len() {
                let next = chars[end];
                if !arabic(next)
                    && !tashkeel(next)
                    && (!crate::text::whitespace(next)
                        || !chars[end..].iter().any(|&c| arabic(c) || tashkeel(c)))
                {
                    break;
                }
                end += 1;
            }
            glyphs[start..end].reverse();
            start = end;
        }
        // Selectors are deleted after shaping, even when no variation cmap
        // exists. Keep the original base glyph unless an explicit UVS maps it.
        if chars.len() == 1 && variation(chars[0]) {
            return Err("Cannot read properties of undefined (reading 'setState')".into());
        }
        let mut i = 0;
        while i < chars.len() {
            if i + 1 < chars.len() && variation(chars[i + 1]) {
                if let Some(g) = self.face.glyph_variation_index(chars[i], chars[i + 1]) {
                    glyphs[i] = Some(g);
                }
                glyphs[i + 1] = None;
                while i + 1 < chars.len() && variation(chars[i + 1]) {
                    i += 1;
                }
            }
            i += 1;
        }
        Ok(glyphs.into_iter().flatten().collect())
    }
    #[allow(clippy::too_many_arguments)]
    fn substitute(
        &self,
        table: LayoutTable<'a>,
        lookup: u16,
        glyphs: &mut [Option<GlyphId>],
        start: usize,
        end: usize,
        index: usize,
        depth: usize,
    ) -> Result<bool> {
        if depth >= 16 {
            return Err("Font substitution nesting exceeds its execution budget.".into());
        }
        let Some(glyph) = glyphs.get(index).copied().flatten() else {
            return Ok(false);
        };
        let Some(lookup) = table.lookups.get(lookup) else {
            return Ok(false);
        };
        for i in 0..lookup.subtables.len() {
            let Some(sub) = lookup.subtables.get::<SubstitutionSubtable>(i) else {
                continue;
            };
            match sub {
                SubstitutionSubtable::Single(ttf_parser::gsub::SingleSubstitution::Format1 { coverage, delta }) => {
                    if coverage.get(glyph).is_some() {
                        let value = GlyphId(glyph.0.wrapping_add(delta as u16));
                        if value.0 > 0 {
                            glyphs[index] = Some(value);
                            return Ok(true);
                        }
                    }
                }
                SubstitutionSubtable::Single(ttf_parser::gsub::SingleSubstitution::Format2 { coverage, substitutes }) => {
                    if let Some(value) = coverage.get(glyph).and_then(|i| substitutes.get(i)).filter(|id| id.0 > 0) {
                        glyphs[index] = Some(value);
                        return Ok(true);
                    }
                }
                // The retained query creates a type-21 action but its token
                // dispatcher has no handler. It blocks the next lookup without
                // decomposing the glyph.
                SubstitutionSubtable::Multiple(sub) => {
                    if glyph.0 > 0 && sub.coverage.get(glyph).is_some() {
                        return Ok(true);
                    }
                }
                SubstitutionSubtable::Ligature(sub) => {
                    if let Some(set) = sub.coverage.get(glyph).and_then(|i| sub.ligature_sets.get(i)) {
                        for ligature in set {
                            let length = ligature.components.len() as usize;
                            if index + length < end && ligature.components.into_iter().enumerate().all(|(i, g)| glyphs[index + i + 1] == Some(g)) {
                                glyphs[index] = Some(ligature.glyph);
                                for slot in &mut glyphs[index + 1..=index + length] {
                                    *slot = None;
                                }
                                return Ok(true);
                            }
                        }
                    }
                }
                SubstitutionSubtable::ChainContext(ttf_parser::opentype_layout::ChainedContextLookup::Format3 { coverage, backtrack_coverages, input_coverages, lookahead_coverages, lookups }) => {
                    let inputs = input_coverages.len() as usize + 1;
                    let total = inputs + backtrack_coverages.len() as usize + lookahead_coverages.len() as usize;
                    // Every coverage in a group tests the same current glyph
                    // in the original query. Advancing here changes saved paths.
                    let ahead = glyphs.get(index + inputs).copied().flatten();
                    let behind = if index > start { glyphs[index - 1] } else { None };
                    let matches = end - start >= total
                        && end - index > lookahead_coverages.len() as usize
                        && index - start >= backtrack_coverages.len() as usize
                        && coverage.get(glyph).is_some()
                        && input_coverages.into_iter().all(|c| c.get(glyph).is_some())
                        && lookahead_coverages.into_iter().all(|c| ahead.is_some_and(|g| c.get(g).is_some()))
                        && backtrack_coverages.into_iter().all(|c| behind.is_some_and(|g| c.get(g).is_some()));
                    if !matches { continue; }
                    let mut substitutions = Vec::new();
                    for record in lookups {
                        let target = index + record.sequence_index as usize;
                        if target >= end { continue; }
                        let nested = table.lookups.get(record.lookup_list_index).ok_or("The chained font lookup is unavailable.")?;
                        for sub in nested.subtables.into_iter::<SubstitutionSubtable>() {
                            if matches!(sub, SubstitutionSubtable::Single(ttf_parser::gsub::SingleSubstitution::Format1 { .. })) {
                                return Err("Substitution type 11 is not supported in chaining substitution".into());
                            }
                        }
                        let mut proposal = glyphs.to_vec();
                        if self.substitute(table, record.lookup_list_index, &mut proposal, start, end, target, depth + 1)? && let Some(value) = proposal[target] {
                            substitutions.push(value);
                        }
                    }
                    if !substitutions.is_empty() {
                        for (offset, value) in substitutions.into_iter().enumerate() {
                            if index + offset < end { glyphs[index + offset] = Some(value); }
                        }
                        return Ok(true);
                    }
                }
                SubstitutionSubtable::ChainContext(_) => return Err("This chained font substitution format requires its compatibility implementation.".into()),
                _ => return Err("The font substitution requires its compatibility implementation.".into()),
            }
        }
        Ok(false)
    }
    pub fn kerning(&self, left: GlyphId, right: GlyphId) -> f64 {
        if let Some(table) = self.face.tables().gpos {
            let script = if table.scripts.find(Tag::from_bytes(b"DFLT")).is_some() {
                Tag::from_bytes(b"DFLT")
            } else {
                Tag::from_bytes(b"latn")
            };
            for i in feature_lookups(table, script, Tag::from_bytes(b"kern")) {
                let Some(lookup) = table.lookups.get(i) else {
                    continue;
                };
                if lookup.subtables.get::<Kind>(0).is_none_or(|k| k.0 != 2) {
                    continue;
                }
                for sub in lookup.subtables.into_iter::<PositioningSubtable>() {
                    match sub {
                        PositioningSubtable::Pair(PairAdjustment::Format1 { coverage, sets }) => {
                            if let Some((value, _)) = coverage
                                .get(left)
                                .and_then(|i| sets.get(i))
                                .and_then(|set| set.get(right))
                            {
                                return value.x_advance as f64;
                            }
                        }
                        PositioningSubtable::Pair(PairAdjustment::Format2 {
                            coverage,
                            classes,
                            matrix,
                        }) if coverage.get(left).is_some() => {
                            return matrix
                                .get((classes.0.get(left), classes.1.get(right)))
                                .map_or(0., |(v, _)| v.x_advance as f64);
                        }
                        _ => {}
                    }
                }
            }
            return 0.;
        }
        self.face
            .tables()
            .kern
            .and_then(|t| {
                t.subtables
                    .into_iter()
                    .find(|s| s.horizontal && !s.variable && !s.has_cross_stream)
            })
            .and_then(|s| s.glyphs_kerning(left, right))
            .unwrap_or(0) as f64
    }
    pub fn advance_width(&self, text: &str, size: f64) -> Result<f64> {
        let glyphs = self.layout(text, false)?;
        let scale = 1. / self.face.units_per_em() as f64 * size;
        let mut x = 0.;
        for (i, &g) in glyphs.iter().enumerate() {
            x += self.face.glyph_hor_advance(g).unwrap_or(0) as f64 * scale;
            if let Some(&next) = glyphs.get(i + 1) {
                x += self.kerning(g, next) * scale;
            }
        }
        Ok(x)
    }
    /// Measure a direct glyph query, adding tracking in output units between
    /// shaped glyphs. Sum advances in font units before scaling the line.
    pub fn tracked_width(&self, text: &str, size: f64, tracking: f64) -> Result<f64> {
        let glyphs = self.glyphs(text)?;
        let mut units = 0.;
        for (i, &g) in glyphs.iter().enumerate() {
            units += self.face.glyph_hor_advance(g).unwrap_or(0) as f64;
            if i > 0 {
                units += self.kerning(glyphs[i - 1], g);
            }
        }
        let width = units / self.units_per_em() as f64 * size
            + glyphs.len().saturating_sub(1) as f64 * tracking;
        if !width.is_finite() {
            return Err("Non-finite tracked text width.".into());
        }
        Ok(width)
    }
    /// Outline the direct glyph query used by tracked_width. Zero tracking
    /// still uses this query's ligature settings, which can differ from path.
    pub fn tracked_path(
        &self,
        text: &str,
        x: f64,
        y: f64,
        size: f64,
        tracking: f64,
    ) -> Result<Vec<Command>> {
        let commands = self.outline(text, x, y, size, Some(tracking))?;
        for command in &commands {
            let finite = match *command {
                Command::M { x, y } | Command::L { x, y } => x.is_finite() && y.is_finite(),
                Command::Q { x1, y1, x, y } => [x1, y1, x, y].into_iter().all(f64::is_finite),
                Command::C {
                    x1,
                    y1,
                    x2,
                    y2,
                    x,
                    y,
                } => [x1, y1, x2, y2, x, y].into_iter().all(f64::is_finite),
            };
            if !finite {
                return Err("Non-finite tracked outline coordinate.".into());
            }
        }
        Ok(commands)
    }
    pub fn path(&self, text: &str, x: f64, y: f64, size: f64) -> Result<Vec<Command>> {
        self.outline(text, x, y, size, None)
    }
    fn outline(
        &self,
        text: &str,
        x: f64,
        y: f64,
        size: f64,
        tracking: Option<f64>,
    ) -> Result<Vec<Command>> {
        if ![x, y, size, tracking.unwrap_or_default()]
            .iter()
            .all(|v| v.is_finite())
        {
            return Err("This lettering could not be rendered: non-finite coordinate.".into());
        }
        let glyphs = self.layout(text, tracking.is_some())?;
        let scale = 1. / self.face.units_per_em() as f64 * size;
        let mut path = Path {
            commands: vec![],
            x,
            y,
            scale,
            maximum: self.limits.max_outline_commands,
            overflow: false,
        };
        for (i, &g) in glyphs.iter().enumerate() {
            if let Some(points) =
                crate::glyph::points(&self.face, g, self.limits.max_outline_commands)?
            {
                let mut start = 0;
                for end in 0..points.len() {
                    if !points[end].last {
                        continue;
                    }
                    let contour = &points[start..=end];
                    let last = contour.last().unwrap();
                    let first = &contour[0];
                    let current = if last.on {
                        *last
                    } else if first.on {
                        *first
                    } else {
                        crate::glyph::Point {
                            x: (last.x + first.x) * 0.5,
                            y: (last.y + first.y) * 0.5,
                            ..*last
                        }
                    };
                    let (origin_x, origin_y) = (path.x, path.y);
                    let transform =
                        |p: crate::glyph::Point| (origin_x + p.x * scale, origin_y + -p.y * scale);
                    let (x, y) = transform(current);
                    path.push(Command::M { x, y });
                    for i in 0..contour.len() {
                        let current = contour[i];
                        let next = contour[(i + 1) % contour.len()];
                        let (x, y) = transform(current);
                        if current.on {
                            path.push(Command::L { x, y });
                        } else {
                            let end = if next.on {
                                next
                            } else {
                                crate::glyph::Point {
                                    x: (current.x + next.x) * 0.5,
                                    y: (current.y + next.y) * 0.5,
                                    ..next
                                }
                            };
                            let (ex, ey) = transform(end);
                            path.push(Command::Q {
                                x1: x,
                                y1: y,
                                x: ex,
                                y: ey,
                            });
                        }
                    }
                    start = end + 1;
                }
            } else {
                self.face.outline_glyph(g, &mut path);
            }
            if path.overflow {
                return Err("Font outlines exceed their execution budget.".into());
            }
            let advance = self.face.glyph_hor_advance(g).unwrap_or(0) as f64;
            if let Some(spacing) = tracking {
                // Retain the original evaluation order for individually
                // positioned glyphs, including decimal half cases.
                let em = self.units_per_em() as f64;
                if let Some(&next) = glyphs.get(i + 1) {
                    path.x += advance / em * size + spacing;
                    path.x += self.kerning(g, next) / em * size;
                    if !path.x.is_finite() {
                        return Err("Non-finite tracked glyph position.".into());
                    }
                }
            } else {
                path.x += advance * scale;
                if let Some(&next) = glyphs.get(i + 1) {
                    path.x += self.kerning(g, next) * scale;
                }
            }
        }
        Ok(path.commands)
    }
}

fn arabic(c: char) -> bool {
    matches!(c as u32,0x600..=0x65f|0x66a..=0x6d2|0x6fa..=0x6ff)
}
fn tashkeel(c: char) -> bool {
    matches!(c as u32,0x600..=0x605|0x60c..=0x60e|0x610..=0x61b|0x61e|0x64b..=0x65f|0x670|0x6d6..=0x6dc|0x6df..=0x6e4|0x6e7|0x6e8|0x6ea..=0x6ed)
}
fn variation(c: char) -> bool {
    matches!(c as u32,6155..=6157|65024..=65039|917760..=917999)
}
