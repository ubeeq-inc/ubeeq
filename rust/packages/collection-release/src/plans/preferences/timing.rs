//! Validate the saved civil time and its occurrence without consulting
//! the machine's local time zone or scheduling delivery.
use super::super::{MAX, PlanError, Result, at, fail, invalid};
use jiff::{
    civil::DateTime,
    tz::{AmbiguousOffset, TimeZone},
};
use serde_json::Value;

const ZONE: PlanError = invalid("Choose a valid IANA scheduling time zone.");
const GAP: PlanError =
    invalid("This local time does not exist because the clock moves forward. Choose another time.");
const LOCAL: PlanError = invalid("Enter a valid local date and time.");
const OFFSET: PlanError = invalid("The chosen UTC offset does not match this local time and zone.");

fn zone(value: &Value) -> Result<TimeZone> {
    let name = value["timeZone"]
        .as_str()
        .filter(|name| !name.is_empty() && !name.starts_with(['+', '-']))
        .ok_or(ZONE)?;
    TimeZone::get(name).map_err(|_| ZONE)
}

fn civil(value: &Value) -> Result<()> {
    let raw = value["localDateTime"]
        .as_str()
        .filter(|s| {
            s.len() == 19
                && s.bytes().enumerate().all(|(i, b)| match i {
                    4 | 7 => b == b'-',
                    10 => b == b'T',
                    13 | 16 => b == b':',
                    _ => b.is_ascii_digit(),
                })
        })
        .ok_or(invalid("Enter a local date and time including seconds."))?;
    if &raw[17..] == "60" {
        return Err(LOCAL);
    }
    let date = raw.parse::<DateTime>().map_err(|_| LOCAL)?;
    let zone = zone(value)?;
    let offsets = zone.to_ambiguous_timestamp(date).offset();

    let occurrence = || {
        Ok(match value.get("occurrence") {
            None => None,
            Some(v) if v == "earlier" => Some(false),
            Some(v) if v == "later" => Some(true),
            _ => return Err(invalid("Choose the earlier or later occurrence.")),
        })
    };
    let supplied = value.get("offsetMinutes");
    let accepts = |offset: jiff::tz::Offset| {
        supplied.is_none_or(|n| n.as_f64() == Some(f64::from(offset.seconds()) / 60.0))
    };
    let offset = match offsets {
        AmbiguousOffset::Unambiguous { offset } => {
            occurrence()?;
            offset
        }
        AmbiguousOffset::Gap { .. } => return Err(GAP),
        AmbiguousOffset::Fold { before, after } => match occurrence()? {
            Some(true) => after,
            Some(false) => before,
            None if supplied.is_none() => {
                return Err(fail(
                    "REVIEW_REQUIRED",
                    "This local time occurs twice. Choose the earlier or later occurrence.",
                ));
            }
            None if accepts(before) => before,
            None => after,
        },
    };
    if !accepts(offset) {
        return Err(OFFSET);
    }
    let selected = offset.to_timestamp(date).map_err(|_| LOCAL)?;
    let saved = at(&value["instant"])?;
    if saved.unix_timestamp_nanos() != i128::from(selected.as_millisecond()) * 1_000_000 {
        return Err(invalid(
            "The saved instant does not match the chosen local time and offset.",
        ));
    }
    Ok(())
}

pub(super) fn validate(value: &Value) -> Result<()> {
    match value["mode"].as_str() {
        Some("at_time") => civil(&value["civilTime"]),
        Some(mode @ ("after_publication" | "delay_after_publication" | "delay_after_parent")) => {
            zone(value)?;
            if mode != "after_publication"
                && !value["durationMs"].as_u64().is_some_and(|n| n <= MAX)
            {
                return Err(invalid(
                    "Use a nonnegative elapsed duration; one day is 24 hours.",
                ));
            }
            Ok(())
        }
        _ => Err(invalid("Choose a supported timing mode.")),
    }
}
