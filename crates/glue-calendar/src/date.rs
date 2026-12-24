//! Calendar dates (proleptic Gregorian) and the arithmetic on them: days
//! between dates, weekdays, ISO 8601 weeks. Pure; the clock and the time zone
//! are in `local.rs`.

/// The years the calendar goes to; what formats dates and computes the sky
/// is not meant for more.
pub const YEARS: std::ops::RangeInclusive<i32> = 1600..=2999;

/// A day of the calendar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Date {
    pub year: i32,
    /// 1 to 12.
    pub month: u32,
    /// 1 to 31.
    pub day: u32,
}

/// Whether February has 29 days in `year`.
pub fn is_leap(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// The number of days of a month (1 to 12).
pub fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        4 | 6 | 9 | 11 => 30,
        2 if is_leap(year) => 29,
        2 => 28,
        _ => 31,
    }
}

/// The number of days of a year.
pub fn days_in_year(year: i32) -> u32 {
    if is_leap(year) {
        366
    } else {
        365
    }
}

/// The number of ISO 8601 weeks of a year: 52 or 53.
pub fn weeks_in_year(year: i32) -> u32 {
    // The 28th of December is always in the last week of its year.
    Date::new(year, 12, 28).iso_week().1
}

impl Date {
    /// The given day, brought into the month when the month is shorter.
    pub fn new(year: i32, month: u32, day: u32) -> Date {
        let month = month.clamp(1, 12);

        Date {
            year,
            month,
            day: day.clamp(1, days_in_month(year, month)),
        }
    }

    /// Days since the 1st of January 1970, which is day 0.
    pub fn to_days(self) -> i64 {
        // Years that start in March put the leap day at their end, which
        // makes the day of the year a plain formula of the month. The 400
        // years of a Gregorian cycle ("era") always have 146097 days.
        let year = i64::from(self.year) - i64::from(self.month <= 2);
        let era = year.div_euclid(400);
        let year_of_era = year.rem_euclid(400);
        let month = (i64::from(self.month) + 9) % 12;
        let day_of_year = (153 * month + 2) / 5 + i64::from(self.day) - 1;
        let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
        era * 146_097 + day_of_era - 719_468
    }

    /// The opposite of `to_days`.
    pub fn from_days(days: i64) -> Date {
        let days = days + 719_468;
        let era = days.div_euclid(146_097);
        let day_of_era = days.rem_euclid(146_097);

        let year_of_era =
            (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;

        let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let month = (5 * day_of_year + 2) / 153;
        let day = day_of_year - (153 * month + 2) / 5 + 1;
        let month = if month < 10 { month + 3 } else { month - 9 };
        let year = year_of_era + era * 400 + i64::from(month <= 2);

        Date {
            year: year as i32,
            month: month as u32,
            day: day as u32,
        }
    }

    /// The day that many days later; earlier when negative.
    pub fn add_days(self, days: i64) -> Date {
        Date::from_days(self.to_days() + days)
    }

    /// The same day that many months later (earlier when negative), or the
    /// last day of that month when it has no such day.
    pub fn add_months(self, months: i32) -> Date {
        let index = self.year * 12 + self.month as i32 - 1 + months;

        Date::new(
            index.div_euclid(12),
            index.rem_euclid(12) as u32 + 1,
            self.day,
        )
    }

    /// The first day of its month.
    pub fn first_of_month(self) -> Date {
        Date { day: 1, ..self }
    }

    /// The day of the week, from 0 for Monday to 6 for Sunday.
    pub fn weekday(self) -> u32 {
        // Day 0 was a Thursday.
        (self.to_days() + 3).rem_euclid(7) as u32
    }

    /// The day of the year, from 1.
    pub fn day_of_year(self) -> u32 {
        (self.to_days() - Date::new(self.year, 1, 1).to_days()) as u32 + 1
    }

    /// The ISO 8601 week the day is in: the year the week belongs to, which
    /// is not always the day's own around New Year, and its number from 1.
    pub fn iso_week(self) -> (i32, u32) {
        // A week belongs to the year its Thursday is in.
        let thursday = self.add_days(3 - i64::from(self.weekday()));
        (thursday.year, (thursday.day_of_year() - 1) / 7 + 1)
    }

    /// `2026-12-23`: what the notes are filed under.
    pub fn key(self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days() {
        assert_eq!(Date::new(1970, 1, 1).to_days(), 0);
        assert_eq!(Date::new(2000, 3, 1).to_days(), 11_017);
        assert_eq!(Date::from_days(11_016), Date::new(2000, 2, 29));
        assert_eq!(Date::from_days(-1), Date::new(1969, 12, 31));

        for days in (-140_000..400_000).step_by(97) {
            assert_eq!(Date::from_days(days).to_days(), days);
        }
    }

    #[test]
    fn weekdays_and_weeks() {
        let day = Date::new(2026, 12, 23);
        assert_eq!(day.weekday(), 2);
        assert_eq!(day.day_of_year(), 357);
        assert_eq!(day.iso_week(), (2026, 52));
        assert_eq!(weeks_in_year(2026), 53);
        assert_eq!(weeks_in_year(2025), 52);
        assert_eq!(Date::new(2027, 1, 1).iso_week(), (2026, 53));
        assert_eq!(Date::new(2024, 12, 30).iso_week(), (2025, 1));
    }

    #[test]
    fn months() {
        assert_eq!(Date::new(2024, 1, 31).add_months(1), Date::new(2024, 2, 29));

        assert_eq!(
            Date::new(2026, 1, 15).add_months(-1),
            Date::new(2025, 12, 15)
        );

        assert_eq!(
            Date::new(2026, 12, 23).add_months(13),
            Date::new(2028, 1, 23)
        );

        assert_eq!(Date::new(2026, 2, 31), Date::new(2026, 2, 28));
        assert_eq!(Date::new(2026, 12, 23).key(), "2026-12-23");
    }
}
