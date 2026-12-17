//! Values as exports write them, normalized to the XML Schema forms a store
//! compares.
//!
//! A record holds strings. A consumer stating a field under a typed
//! property needs the value in the type's lexical form: `20230917082215`
//! is how a media asset manager writes a date-time, and a store reading it
//! as an `xsd:dateTime` either refuses it or sorts it as a string among
//! dates. These functions normalize what they recognise and refuse the
//! rest, so the consumer can state a value that does not fit as written and
//! say so.

const XSD: &str = "http://www.w3.org/2001/XMLSchema#";

/// A date or a date and time in ISO 8601, from the forms exports write.
///
/// `20230917082215` and `20230917` are how a media asset manager stores
/// them, and `2023-09-17 08:22:15` how a database prints them. An ISO value
/// is kept as written, its fraction and zone included.
///
/// The date is a day of the calendar (`20230230` is none, and 29 February
/// is one in a leap year only), the time a time of the clock (hours below
/// 24, minutes and seconds below 60: XML Schema has no leap second, and
/// its `24:00:00`, the end of a day, is refused too: an export writes the
/// next day's `00:00:00`, and the two would not compare equal), and
/// what follows the seconds a fraction and a zone (`Z`, `+02:00`) and
/// nothing else. Anything else is no moment.
pub fn moment(value: &str) -> Option<String> {
    let v = value.trim();
    let b = v.as_bytes();
    if b.len() == 8 && b.iter().all(u8::is_ascii_digit) {
        return date(&b[..4], &b[4..6], &b[6..8]);
    }
    if b.len() == 14 && b.iter().all(u8::is_ascii_digit) {
        let day = date(&b[..4], &b[4..6], &b[6..8])?;
        let time = time(&b[8..10], &b[10..12], &b[12..14])?;
        return Some(format!("{day}T{time}"));
    }
    // ISO already, or ISO with a space where the `T` goes.
    if b.len() >= 10 && b[4] == b'-' && b[7] == b'-' {
        let day = date(&b[..4], &b[5..7], &b[8..10])?;
        // The ten bytes are ASCII, so the rest starts on a character.
        let rest = &v[10..];
        if rest.is_empty() {
            return Some(day);
        }
        let clock = rest.strip_prefix(['T', ' '])?;
        // At its length: the clock is as long as the value wrote it.
        return iso_clock(clock).then(|| [day.as_str(), "T", clock].concat());
    }
    None
}

/// `YYYY-MM-DD` from its parts, when they name a day of the calendar.
fn date(y: &[u8], m: &[u8], d: &[u8]) -> Option<String> {
    let year = number(y)?;
    let (month, day) = (number(m)?, number(d)?);
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    (y.len() == 4 && m.len() == 2 && d.len() == 2 && (1..=days).contains(&day))
        .then(|| format!("{year:04}-{month:02}-{day:02}"))
}

/// `hh:mm:ss` from its parts, when they name a time of the clock.
fn time(h: &[u8], m: &[u8], s: &[u8]) -> Option<String> {
    let (hh, mm, ss) = (number(h)?, number(m)?, number(s)?);
    (h.len() == 2 && m.len() == 2 && s.len() == 2 && hh < 24 && mm < 60 && ss < 60)
        .then(|| format!("{hh:02}:{mm:02}:{ss:02}"))
}

/// The number a run of ASCII digits writes; `None` for anything else.
fn number(digits: &[u8]) -> Option<u32> {
    if digits.is_empty() || digits.len() > 9 || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    Some(digits.iter().fold(0, |n, d| n * 10 + u32::from(d - b'0')))
}

