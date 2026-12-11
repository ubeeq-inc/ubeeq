//! SVG coordinate spelling compatible with Number(value.toFixed(digits)).
//! Use the exact binary fraction; multiplying and rounding an f64 introduces
//! a second rounding step that changes decimal half cases.
pub fn coordinate(value: f64, digits: u8) -> Option<String> {
    let rounded = fixed(value, digits)?.parse::<f64>().ok()?;
    Some(if rounded == 0. {
        "0".into()
    } else {
        ryu_js::Buffer::new().format_finite(rounded).into()
    })
}
/// Exact ECMAScript Number.prototype.toFixed for zero through nine digits.
pub fn fixed(value: f64, digits: u8) -> Option<String> {
    if !value.is_finite() || digits > 9 {
        return None;
    }
    let mut buffer = ryu_js::Buffer::new();
    if value.abs() >= 1e21 {
        return Some(buffer.format_finite(value).into());
    }
    let negative = value < 0.;
    let bits = value.abs().to_bits();
    let encoded = ((bits >> 52) & 0x7ff) as i32;
    let mantissa = if encoded == 0 {
        bits & ((1 << 52) - 1)
    } else {
        (bits & ((1 << 52) - 1)) | (1 << 52)
    };
    let exponent = if encoded == 0 {
        -1074
    } else {
        encoded - 1023 - 52
    };
    let numerator = (mantissa as u128) * 10u128.pow(digits as u32);
    let rounded = if exponent >= 0 {
        numerator.checked_shl(exponent as u32)?
    } else {
        let shift = (-exponent) as u32;
        if shift >= 128 {
            0
        } else {
            let divisor = 1u128 << shift;
            numerator / divisor + u128::from(numerator % divisor >= divisor / 2)
        }
    };
    let mut decimal = rounded.to_string();
    if digits > 0 {
        let count = digits as usize;
        if decimal.len() <= count {
            decimal = format!("{}{}", "0".repeat(count + 1 - decimal.len()), decimal);
        }
        decimal.insert(decimal.len() - count, '.');
    }
    if negative {
        decimal.insert(0, '-');
    }
    Some(decimal)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_binary_halves_and_negative_zero_keep_ecmascript_rounding() {
        assert_eq!(coordinate(0.0625, 3).as_deref(), Some("0.063"));
        assert_eq!(coordinate(-0.0625, 3).as_deref(), Some("-0.063"));
        assert_eq!(coordinate(1.005, 2).as_deref(), Some("1"));
        assert_eq!(coordinate(-0.0001, 3).as_deref(), Some("0"));
        assert_eq!(coordinate(1e21, 3).as_deref(), Some("1e+21"));
        assert_eq!(coordinate(f64::NAN, 3), None);
        assert_eq!(fixed(-0., 1).as_deref(), Some("0.0"));
        assert_eq!(fixed(-0.0001, 1).as_deref(), Some("-0.0"));
    }
}
