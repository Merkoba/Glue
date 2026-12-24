//! The local clock and the locale: today, where a day starts and ends in
//! universal time, and the names of months and weekdays in the user's
//! language.

use crate::date::Date;
use gtk::glib;

/// The Julian day of the start of 1970.
const UNIX_EPOCH_JD: f64 = 2_440_587.5;
const DAY_SECONDS: f64 = 86_400.0;

/// The names used when the locale gives none.
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// Today's date on the local clock.
pub fn today() -> Date {
    match glib::DateTime::now_local() {
        Ok(now) => Date::new(now.year(), now.month() as u32, now.day_of_month() as u32),
        Err(e) => {
            log::error!("cannot read the clock: {e}");
            Date::new(1970, 1, 1)
        }
    }
}

/// The Julian day, in universal time, of the local midnight a day starts with.
pub fn start_jd(date: Date) -> f64 {
    let midnight =
        glib::DateTime::from_local(date.year, date.month as i32, date.day as i32, 0, 0, 0.0);

    let seconds = match midnight {
        Ok(midnight) => midnight.to_unix() as f64,
        // Without a time zone the day is taken as a day of universal time.
        Err(_) => date.to_days() as f64 * DAY_SECONDS,
    };

    seconds / DAY_SECONDS + UNIX_EPOCH_JD
}

/// The local date of a Julian day in universal time.
pub fn date_of_jd(jd: f64) -> Date {
    let seconds = ((jd - UNIX_EPOCH_JD) * DAY_SECONDS).round() as i64;

    match glib::DateTime::from_unix_local(seconds) {
        Ok(at) => Date::new(at.year(), at.month() as u32, at.day_of_month() as u32),
        Err(_) => Date::from_days(seconds.div_euclid(DAY_SECONDS as i64)),
    }
}

/// A date put through one strftime-like format of GLib, in the language of
/// the locale; `None` when that does not work out.
fn format(date: Date, pattern: &str) -> Option<String> {
    let noon =
        glib::DateTime::from_local(date.year, date.month as i32, date.day as i32, 12, 0, 0.0);

    let text = noon.ok()?.format(pattern).ok()?;
    (!text.is_empty()).then(|| text.to_string())
}

/// The name of the date's month as it stands alone: `December`.
pub fn month_name(date: Date) -> String {
    format(date, "%OB").unwrap_or_else(|| MONTHS[date.month as usize - 1].to_string())
}

/// The name of the date's month as it stands in a date, which some
/// languages spell differently.
fn month_in_date(date: Date) -> String {
    format(date, "%B").unwrap_or_else(|| MONTHS[date.month as usize - 1].to_string())
}

/// The short name of a weekday (0 for Monday): `Mon`.
pub fn weekday_name(weekday: u32) -> String {
    const NAMES: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

    // The 1st of January 2024 was a Monday.
    let date = Date::new(2024, 1, 1 + weekday % 7);
    format(date, "%a").unwrap_or_else(|| NAMES[weekday as usize % 7].to_string())
}

/// The whole date: `Wednesday 23 December 2026`.
pub fn long_date(date: Date) -> String {
    let month = month_in_date(date);

    match format(date, "%A") {
        Some(weekday) => format!("{weekday} {} {month} {}", date.day, date.year),
        None => format!("{} {month} {}", date.day, date.year),
    }
}

/// A date in short, `8 Jan`, with the year when it is not `year`.
pub fn short_date(date: Date, year: i32) -> String {
    let month =
        format(date, "%b").unwrap_or_else(|| MONTHS[date.month as usize - 1][..3].to_string());

    if date.year == year {
        format!("{} {month}", date.day)
    } else {
        format!("{} {month} {}", date.day, date.year)
    }
}