/// Whether `clock` is an ISO time of day: `hh:mm:ss`, then a fraction of
/// a second (`.` and digits) and a zone (`Z` or `±hh:mm`, at most 14
/// hours off), each optional.
fn iso_clock(clock: &str) -> bool {
    let b = clock.as_bytes();
    if b.len() < 8 || b[2] != b':' || b[5] != b':' {
        return false;
    }
    if time(&b[..2], &b[3..5], &b[6..8]).is_none() {
        return false;
    }
    let mut rest = &b[8..];
    if let Some(fraction) = rest.strip_prefix(b".") {
        let digits = fraction.iter().take_while(|c| c.is_ascii_digit()).count();
        if digits == 0 {
            return false;
        }
        rest = &fraction[digits..];
    }
    match rest {
        [] | [b'Z'] => true,
        [b'+' | b'-', h @ .., b':', m1, m2] if h.len() == 2 => {
            match (number(h), number(&[*m1, *m2])) {
                (Some(hh), Some(mm)) => mm < 60 && (hh < 14 || (hh == 14 && mm == 0)),
                _ => false,
            }
        }
        _ => false,
    }
}

/// A time of day in ISO 8601, from `183000` or from ISO itself, its
/// fraction and zone kept as written.
fn clock(value: &str) -> Option<String> {
    let v = value.trim();
    let b = v.as_bytes();
    if b.len() == 6 && b.iter().all(u8::is_ascii_digit) {
        return time(&b[..2], &b[2..4], &b[4..6]);
    }
    iso_clock(v).then(|| v.to_string())
}

/// An integer as XML Schema writes it, `[+-]?digits`, in its canonical
/// form: no `+`, no leading zeros, no negative zero.
fn integer(v: &str) -> Option<String> {
    let (negative, digits) = match v.as_bytes().first()? {
        b'-' => (true, &v[1..]),
        b'+' => (false, &v[1..]),
        _ => (false, v),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let digits = digits.trim_start_matches('0');
    Some(match (digits.is_empty(), negative) {
        (true, _) => "0".to_string(),
        (false, true) => format!("-{digits}"),
        (false, false) => digits.to_string(),
    })
}

/// Whether `v` is an `xsd:decimal`: digits with at most one point, signed
/// or not, and no exponent.
fn is_decimal(v: &str) -> bool {
    let v = v.strip_prefix(['+', '-']).unwrap_or(v);
    let (whole, fraction) = v.split_once('.').unwrap_or((v, ""));
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    !(whole.is_empty() && fraction.is_empty()) && digits(whole) && digits(fraction)
}

/// Whether `v` is a finite `xsd:double`: a decimal, then an exponent if
/// any.
fn is_double(v: &str) -> bool {
    let (mantissa, exponent) = match v.split_once(['e', 'E']) {
        Some((m, e)) => (m, Some(e)),
        None => (v, None),
    };
    is_decimal(mantissa)
        && exponent.is_none_or(|e| integer(e).is_some())
        && v.parse::<f64>().is_ok_and(f64::is_finite)
}

/// A zone as XML Schema writes one: `Z`, or `+hh:mm`/`-hh:mm` at most 14
/// hours off.
fn is_zone(z: &[u8]) -> bool {
    match z {
        [b'Z'] => true,
        [b'+' | b'-', h1, h2, b':', m1, m2] => match (number(&[*h1, *h2]), number(&[*m1, *m2])) {
            (Some(hh), Some(mm)) => mm < 60 && (hh < 14 || (hh == 14 && mm == 0)),
            _ => false,
        },
        _ => false,
    }
}

/// `v` split into what comes before an optional zone, and the zone.
fn zoned(v: &str) -> (&str, &str) {
    let b = v.as_bytes();
    if b.last() == Some(&b'Z') {
        return v.split_at(v.len() - 1);
    }
    if b.len() >= 6 && matches!(b[b.len() - 6], b'+' | b'-') && b[b.len() - 3] == b':' {
        return v.split_at(v.len() - 6);
    }
    (v, "")
}

/// Whether `v` is a year as XML Schema writes it: four digits or more, no
/// leading zero past four, a `-` before it for a year before the era, and
/// no year zero.
fn is_year(v: &str) -> bool {
    let digits = v.strip_prefix('-').unwrap_or(v);
    digits.len() >= 4
        && digits.bytes().all(|b| b.is_ascii_digit())
        && !(digits.len() > 4 && digits.starts_with('0'))
        && digits.bytes().any(|b| b != b'0')
}

/// The number of days `month` has, February with its 29 (a `gMonthDay`
/// names no year).
fn days_in(month: u32) -> Option<u32> {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => Some(31),
        4 | 6 | 9 | 11 => Some(30),
        2 => Some(29),
        _ => None,
    }
}

