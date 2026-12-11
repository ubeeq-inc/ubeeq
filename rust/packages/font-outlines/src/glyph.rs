//! TrueType contour points in their original order, including composite
//! transforms. Keep f64 arithmetic and point order used by opentype.js; a
//! standards-equivalent alternate contour start changes the saved SVG paths.
//! See LICENSE.Opentype for the retained parser/layout algorithm attribution.
use crate::font::Result;
use ttf_parser::{Face, GlyphId, Tag};
#[derive(Clone, Copy)]
pub(crate) struct Point {
    pub x: f64,
    pub y: f64,
    pub on: bool,
    pub last: bool,
}
struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}
impl Reader<'_> {
    fn byte(&mut self) -> Result<u8> {
        let v = self
            .data
            .get(self.at)
            .copied()
            .ok_or("The font contour is truncated.")?;
        self.at += 1;
        Ok(v)
    }
    fn word(&mut self) -> Result<u16> {
        Ok(u16::from_be_bytes([self.byte()?, self.byte()?]))
    }
    fn signed(&mut self) -> Result<i16> {
        Ok(self.word()? as i16)
    }
    fn fixed(&mut self) -> Result<f64> {
        Ok(self.signed()? as f64 / 16384.)
    }
}
fn offset(data: &[u8], index: usize, wide: bool) -> Result<usize> {
    let mut reader = Reader {
        data,
        at: index * if wide { 4 } else { 2 },
    };
    Ok(if wide {
        ((reader.word()? as u32) << 16 | reader.word()? as u32) as usize
    } else {
        reader.word()? as usize * 2
    })
}
pub(crate) fn points(face: &Face<'_>, id: GlyphId, maximum: usize) -> Result<Option<Vec<Point>>> {
    if face.raw_face().table(Tag::from_bytes(b"glyf")).is_none() {
        return Ok(None);
    }
    let mut seen = vec![];
    load(face, id, maximum, &mut seen).map(Some)
}
fn load(
    face: &Face<'_>,
    id: GlyphId,
    maximum: usize,
    seen: &mut Vec<GlyphId>,
) -> Result<Vec<Point>> {
    if seen.len() >= 64 || seen.contains(&id) {
        return Err("The font contains a cyclic or excessively nested component.".into());
    }
    let raw = face.raw_face();
    let head = raw
        .table(Tag::from_bytes(b"head"))
        .ok_or("The font head is unavailable.")?;
    let wide = Reader { data: head, at: 50 }.signed()? != 0;
    let locations = raw
        .table(Tag::from_bytes(b"loca"))
        .ok_or("The font contour locations are unavailable.")?;
    let data = raw
        .table(Tag::from_bytes(b"glyf"))
        .ok_or("The font contours are unavailable.")?;
    let start = offset(locations, id.0 as usize, wide)?;
    let end = offset(locations, id.0 as usize + 1, wide)?;
    if start == end {
        return Ok(vec![]);
    }
    let data = data
        .get(start..end)
        .ok_or("The font contour range is invalid.")?;
    let mut r = Reader { data, at: 0 };
    let contours = r.signed()?;
    r.at = 10;
    if contours >= 0 {
        let mut ends = Vec::with_capacity(contours as usize);
        for _ in 0..contours {
            ends.push(r.word()? as usize);
        }
        let count = ends.last().map_or(0, |v| v + 1);
        if count > maximum {
            return Err("Font contours exceed their execution budget.".into());
        }
        if count == 0 {
            return Ok(vec![]);
        }
        let instructions = r.word()? as usize;
        r.at =
            r.at.checked_add(instructions)
                .ok_or("The font instruction range is invalid.")?;
        let mut flags = Vec::with_capacity(count);
        while flags.len() < count {
            let flag = r.byte()?;
            flags.push(flag);
            if flag & 8 != 0 {
                let n = r.byte()? as usize;
                if flags.len() + n > count {
                    return Err("The font repeats too many contour flags.".into());
                }
                flags.extend(std::iter::repeat_n(flag, n));
            }
        }
        let mut x = 0.;
        let mut points = Vec::with_capacity(count);
        for (i, &flag) in flags.iter().enumerate() {
            x += if flag & 2 != 0 {
                let v = r.byte()? as f64;
                if flag & 16 != 0 { v } else { -v }
            } else if flag & 16 != 0 {
                0.
            } else {
                r.signed()? as f64
            };
            points.push(Point {
                x,
                y: 0.,
                on: flag & 1 != 0,
                last: ends.binary_search(&i).is_ok(),
            });
        }
        let mut y = 0.;
        for (p, &flag) in points.iter_mut().zip(&flags) {
            y += if flag & 4 != 0 {
                let v = r.byte()? as f64;
                if flag & 32 != 0 { v } else { -v }
            } else if flag & 32 != 0 {
                0.
            } else {
                r.signed()? as f64
            };
            p.y = y;
        }
        return Ok(points);
    }
    seen.push(id);
    let mut points: Vec<Point> = vec![];
    loop {
        let flags = r.word()?;
        let child = GlyphId(r.word()?);
        let (a, b) = if flags & 1 != 0 {
            let (a, b) = (r.word()?, r.word()?);
            if flags & 2 != 0 {
                (a as i16 as i32, b as i16 as i32)
            } else {
                (a as i32, b as i32)
            }
        } else {
            let (a, b) = (r.byte()?, r.byte()?);
            if flags & 2 != 0 {
                (a as i8 as i32, b as i8 as i32)
            } else {
                (a as i32, b as i32)
            }
        };
        let (mut xx, mut xy, mut yx, mut yy) = (1., 0., 0., 1.);
        if flags & 8 != 0 {
            xx = r.fixed()?;
            yy = xx;
        } else if flags & 64 != 0 {
            xx = r.fixed()?;
            yy = r.fixed()?;
        } else if flags & 128 != 0 {
            xx = r.fixed()?;
            yx = r.fixed()?;
            xy = r.fixed()?;
            yy = r.fixed()?;
        }
        let child = load(face, child, maximum, seen)?;
        if points.len() + child.len() > maximum {
            return Err("Font contours exceed their execution budget.".into());
        }
        let (dx, dy) = if flags & 2 != 0 {
            (a as f64, b as f64)
        } else {
            let first = points
                .get(a as usize)
                .ok_or("The font component parent point is unavailable.")?;
            let second = child
                .get(b as usize)
                .ok_or("The font component matching point is unavailable.")?;
            (
                first.x - (xx * second.x + xy * second.y),
                first.y - (yx * second.x + yy * second.y),
            )
        };
        points.extend(child.into_iter().map(|p| Point {
            x: xx * p.x + xy * p.y + dx,
            y: yx * p.x + yy * p.y + dy,
            ..p
        }));
        if flags & 32 == 0 {
            break;
        }
    }
    seen.pop();
    Ok(points)
}
