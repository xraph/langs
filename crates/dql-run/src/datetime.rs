//! Strict RFC 3339 timestamp parser returning [`DateTimeValue`].

use std::sync::Arc;

use dql_lang::{DqlError, ErrorKind, Place};
use dtl_lang::DateTimeValue;

use crate::tenant::static_error_at;

const MIN_EPOCH_SECS: i64 = -62_135_596_800;
const MAX_EPOCH_SECS: i64 = 253_402_300_799;
const SECS_PER_DAY: i64 = 86_400;
const DIGIT_INDEXES: [usize; 14] = [0, 1, 2, 3, 5, 6, 8, 9, 11, 12, 14, 15, 17, 18];

/// Parses a strict RFC 3339 timestamp into a [`DateTimeValue`].
#[allow(
    clippy::result_large_err,
    reason = "public API specified by brief 2.10 returns DqlError directly"
)]
pub fn parse_rfc3339(text: &str, place: Place) -> Result<DateTimeValue, DqlError> {
    parse_rfc3339_bytes(text.as_bytes()).ok_or_else(|| {
        static_error_at(
            ErrorKind::BadTime,
            "invalid RFC 3339 timestamp",
            Some(place),
        )
    })
}

fn parse_rfc3339_bytes(bytes: &[u8]) -> Option<DateTimeValue> {
    if bytes.len() < 20
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || !matches!(bytes[10], b'T' | b't')
        || bytes[13] != b':'
        || bytes[16] != b':'
        || !DIGIT_INDEXES.iter().all(|&idx| bytes[idx].is_ascii_digit())
    {
        return None;
    }

    let year = read_ascii_uint(&bytes[0..4]);
    let month = read_ascii_uint(&bytes[5..7]);
    let day = read_ascii_uint(&bytes[8..10]);
    let hour = read_ascii_uint(&bytes[11..13]);
    let minute = read_ascii_uint(&bytes[14..16]);
    let second = read_ascii_uint(&bytes[17..19]);

    let max_day = days_in_month(year, month)?;
    if year == 0 || day == 0 || day > max_day || hour > 23 || minute > 59 || second > 59 {
        return None;
    }

    let mut pos = 19;
    let mut nanos = 0_u32;
    if bytes[pos] == b'.' {
        pos += 1;
        let frac_start = pos;
        let mut scale = 1_000_000_000_u32;
        while pos < bytes.len() && bytes[pos].is_ascii_digit() {
            if pos - frac_start >= 9 {
                return None;
            }
            scale /= 10;
            nanos += u32::from(bytes[pos] - b'0') * scale;
            pos += 1;
        }
        if pos == frac_start {
            return None;
        }
    }

    let (offset_secs, zone) = match &bytes[pos..] {
        [b'Z' | b'z'] => (0_i32, Some(Arc::from("UTC"))),
        [
            sign @ (b'+' | b'-'),
            oh0 @ b'0'..=b'9',
            oh1 @ b'0'..=b'9',
            b':',
            om0 @ b'0'..=b'9',
            om1 @ b'0'..=b'9',
        ] => {
            let off_h = read_ascii_uint(&[*oh0, *oh1]);
            let off_m = read_ascii_uint(&[*om0, *om1]);
            if off_h > 23 || off_m > 59 {
                return None;
            }
            let mag = (off_h * 3_600 + off_m * 60).cast_signed();
            let offset = if *sign == b'-' { -mag } else { mag };
            (offset, None)
        }
        _ => return None,
    };

    let days = days_from_civil(year, month, day);
    let local_secs =
        days * SECS_PER_DAY + i64::from(hour) * 3_600 + i64::from(minute) * 60 + i64::from(second);
    let epoch_secs = local_secs - i64::from(offset_secs);
    if !(MIN_EPOCH_SECS..=MAX_EPOCH_SECS).contains(&epoch_secs) {
        return None;
    }

    Some(DateTimeValue {
        epoch_secs,
        nanos,
        offset_secs,
        zone,
    })
}

fn read_ascii_uint(bytes: &[u8]) -> u32 {
    bytes
        .iter()
        .fold(0_u32, |acc, &b| acc * 10 + u32::from(b - b'0'))
}

const fn days_in_month(year: u32, month: u32) -> Option<u32> {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => Some(31),
        4 | 6 | 9 | 11 => Some(30),
        2 => {
            let is_leap =
                (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400);
            Some(if is_leap { 29 } else { 28 })
        }
        _ => None,
    }
}

fn days_from_civil(year: u32, month: u32, day: u32) -> i64 {
    let y = i64::from(year) - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m = i64::from(month);
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}