/// Whether `v` is one of the Gregorian parts of a date XML Schema has a
/// type for (`gYear`, `gYearMonth`, `gMonthDay`, `gDay`, `gMonth`), each
/// with an optional zone.
fn is_gregorian(local: &str, v: &str) -> bool {
    let (body, zone) = zoned(v);
    if !zone.is_empty() && !is_zone(zone.as_bytes()) {
        return false;
    }
    let b = body.as_bytes();
    let two = |at: usize| b.get(at..at + 2).and_then(number);
    match local {
        "gYear" => is_year(body),
        "gYearMonth" => body.rsplit_once('-').is_some_and(|(year, month)| {
            is_year(year)
                && month.len() == 2
                && number(month.as_bytes()).is_some_and(|m| (1..=12).contains(&m))
        }),
        "gMonthDay" => {
            b.len() == 7
                && b.starts_with(b"--")
                && b[4] == b'-'
                && match (two(2), two(5)) {
                    (Some(m), Some(d)) => days_in(m).is_some_and(|days| (1..=days).contains(&d)),
                    _ => false,
                }
        }
        "gDay" => {
            b.len() == 5 && b.starts_with(b"---") && two(3).is_some_and(|d| (1..=31).contains(&d))
        }
        "gMonth" => {
            b.len() == 4 && b.starts_with(b"--") && two(2).is_some_and(|m| (1..=12).contains(&m))
        }
        _ => false,
    }
}

/// Whether `v` is an `xsd:duration` (`P1Y2M3DT4H5M6.5S`, `-PT1H`), or of
/// its two restrictions: `dayTimeDuration` has no year or month,
/// `yearMonthDuration` nothing else.
fn is_duration(local: &str, v: &str) -> bool {
    let v = v.strip_prefix('-').unwrap_or(v);
    let Some(rest) = v.strip_prefix('P') else {
        return false;
    };
    let (date, time) = match rest.split_once('T') {
        Some((date, time)) => (date, Some(time)),
        None => (rest, None),
    };
    // Each part a number and its designator, the designators in order.
    let parts = |s: &str, order: &[u8], fraction_on: Option<u8>| -> Option<Vec<u8>> {
        let mut seen = Vec::new();
        let mut number = String::new();
        for c in s.bytes() {
            if c.is_ascii_digit() || c == b'.' {
                number.push(char::from(c));
                continue;
            }
            let rank = order.iter().position(|&d| d == c)?;
            let previous = seen.last().and_then(|p| order.iter().position(|d| d == p));
            let fraction_ok = Some(c) == fraction_on && is_decimal(&number);
            let whole = !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit());
            if previous.is_some_and(|p| p >= rank) || !(whole || fraction_ok) {
                return None;
            }
            seen.push(c);
            number.clear();
        }
        number.is_empty().then_some(seen)
    };
    let Some(date) = parts(date, b"YMD", None) else {
        return false;
    };
    let time = match time {
        // A `T` with nothing after it is no time.
        Some(t) => match parts(t, b"HMS", Some(b'S')) {
            Some(t) if !t.is_empty() => t,
            _ => return false,
        },
        None => Vec::new(),
    };
    if date.is_empty() && time.is_empty() {
        return false;
    }
    match local {
        "dayTimeDuration" => !date.iter().any(|d| matches!(d, b'Y' | b'M')),
        "yearMonthDuration" => time.is_empty() && !date.contains(&b'D'),
        _ => true,
    }
}

/// `v` as an integer of a type bounded by `min` and `max`, canonical.
fn integer_within(v: &str, min: i128, max: i128) -> Option<String> {
    integer(v).filter(|n| n.parse::<i128>().is_ok_and(|n| (min..=max).contains(&n)))
}

