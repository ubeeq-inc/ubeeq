use crate::LocalTime;
/// The Unix process's configured timezone. Do not mutate TZ concurrently with
/// a running host. Its timezone database must match the host being qualified.
pub struct SystemLocalTime;
// time_t and tm_gmtoff have different widths on supported Unix ABIs. Retain
// checked conversion even when the current 64-bit target makes it redundant.
#[allow(clippy::useless_conversion, clippy::unnecessary_cast)]
fn offset(seconds: i64) -> Option<i64> {
    let seconds: libc::time_t = seconds.try_into().ok()?;
    let mut result = std::mem::MaybeUninit::<libc::tm>::uninit();
    // localtime_r writes only this caller-owned buffer and does not return a
    // shared tm. The timestamp remains alive through the call.
    let pointer = unsafe { libc::localtime_r(&seconds, result.as_mut_ptr()) };
    if pointer.is_null() {
        return None;
    }
    Some(unsafe { result.assume_init() }.tm_gmtoff as i64)
}
impl LocalTime for SystemLocalTime {
    fn to_utc_millis(&self, wall: f64) -> Option<f64> {
        let seconds = (wall / 1000.).floor() as i64;
        let mut offsets = Vec::new();
        for day in [-2, -1, 0, 1, 2] {
            let value = offset(seconds + day * 86400)?;
            if !offsets.contains(&value) {
                offsets.push(value);
            }
        }
        let mut exact: Option<f64> = None;
        let mut after_gap: Option<f64> = None;
        for value in offsets {
            let utc = wall - value as f64 * 1000.;
            let actual = offset((utc / 1000.).floor() as i64)?;
            if utc + actual as f64 * 1000. == wall {
                exact = Some(exact.map_or(utc, |prior| prior.min(utc)));
            } else {
                after_gap = Some(after_gap.map_or(utc, |prior| prior.max(utc)));
            }
        }
        exact.or(after_gap)
    }
}
