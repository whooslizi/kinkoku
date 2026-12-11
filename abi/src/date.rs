//! Date parsing with Unicode (NSDateFormatter/ICU) patterns, as abi/date.go did.

use chrono::{Duration, FixedOffset, Local, NaiveDate, NaiveDateTime, Offset, TimeZone};

/// Month names by language, January first. Each entry may list alternatives separated by "|".
fn month_names(lang: &str) -> &'static [&'static str; 12] {
    match lang {
        "es" => &[
            "enero|ene",
            "febrero|feb",
            "marzo|mar",
            "abril|abr",
            "mayo|may",
            "junio|jun",
            "julio|jul",
            "agosto|ago",
            "septiembre|setiembre|sept|sep",
            "octubre|oct",
            "noviembre|nov",
            "diciembre|dic",
        ],
        "it" => &[
            "gennaio|gen",
            "febbraio|feb",
            "marzo|mar",
            "aprile|apr",
            "maggio|mag",
            "giugno|giu",
            "luglio|lug",
            "agosto|ago",
            "settembre|set",
            "ottobre|ott",
            "novembre|nov",
            "dicembre|dic",
        ],
        "fr" => &[
            "janvier|janv",
            "février|févr",
            "mars",
            "avril|avr",
            "mai",
            "juin",
            "juillet|juil",
            "août",
            "septembre|sept",
            "octobre|oct",
            "novembre|nov",
            "décembre|déc",
        ],
        "pt" => &[
            "janeiro|jan",
            "fevereiro|fev",
            "março|mar",
            "abril|abr",
            "maio|mai",
            "junho|jun",
            "julho|jul",
            "agosto|ago",
            "setembro|set",
            "outubro|out",
            "novembro|nov",
            "dezembro|dez",
        ],
        "de" => &[
            "januar|jan",
            "februar|feb",
            "märz|mär",
            "april|apr",
            "mai",
            "juni|jun",
            "juli|jul",
            "august|aug",
            "september|sep",
            "oktober|okt",
            "november|nov",
            "dezember|dez",
        ],
        "id" => &[
            "januari|jan",
            "februari|feb",
            "maret|mar",
            "april|apr",
            "mei",
            "juni|jun",
            "juli|jul",
            "agustus|agu|agt",
            "september|sep",
            "oktober|okt",
            "november|nov",
            "desember|des",
        ],
        _ => &[
            "january|jan",
            "february|feb",
            "march|mar",
            "april|apr",
            "may",
            "june|jun",
            "july|jul",
            "august|aug",
            "september|sept|sep",
            "october|oct",
            "november|nov",
            "december|dec",
        ],
    }
}

enum Zone {
    Local,
    Named(chrono_tz::Tz),
    Fixed(FixedOffset),
}

/// Go's unicode.IsSpace.
fn is_space(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{85}' | '\u{a0}') || (c > '\u{ff}' && c.is_whitespace())
}

