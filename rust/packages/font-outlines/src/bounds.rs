//! Measure a laid-out glyph run in output coordinates, before path rounding.
//! Quadratic conversion and extrema follow the opentype.js 2.0.0 bounding
//! box algorithm. See LICENSE.Opentype.
use crate::font::{Command, Result};

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Bounds {
    pub x1: f64,
    pub y1: f64,
    pub x2: f64,
    pub y2: f64,
}

#[derive(Default)]
struct Axis(Option<(f64, f64)>);

fn finite(value: f64) -> Result<f64> {
    value
        .is_finite()
        .then_some(value)
        .ok_or_else(|| "Non-finite outline bounds".into())
}
impl Axis {
    fn include(&mut self, v: f64) -> Result<()> {
        finite(v)?;
        let (lo, hi) = self.0.unwrap_or((v, v));
        self.0 = Some((lo.min(v), hi.max(v)));
        Ok(())
    }

    // The extrema occur at the endpoints or at interior roots of the
    // derivative. Treat a degenerate cubic as a quadratic or a line.
    fn cubic(&mut self, p: f64, q: f64, r: f64, s: f64) -> Result<()> {
        self.include(p)?;
        self.include(s)?;
        let a = finite(-3. * p + 9. * q - 9. * r + 3. * s)?;
        let b = finite(6. * p - 12. * q + 6. * r)?;
        let c = finite(3. * q - 3. * p)?;
        let mut test = |t: f64| -> Result<()> {
            if t > 0. && t < 1. {
                let u = 1. - t;
                let point =
                    u.powf(3.) * p + 3. * (u * u) * t * q + 3. * u * (t * t) * r + t.powf(3.) * s;
                self.include(point)?;
            }
            Ok(())
        };
        if a == 0. {
            if b != 0. {
                test(-c / b)?;
            }
        } else {
            let discriminant = finite(b * b - 4. * c * a)?;
            if discriminant >= 0. {
                let root = discriminant.sqrt();
                test((-b + root) / (2. * a))?;
                test((-b - root) / (2. * a))?;
            }
        }
        Ok(())
    }
    fn quadratic(&mut self, p: f64, q: f64, s: f64) -> Result<()> {
        let first = p + (2. / 3.) * (q - p);
        self.cubic(p, first, first + (1. / 3.) * (s - p), s)
    }
}

/// Find the tight geometric bounds of a glyph path in constant auxiliary
/// space. An empty path is a point at the origin. Strokes, shadows and
/// other presentation effects are the caller's responsibility.
pub fn path(commands: &[Command]) -> Result<Bounds> {
    let (mut horizontal, mut vertical) = (Axis::default(), Axis::default());
    let (mut px, mut py) = (0., 0.);
    for command in commands {
        (px, py) = match *command {
            Command::M { x, y } | Command::L { x, y } => {
                horizontal.include(x)?;
                vertical.include(y)?;
                (x, y)
            }
            Command::Q { x1, y1, x, y } => {
                horizontal.quadratic(px, x1, x)?;
                vertical.quadratic(py, y1, y)?;
                (x, y)
            }
            Command::C {
                x1,
                y1,
                x2,
                y2,
                x,
                y,
            } => {
                horizontal.cubic(px, x1, x2, x)?;
                vertical.cubic(py, y1, y2, y)?;
                (x, y)
            }
        };
    }
    let (x1, x2) = horizontal.0.unwrap_or_default();
    let (y1, y2) = vertical.0.unwrap_or_default();
    Ok(Bounds { x1, y1, x2, y2 })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::font::Command::*;

    #[test]
    fn empty_and_disconnected_paths_do_not_acquire_spurious_ink() {
        assert_eq!(path(&[]).unwrap(), Bounds::default());
        assert_eq!(
            path(&[
                M { x: -7., y: 3. },
                L { x: -2., y: 10. },
                M { x: -3., y: 12. }
            ])
            .unwrap(),
            Bounds {
                x1: -7.,
                y1: 3.,
                x2: -2.,
                y2: 12.
            }
        );
    }

    #[test]
    fn quadratic_peak_is_inside_the_control_polygon() {
        let b = path(&[
            M { x: 1., y: 4. },
            Q {
                x1: 4.,
                y1: -8.,
                x: 7.,
                y: 4.,
            },
        ])
        .unwrap();
        assert_eq!(
            b,
            Bounds {
                x1: 1.,
                y1: -2.,
                x2: 7.,
                y2: 4.
            }
        );
    }

    #[test]
    fn cubic_has_distinct_interior_minimum_and_maximum() {
        let b = path(&[
            M { x: 0., y: 0. },
            C {
                x1: 3.,
                y1: 1.,
                x2: 6.,
                y2: -1.,
                x: 9.,
                y: 0.,
            },
        ])
        .unwrap();
        assert_eq!((b.x1, b.x2), (0., 9.));
        let peak = 3.0f64.sqrt() / 6.;
        assert!((b.y1 + peak).abs() < 1e-14 && (b.y2 - peak).abs() < 1e-14);
    }

    #[test]
    fn linear_derivative_and_translation_are_measured_before_rounding() {
        let b = path(&[
            M { x: 8.0001, y: 1. },
            C {
                x1: 8.0001,
                y1: 9.,
                x2: 8.0001,
                y2: 9.,
                x: 8.0001,
                y: 1.,
            },
        ])
        .unwrap();
        assert!((b.x1 - 8.0001).abs() < 1e-12 && (b.x2 - 8.0001).abs() < 1e-12);
        assert_eq!((b.y1, b.y2), (1., 7.));
    }

    #[test]
    fn non_finite_values_and_curve_overflow_fail_closed() {
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(path(&[M { x: value, y: 0. }]).is_err());
            assert!(
                path(&[Q {
                    x1: 0.,
                    y1: value,
                    x: 1.,
                    y: 2.
                }])
                .is_err()
            );
        }
        assert!(
            path(&[C {
                x1: f64::MAX,
                y1: 2.,
                x2: 4.,
                y2: 3.,
                x: 0.,
                y: 2.
            }])
            .is_err()
        );
    }
}