/// `value` as a literal of `datatype`, an XML Schema type by its absolute
/// IRI, or `None` when it is not one: a value a store would refuse, or
/// would hold under the type without being of it.
///
/// Total over the types a mapping may state: every value is either
/// checked and given in the type's canonical or normalized form, or
/// refused. Dates and times are normalized from the forms exports write
/// ([`moment`]), a `date` from a date alone: a date and a time is no date,
/// and is not cut to one, its time lost without a word; integers lose their `+` and leading zeros; the bounded
/// integer types (`long`, `int`, `short`, `byte`, the `unsigned` ones,
/// `nonNegativeInteger`, `positiveInteger`, `nonPositiveInteger`,
/// `negativeInteger`) are checked for their range; `double` and `float`
/// are finite; the Gregorian parts (`gYear`, `gYearMonth`, `gMonthDay`,
/// `gDay`, `gMonth`) and durations (`duration`, `dayTimeDuration`,
/// `yearMonthDuration`) checked for their form; `anyURI` holds no space;
/// `string` is any text, `normalizedString` none with a line break or a
/// tab, `token` that and no runs of spaces, `language` a language tag.
///
/// Any other datatype, an XML Schema type not listed or one that is not
/// XML Schema's, is no type this function knows a value of: `None`, and the
/// value is stated as text.
pub fn typed(value: &str, datatype: &str) -> Option<String> {
    let v = value.trim();
    let local = datatype.strip_prefix(XSD)?;
    const U64: i128 = u64::MAX as i128;
    match local {
        "string" => Some(v.to_string()),
        "normalizedString" => (!v.contains(['\r', '\n', '\t'])).then(|| v.to_string()),
        "token" => (!v.contains(['\r', '\n', '\t']) && !v.contains("  ")).then(|| v.to_string()),
        "language" => {
            let mut parts = v.split('-');
            let first = parts.next().unwrap_or("");
            let ok = (1..=8).contains(&first.len())
                && first.bytes().all(|b| b.is_ascii_alphabetic())
                && parts.all(|p| {
                    (1..=8).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphanumeric())
                });
            ok.then(|| v.to_string())
        }
        "anyURI" => (!v.is_empty() && !v.chars().any(|c| c.is_whitespace() || c.is_control()))
            .then(|| v.to_string()),
        "dateTime" => moment(v).filter(|m| m.contains('T')),
        "dateTimeStamp" => moment(v).filter(|m| {
            m.contains('T') && {
                let (_, zone) = zoned(m);
                !zone.is_empty()
            }
        }),
        "date" => {
            // A date may carry a zone, as a date-time does.
            let (body, zone) = zoned(v);
            if !zone.is_empty() && body.len() == 10 {
                return (is_zone(zone.as_bytes()) && moment(body).is_some()).then(|| v.to_string());
            }
            moment(v).filter(|m| !m.contains('T'))
        }
        "time" => clock(v),
        "gYear" | "gYearMonth" | "gMonthDay" | "gDay" | "gMonth" => {
            is_gregorian(local, v).then(|| v.to_string())
        }
        "duration" | "dayTimeDuration" | "yearMonthDuration" => {
            is_duration(local, v).then(|| v.to_string())
        }
        "integer" => integer(v),
        "long" => integer_within(v, i64::MIN.into(), i64::MAX.into()),
        "int" => integer_within(v, i32::MIN.into(), i32::MAX.into()),
        "short" => integer_within(v, i16::MIN.into(), i16::MAX.into()),
        "byte" => integer_within(v, i8::MIN.into(), i8::MAX.into()),
        "unsignedLong" => integer_within(v, 0, U64),
        "unsignedInt" => integer_within(v, 0, u32::MAX.into()),
        "unsignedShort" => integer_within(v, 0, u16::MAX.into()),
        "unsignedByte" => integer_within(v, 0, u8::MAX.into()),
        "nonNegativeInteger" => integer(v).filter(|n| !n.starts_with('-')),
        "positiveInteger" => integer(v).filter(|n| !n.starts_with('-') && n != "0"),
        "nonPositiveInteger" => integer(v).filter(|n| n.starts_with('-') || n == "0"),
        "negativeInteger" => integer(v).filter(|n| n.starts_with('-')),
        "decimal" => is_decimal(v).then(|| v.to_string()),
        "double" => is_double(v).then(|| v.to_string()),
        "float" => {
            (is_double(v) && v.parse::<f32>().is_ok_and(f32::is_finite)).then(|| v.to_string())
        }
        "boolean" => match v {
            "true" | "1" => Some("true".into()),
            "false" | "0" => Some("false".into()),
            _ => None,
        },
        "hexBinary" => (v.len().is_multiple_of(2) && v.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| v.to_string()),
        "base64Binary" => is_base64(v).then(|| v.to_string()),
        _ => None,
    }
}

