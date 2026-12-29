//! Resilient optical camera EXIF parser backed by `kamadak-exif` (`REQ-TYPE-001`, `REQ-BLUR-003`, `REQ-SHOT-001`).

use std::io::{BufRead, Cursor, Seek};

use exif::{Exif, Field, In, Reader, Tag, Value};

use crate::model::CameraExif;

/// Parses optical camera EXIF metadata from an in-memory image container (`JPEG`, `PNG`, `WebP`, `TIFF`).
///
/// Resilience invariant: missing, unsupported, or corrupted EXIF headers gracefully return `None`
/// and never panic or abort a gallery scan.
pub fn parse_camera_exif_from_bytes(bytes: &[u8]) -> Option<CameraExif> {
    if bytes.is_empty() {
        return None;
    }
    let mut cursor = Cursor::new(bytes);
    parse_camera_exif_from_reader(&mut cursor)
}

/// Parses optical camera EXIF metadata from any buffered seekable stream.
///
/// Resilience invariant: missing, unsupported, or corrupted EXIF headers gracefully return `None`
/// and never panic or abort a gallery scan.
pub fn parse_camera_exif_from_reader<R: BufRead + Seek>(reader: &mut R) -> Option<CameraExif> {
    let parsed = Reader::new()
        .continue_on_error(true)
        .read_from_container(reader)
        .or_else(|err| err.distill_partial_result(|_| {}))
        .ok()?;

    extract_camera_exif(&parsed)
}

fn find_field(exif: &Exif, tag: Tag) -> Option<&Field> {
    exif.get_field(tag, In::PRIMARY)
        .or_else(|| exif.fields().find(|f| f.tag == tag))
}

fn extract_ascii(exif: &Exif, tag: Tag) -> Option<String> {
    let field = find_field(exif, tag)?;
    let Value::Ascii(ref chunks) = field.value else {
        return None;
    };
    for chunk in chunks {
        if let Ok(raw) = std::str::from_utf8(chunk) {
            let trimmed = raw.trim_matches(['\0', ' ', '\t', '\r', '\n']);
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

fn extract_rational(exif: &Exif, tag: Tag) -> Option<(u32, u32)> {
    let field = find_field(exif, tag)?;
    let Value::Rational(ref vals) = field.value else {
        return None;
    };
    let first = vals.first()?;
    if first.num > 0 && first.denom > 0 {
        Some((first.num, first.denom))
    } else {
        None
    }
}

fn extract_camera_exif(exif: &Exif) -> Option<CameraExif> {
    let make = extract_ascii(exif, Tag::Make);
    let model = extract_ascii(exif, Tag::Model);

    let captured_at_unix_secs = extract_ascii(exif, Tag::DateTimeOriginal)
        .or_else(|| extract_ascii(exif, Tag::DateTime))
        .and_then(|dt| parse_exif_datetime_unix(dt.as_bytes()));

    let exposure_time_num_den = extract_rational(exif, Tag::ExposureTime);

    let f_number_tenths = extract_rational(exif, Tag::FNumber).and_then(|(num, den)| {
        let tenths = ((f64::from(num) / f64::from(den)) * 10.0).round();
        if (1.0..=f64::from(u16::MAX)).contains(&tenths) {
            Some(tenths as u16)
        } else {
            None
        }
    });

    let iso = find_field(exif, Tag::PhotographicSensitivity)
        .or_else(|| find_field(exif, Tag::ISOSpeed))
        .and_then(|f| f.value.get_uint(0))
        .filter(|&v| v > 0);

    let flash_fired = find_field(exif, Tag::Flash)
        .and_then(|f| f.value.get_uint(0))
        .map(|v| (v & 0x01) != 0);

    let orientation = find_field(exif, Tag::Orientation)
        .and_then(|f| f.value.get_uint(0))
        .and_then(|v| u16::try_from(v).ok())
        .filter(|&v| (1..=8).contains(&v));

    let out = CameraExif {
        make,
        model,
        captured_at_unix_secs,
        exposure_time_num_den,
        f_number_tenths,
        iso,
        flash_fired,
        orientation,
    };

    if out == CameraExif::default() {
        None
    } else {
        Some(out)
    }
}

fn parse_exif_datetime_unix(raw: &[u8]) -> Option<u64> {
    let s = std::str::from_utf8(raw).ok()?.trim_matches(['\0', ' ']);
    if s.len() < 19 {
        return None;
    }
    let year: i64 = s.get(0..4)?.parse().ok()?;
    let month: u32 = s.get(5..7)?.parse().ok()?;
    let day: u32 = s.get(8..10)?.parse().ok()?;
    let hour: u64 = s.get(11..13)?.parse().ok()?;
    let minute: u64 = s.get(14..16)?.parse().ok()?;
    let second: u64 = s.get(17..19)?.parse().ok()?;

    if !(1970..=9999).contains(&year)
        || !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }

    let days = days_from_civil(year, month, day);
    if days < 0 {
        return None;
    }

    Some((days as u64) * 86_400 + hour * 3_600 + minute * 60 + second.min(59))
}

const fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = year - if month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = month as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + (day as u64) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + (doe as i64) - 719_468
}
