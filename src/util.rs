use macroquad::color::{Color, hsl_to_rgb};

/// FNV-1a: a small, stable hash so colours and layouts are the same on every run.
pub fn hash_str(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3))
}

/// A bright, stable colour derived from a string (file extension, user name, ...).
pub fn string_color(s: &str) -> Color {
    if s.is_empty() {
        return Color::new(0.75, 0.75, 0.75, 1.0);
    }
    let h = hash_str(s);
    let hue = (h % 360) as f32 / 360.0;
    let light = 0.55 + ((h >> 16) % 15) as f32 / 100.0;
    hsl_to_rgb(hue, 0.75, light)
}

pub fn with_alpha(c: Color, a: f32) -> Color {
    Color::new(c.r, c.g, c.b, a.clamp(0.0, 1.0))
}

pub fn mix(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    Color::new(
        a.r + (b.r - a.r) * t,
        a.g + (b.g - a.g) * t,
        a.b + (b.b - a.b) * t,
        a.a + (b.a - a.a) * t,
    )
}

/// Format a unix timestamp as `YYYY-MM-DD` (UTC).
pub fn format_date(unix: i64) -> String {
    let (y, m, d) = civil_from_days(unix.div_euclid(86_400));
    format!("{y:04}-{m:02}-{d:02}")
}

/// The year of a unix timestamp.
pub fn year_of(unix: i64) -> i64 {
    civil_from_days(unix.div_euclid(86_400)).0
}

/// Unix timestamp of 1 January of a year (Howard Hinnant's days-from-civil).
pub fn year_start(y: i64) -> i64 {
    let (y, m, d) = (y - 1, 13i64, 1i64); // January as month 13 of the previous year
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (m - 3) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    (era * 146_097 + doe - 719_468) * 86_400
}

/// Howard Hinnant's days-since-epoch to proleptic Gregorian date.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn years() {
        for y in [1970, 1999, 2000, 2016, 2024, 2026] {
            assert_eq!(format_date(year_start(y)), format!("{y}-01-01"));
            assert_eq!(year_of(year_start(y)), y);
            assert_eq!(year_of(year_start(y) - 1), y - 1);
        }
    }

    #[test]
    fn dates() {
        assert_eq!(format_date(0), "1970-01-01");
        assert_eq!(format_date(951_782_400), "2000-02-29");
        assert_eq!(format_date(1_796_000_000), "2026-11-30");
    }
}