/// Whether `v` is base64 as XML Schema writes it: groups of four, `=`
/// padding at the end only.
fn is_base64(v: &str) -> bool {
    let b: Vec<u8> = v.bytes().filter(|b| *b != b' ').collect();
    let pad = b.iter().rev().take_while(|&&c| c == b'=').count();
    b.len().is_multiple_of(4)
        && pad <= 2
        && b[..b.len() - pad]
            .iter()
            .all(|c| c.is_ascii_alphanumeric() || *c == b'+' || *c == b'/')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_read_from_the_forms_exports_write() {
        assert_eq!(
            moment("20230917082215").as_deref(),
            Some("2023-09-17T08:22:15")
        );
        assert_eq!(moment("20230917").as_deref(), Some("2023-09-17"));
        assert_eq!(
            moment("2023-09-17 08:22:15").as_deref(),
            Some("2023-09-17T08:22:15")
        );
        assert_eq!(
            moment("2024-11-03T14:05:09.317Z").as_deref(),
            Some("2024-11-03T14:05:09.317Z")
        );
        for not in [
            "20251324",
            "20230917253338",
            "24/04/2025",
            "hier",
            "2025",
            "",
            "2023-09-1é",
        ] {
            assert_eq!(moment(not), None, "{not}");
        }
    }

    #[test]
    fn a_moment_is_a_day_of_the_calendar_and_a_time_of_the_clock() {
        for not in [
            "20230230",
            "20230229",
            "19000229",
            "20230431",
            "20230917240000",
            "20230917235960",
            "2023-02-30",
            "2023-09-17T23:59:60",
            "2023-09-17T24:00:00",
            "2023-09-17T08:22:15junk",
            "2023-09-17T08:22:15.",
            "2023-09-17T08:22:15.5Zz",
            "2023-09-17T08:22:15+2:00",
            "2023-09-17T08:22:15+15:00",
            "2023-09-17T08:22:15+14:30",
            "2023-09-17T08:22:15+02:60",
            "2023-09-17T8:22:15",
            "2023-09-17T08:22",
            "2023-09-17 later",
            "+023-09-17",
            "2023-+9-17",
        ] {
            assert_eq!(moment(not), None, "{not}");
        }
        for (leap, iso) in [
            ("20240229", "2024-02-29"),
            ("20000229", "2000-02-29"),
            ("2024-02-29T23:59:59", "2024-02-29T23:59:59"),
            ("2023-09-17T08:22:15+14:00", "2023-09-17T08:22:15+14:00"),
            (
                "2023-09-17T08:22:15.25-05:30",
                "2023-09-17T08:22:15.25-05:30",
            ),
            ("2023-09-17 08:22:15Z", "2023-09-17T08:22:15Z"),
        ] {
            assert_eq!(moment(leap).as_deref(), Some(iso), "{leap}");
        }
        let xsd = |t: &str| format!("{XSD}{t}");
        assert_eq!(typed("20230230", &xsd("date")), None);
        assert_eq!(typed("2023-09-17T23:59:60", &xsd("dateTime")), None);
        assert_eq!(typed("23:59:60", &xsd("time")), None);
        assert_eq!(typed("235960", &xsd("time")), None);
        assert_eq!(typed("08:22:15x", &xsd("time")), None);
        assert_eq!(
            typed("08:22:15+02:00", &xsd("time")).as_deref(),
            Some("08:22:15+02:00")
        );
    }

    #[test]
    fn a_number_is_checked_for_its_type_s_form_and_range() {
        let xsd = |t: &str| format!("{XSD}{t}");
        assert_eq!(
            typed("123456789012345678901234", &xsd("integer")).as_deref(),
            Some("123456789012345678901234")
        );
        assert_eq!(typed("+007", &xsd("integer")).as_deref(), Some("7"));
        assert_eq!(typed("-0", &xsd("integer")).as_deref(), Some("0"));
        assert_eq!(typed("-", &xsd("integer")), None);
        assert_eq!(typed("1e3", &xsd("integer")), None);
        assert_eq!(typed("3000000000", &xsd("int")), None);
        assert_eq!(
            typed("-2147483648", &xsd("int")).as_deref(),
            Some("-2147483648")
        );
        assert_eq!(typed("40000", &xsd("short")), None);
        assert_eq!(typed("9223372036854775808", &xsd("long")), None);
        assert_eq!(typed("1e5", &xsd("decimal")), None);
        assert_eq!(typed(".5", &xsd("decimal")).as_deref(), Some(".5"));
        assert_eq!(typed("-3.", &xsd("decimal")).as_deref(), Some("-3."));
        assert_eq!(typed(".", &xsd("decimal")), None);
        assert_eq!(typed("1e5", &xsd("double")).as_deref(), Some("1e5"));
        assert_eq!(typed("2.5E-3", &xsd("float")).as_deref(), Some("2.5E-3"));
        for not in ["inf", "NaN", "infinity", "1e", "e5", "1e400", "0x10"] {
            assert_eq!(typed(not, &xsd("double")), None, "{not}");
        }
    }

    #[test]
    fn a_typed_value_is_checked_for_the_types_a_store_compares() {
        let xsd = |t: &str| format!("{XSD}{t}");
        assert_eq!(
            typed("20230917", &xsd("date")).as_deref(),
            Some("2023-09-17")
        );
        // A date and a time is no date: its time is not cut away.
        assert_eq!(typed("20230917082215", &xsd("date")), None);
        assert_eq!(typed("2023-09-17T08:22:15", &xsd("date")), None);
        assert_eq!(typed("2023-09-17 08:22:15Z", &xsd("date")), None);
        assert_eq!(
            typed("2023-09-17", &xsd("date")).as_deref(),
            Some("2023-09-17")
        );
        assert_eq!(typed("20230917", &xsd("dateTime")), None);
        assert_eq!(typed("183000", &xsd("time")).as_deref(), Some("18:30:00"));
        assert_eq!(
            typed("18:30:00.5Z", &xsd("time")).as_deref(),
            Some("18:30:00.5Z")
        );
        assert_eq!(typed("253000", &xsd("time")), None);
        assert_eq!(typed("18h30", &xsd("time")), None);
        assert_eq!(typed(" 042 ", &xsd("integer")).as_deref(), Some("42"));
        assert_eq!(typed("4.5", &xsd("integer")), None);
        assert_eq!(typed("29.97", &xsd("decimal")).as_deref(), Some("29.97"));
        assert_eq!(typed("1", &xsd("boolean")).as_deref(), Some("true"));
        assert_eq!(typed("oui", &xsd("boolean")), None);
        assert_eq!(typed("x", &xsd("anyURI")).as_deref(), Some("x"));
    }

    #[test]
    fn a_type_this_does_not_know_types_no_value() {
        let xsd = |t: &str| format!("{XSD}{t}");
        assert_eq!(typed("x", "https://example.org/type"), None);
        assert_eq!(typed("x", &xsd("QName")), None);
        assert_eq!(typed("x", &xsd("Strng")), None);
        assert_eq!(typed(" x ", &xsd("string")).as_deref(), Some("x"));
    }

    #[test]
    fn every_bounded_integer_is_held_to_its_range() {
        let xsd = |t: &str| format!("{XSD}{t}");
        for (t, yes, no) in [
            (
                "nonNegativeInteger",
                vec!["0", "+12", "-0", "99999999999999999999999"],
                vec!["-1", "1.0"],
            ),
            ("positiveInteger", vec!["1", "007"], vec!["0", "-0", "-5"]),
            ("nonPositiveInteger", vec!["0", "-3"], vec!["1"]),
            ("negativeInteger", vec!["-1"], vec!["0", "-0", "2"]),
            ("byte", vec!["-128", "127"], vec!["128", "-129"]),
            ("unsignedByte", vec!["0", "255"], vec!["256", "-1"]),
            ("unsignedShort", vec!["65535"], vec!["65536"]),
            ("unsignedInt", vec!["4294967295"], vec!["4294967296"]),
            (
                "unsignedLong",
                vec!["18446744073709551615"],
                vec!["18446744073709551616", "-1"],
            ),
        ] {
            for v in yes {
                assert!(typed(v, &xsd(t)).is_some(), "{v} is a {t}");
            }
            for v in no {
                assert_eq!(typed(v, &xsd(t)), None, "{v} is no {t}");
            }
        }
        assert_eq!(typed("+007", &xsd("positiveInteger")).as_deref(), Some("7"));
        assert_eq!(typed("1e39", &xsd("float")), None);
        assert_eq!(typed("1e39", &xsd("double")).as_deref(), Some("1e39"));
    }

    #[test]
    fn dates_in_parts_and_durations_are_checked_for_their_form() {
        let xsd = |t: &str| format!("{XSD}{t}");
        for (t, yes, no) in [
            (
                "gYear",
                vec!["2026", "-0044", "12026", "2026Z", "2026+02:00"],
                vec!["26", "02026", "0000", "2026+15:00", "year"],
            ),
            (
                "gYearMonth",
                vec!["2026-09", "2026-12Z"],
                vec!["2026-13", "2026-9", "202609"],
            ),
            (
                "gMonthDay",
                vec!["--02-29", "--12-31"],
                vec!["--02-30", "--04-31", "02-28", "--13-01"],
            ),
            (
                "gDay",
                vec!["---01", "---31Z"],
                vec!["---32", "---1", "--01"],
            ),
            (
                "gMonth",
                vec!["--09", "--12-05:00"],
                vec!["--13", "--9", "09"],
            ),
            (
                "duration",
                vec!["P1Y2M3DT4H5M6.5S", "-PT1H", "P0D", "PT0.5S"],
                vec!["P", "PT", "P1H", "PT1D", "P1M1Y", "P1.5Y", "1Y", "P-1D"],
            ),
            (
                "dayTimeDuration",
                vec!["P3DT4H", "PT90M"],
                vec!["P1Y", "P1M2D"],
            ),
            (
                "yearMonthDuration",
                vec!["P1Y2M", "-P3M"],
                vec!["P1D", "PT1H", "P1Y1D"],
            ),
            (
                "date",
                vec!["2026-09-14", "2026-09-14Z", "2026-09-14-05:00", "20260914"],
                vec!["2026-09-14+15:00", "2026-02-30Z"],
            ),
            (
                "dateTimeStamp",
                vec!["2026-09-14T08:00:00Z", "2026-09-14T08:00:00.5+01:00"],
                vec!["2026-09-14T08:00:00", "20260914080000"],
            ),
            ("boolean", vec!["true", "0"], vec!["yes", "TRUE"]),
            (
                "anyURI",
                vec!["https://example.org/a?b#c", "urn:x:1", "../rel"],
                vec!["a b", ""],
            ),
            (
                "language",
                vec!["fr", "fr-CA", "zh-Hant-TW", "x-private1"],
                vec!["naïve", "fr_CA", "toolongtag", "fr-"],
            ),
            ("token", vec!["a b c"], vec!["a  b", "a\tb"]),
            ("normalizedString", vec!["a  b"], vec!["a\nb"]),
            ("hexBinary", vec!["0FB7", ""], vec!["0FB", "0G"]),
            (
                "base64Binary",
                vec!["SGVsbG8=", "SGVsbG8h"],
                vec!["SGVsbG8", "SG=sbG8h", "S==="],
            ),
        ] {
            for v in yes {
                assert!(typed(v, &xsd(t)).is_some(), "{v:?} is a {t}");
            }
            for v in no {
                assert_eq!(typed(v, &xsd(t)), None, "{v:?} is no {t}");
            }
        }
        assert_eq!(
            typed("20260914", &xsd("date")).as_deref(),
            Some("2026-09-14")
        );
    }
}
