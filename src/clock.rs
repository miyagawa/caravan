//! Seconds since the epoch as UTC dates.

/// The (year, month, day) of a day counted from 1970-01-01
pub(crate) fn civil(days: i64) -> (i64, i64, i64) {
    // civil from days (Howard Hinnant)
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// Seconds since the epoch as YYYY-MM-DD (UTC)
pub(crate) fn ymd(t: u64) -> String {
    let (y, m, d) = civil((t / 86400) as i64);
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(ymd(0), "1970-01-01");
        assert_eq!(ymd(crate::cooldown::parse_date("2023-01-05T12:00:00").unwrap()), "2023-01-05");
        assert_eq!(ymd(crate::cooldown::parse_date("2024-02-29T23:59:59").unwrap()), "2024-02-29");
        assert_eq!(ymd(crate::cooldown::parse_date("1999-12-31T00:00:00").unwrap()), "1999-12-31");
    }
}