fn lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// Parses s with a Unicode date pattern such as "MMM d, yyyy" and returns unix seconds.
/// tz is an IANA name, "current", or empty (local time); locale picks month names.
pub fn parse_date(s: &str, format: &str, locale: &str, tz: &str) -> Result<f64, String> {
    let err = || "date does not match format".to_string();
    let mut zone = Zone::Local;
    if !tz.is_empty() && tz != "current" && tz != "Local" {
        // Go's LoadLocation: "UTC" and "" are UTC; anything else must be a known zone.
        zone = Zone::Named(tz.parse::<chrono_tz::Tz>().map_err(|_| format!("unknown time zone {tz}"))?);
    }
    let lang = locale.to_lowercase();
    let lang = lang.split(['_', '-']).next().unwrap_or("");
    let months = month_names(lang);

    let (mut year, mut month, mut day, mut hour, mut min, mut sec, mut nsec) = (2000i64, 1i64, 1i64, 0i64, 0i64, 0i64, 0i64);
    let (mut pm, mut has12) = (false, false);
    let mut fixed: Option<FixedOffset> = None;
    let input: Vec<char> = s.chars().collect();
    let pat: Vec<char> = format.chars().collect();
    let mut pos = 0usize;

    let digits = |pos: &mut usize, max: usize| -> Option<i64> {
        let mut n = 0i64;
        let mut i = 0;
        while i < max && *pos < input.len() && input[*pos].is_ascii_digit() {
            n = n * 10 + (input[*pos] as i64 - '0' as i64);
            *pos += 1;
            i += 1;
        }
        (i > 0).then_some(n)
    };
    let word = |pos: &mut usize, opts: &str| -> bool {
        let rest: String = input[*pos..].iter().collect::<String>().to_lowercase();
        for o in opts.split('|') {
            if rest.starts_with(o) {
                *pos += o.chars().count();
                if *pos < input.len() && input[*pos] == '.' {
                    *pos += 1; // "Sept." style abbreviations
                }
                return true;
            }
        }
        false
    };

    let mut i = 0;
    while i < pat.len() {
        let c = pat[i];
        if c == '\'' {
            // quoted literal; '' is a literal quote
            let mut j = i + 1;
            let mut lit = Vec::new();
            while j < pat.len() {
                if pat[j] == '\'' {
                    if j + 1 < pat.len() && pat[j + 1] == '\'' {
                        lit.push('\'');
                        j += 2;
                        continue;
                    }
                    break;
                }
                lit.push(pat[j]);
                j += 1;
            }
            if lit.is_empty() && j == i + 1 {
                lit.push('\'');
            }
            for r in lit {
                if pos >= input.len() || lower(input[pos]) != lower(r) {
                    return Err(err());
                }
                pos += 1;
            }
            i = j + 1;
            continue;
        }
        let mut n = 1;
        while i + n < pat.len() && pat[i + n] == c {
            n += 1;
        }
        i += n;
        let ok = match c {
            'y' | 'u' => match digits(&mut pos, n.max(4)) {
                Some(v) => {
                    year = if n == 2 { v + 2000 } else { v };
                    true
                }
                None => {
                    year = 0;
                    false
                }
            },
            'M' | 'L' => {
                if n >= 3 {
                    let mut found = false;
                    for (mi, names) in months.iter().enumerate() {
                        if word(&mut pos, names) {
                            month = mi as i64 + 1;
                            found = true;
                            break;
                        }
                    }
                    found
                } else {
                    let v = digits(&mut pos, 2);
                    month = v.unwrap_or(0);
                    v.is_some()
                }
            }
            'd' | 'H' | 'k' | 'h' | 'K' | 'm' | 's' => {
                let v = digits(&mut pos, 2);
                let x = v.unwrap_or(0);
                match c {
                    'd' => day = x,
                    'm' => min = x,
                    's' => sec = x,
                    _ => {
                        hour = x;
                        has12 |= c == 'h' || c == 'K';
                    }
                }
                v.is_some()
            }
            'S' => {
                let start = pos;
                let v = digits(&mut pos, 9);
                let mut x = v.unwrap_or(0);
                for _ in pos - start..9 {
                    x *= 10;
                }
                nsec = x;
                v.is_some()
            }
            'a' => {
                if word(&mut pos, "am|a.m.") {
                    true
                } else {
                    pm = word(&mut pos, "pm|p.m.");
                    pm
                }
            }
            'E' => {
                let start = pos;
                while pos < input.len() && input[pos].is_alphabetic() {
                    pos += 1;
                }
                if pos < input.len() && input[pos] == '.' {
                    pos += 1;
                }
                pos > start
            }
            'Z' | 'X' | 'x' | 'z' | 'O' | 'v' | 'V' => match parse_zone(&input, &mut pos) {
                Some(z) => {
                    fixed = Some(z);
                    true
                }
                None => false,
            },
            _ => {
                if c.is_alphabetic() && c != 'T' {
                    return Err(format!("unsupported date pattern letter: {c}"));
                }
                let mut ok = true;
                for _ in 0..n {
                    if !ok {
                        break;
                    }
                    if is_space(c) {
                        // any run of whitespace matches
                        while pos < input.len() && is_space(input[pos]) {
                            pos += 1;
                        }
                    } else if pos < input.len() && input[pos] == c {
                        pos += 1;
                    } else {
                        ok = false;
                    }
                }
                ok
            }
        };
        if !ok {
            return Err(err());
        }
    }
    if pos != input.len() {
        return Err(err());
    }
    if has12 {
        hour %= 12;
        if pm {
            hour += 12;
        }
    }
    if let Some(f) = fixed {
        zone = Zone::Fixed(f);
    }
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || min > 59 || sec > 60 {
        return Err(err());
    }
    // time.Date normalizes overflowing days and seconds (Feb 30 is Mar 1 or 2).
    let base = NaiveDate::from_ymd_opt(year as i32, month as u32, 1).ok_or_else(err)?;
    let naive: NaiveDateTime =
        base.and_hms_opt(0, 0, 0).ok_or_else(err)? + Duration::days(day - 1) + Duration::seconds(hour * 3600 + min * 60 + sec) + Duration::nanoseconds(nsec);
    let utc = match zone {
        Zone::Fixed(f) => naive - Duration::seconds(f.local_minus_utc() as i64),
        Zone::Named(tz) => to_utc(&tz, naive),
        Zone::Local => to_utc(&Local, naive),
    };
    let t = utc.and_utc();
    Ok(t.timestamp() as f64 + t.timestamp_subsec_nanos() as f64 / 1e9)
}

fn to_utc<Z: TimeZone>(tz: &Z, naive: NaiveDateTime) -> NaiveDateTime {
    // A local time inside a DST gap doesn't exist; use the offset from just before it.
    let off = match tz.offset_from_local_datetime(&naive).earliest() {
        Some(o) => o.fix(),
        None => tz.offset_from_utc_datetime(&(naive - Duration::hours(3))).fix(),
    };
    naive - Duration::seconds(off.local_minus_utc() as i64)
}

/// Accepts "Z", "UTC"/"GMT" with an optional offset, and ±HH, ±HHMM, ±HH:MM.
fn parse_zone(input: &[char], pos: &mut usize) -> Option<FixedOffset> {
    let utc = FixedOffset::east_opt(0);
    let rest: String = input[*pos..].iter().collect();
    if rest.starts_with('Z') {
        *pos += 1;
        return utc;
    }
    let mut rest = rest.as_str();
    for p in ["UTC", "GMT"] {
        if let Some(r) = rest.strip_prefix(p) {
            *pos += p.len();
            rest = r;
            if !rest.starts_with(['+', '-']) {
                return utc;
            }
        }
    }
    if !rest.starts_with(['+', '-']) {
        return None;
    }
    let sign = if rest.starts_with('-') { -1 } else { 1 };
    *pos += 1;
    let num = |pos: &mut usize| -> Option<i32> {
        if *pos + 2 > input.len() || !input[*pos].is_numeric() || !input[*pos + 1].is_numeric() {
            return None;
        }
        let v = (input[*pos] as i32 - '0' as i32) * 10 + (input[*pos + 1] as i32 - '0' as i32);
        *pos += 2;
        Some(v)
    };
    let hh = num(pos)?;
    if *pos < input.len() && input[*pos] == ':' {
        *pos += 1;
    }
    let mm = num(pos).unwrap_or(0);
    FixedOffset::east_opt(sign * (hh * 3600 + mm * 60))
}
