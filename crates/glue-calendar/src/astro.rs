//! Where the sun and the moon are, and what follows from it for a day: the
//! phase of the moon, the signs of the zodiac both are in, the season, and
//! when the next new moon, full moon, equinox or solstice is.
//!
//! The positions are the shortened series of Jean Meeus, "Astronomical
//! Algorithms" (chapters 25 and 47), good for a few minutes in the time of a
//! phase or an equinox. Times are Julian days in universal time; the minute
//! or so that separates it from the uniform time of the formulas is left out.
//! Pure: the time zone is in `local.rs`.

/// Degrees the moon gains on the sun in a day, on average.
const MOON_GAIN: f64 = 12.190_749;
/// Degrees the sun moves along the ecliptic in a day, on average.
const SUN_SPEED: f64 = 0.985_647;

/// The larger terms of the moon's longitude: the multiples of D, M, M' and F
/// the angle is made of, and the size in millionths of a degree.
const MOON_TERMS: [(f64, f64, f64, f64, f64); 27] = [
    (0.0, 0.0, 1.0, 0.0, 6_288_774.0),
    (2.0, 0.0, -1.0, 0.0, 1_274_027.0),
    (2.0, 0.0, 0.0, 0.0, 658_314.0),
    (0.0, 0.0, 2.0, 0.0, 213_618.0),
    (0.0, 1.0, 0.0, 0.0, -185_116.0),
    (0.0, 0.0, 0.0, 2.0, -114_332.0),
    (2.0, 0.0, -2.0, 0.0, 58_793.0),
    (2.0, -1.0, -1.0, 0.0, 57_066.0),
    (2.0, 0.0, 1.0, 0.0, 53_322.0),
    (2.0, -1.0, 0.0, 0.0, 45_758.0),
    (0.0, 1.0, -1.0, 0.0, -40_923.0),
    (1.0, 0.0, 0.0, 0.0, -34_720.0),
    (0.0, 1.0, 1.0, 0.0, -30_383.0),
    (2.0, 0.0, 0.0, -2.0, 15_327.0),
    (0.0, 0.0, 1.0, 2.0, -12_528.0),
    (0.0, 0.0, 1.0, -2.0, 10_980.0),
    (4.0, 0.0, -1.0, 0.0, 10_675.0),
    (0.0, 0.0, 3.0, 0.0, 10_034.0),
    (4.0, 0.0, -2.0, 0.0, 8_548.0),
    (2.0, 1.0, -1.0, 0.0, -7_888.0),
    (2.0, 1.0, 0.0, 0.0, -6_766.0),
    (1.0, 0.0, -1.0, 0.0, -5_163.0),
    (1.0, 1.0, 0.0, 0.0, 4_987.0),
    (2.0, -1.0, 1.0, 0.0, 4_036.0),
    (2.0, 0.0, 2.0, 0.0, 3_994.0),
    (4.0, 0.0, 0.0, 0.0, 3_861.0),
    (2.0, 0.0, -3.0, 0.0, 3_665.0),
];

/// The signs of the zodiac, from the March equinox on, 30 degrees each.
pub const SIGNS: [&str; 12] = [
    "Aries",
    "Taurus",
    "Gemini",
    "Cancer",
    "Leo",
    "Virgo",
    "Libra",
    "Scorpio",
    "Sagittarius",
    "Capricorn",
    "Aquarius",
    "Pisces",
];

/// What the moon looks like on a day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    New,
    WaxingCrescent,
    FirstQuarter,
    WaxingGibbous,
    Full,
    WaningGibbous,
    LastQuarter,
    WaningCrescent,
}

impl Phase {
    pub fn name(self) -> &'static str {
        match self {
            Phase::New => "New Moon",
            Phase::WaxingCrescent => "Waxing Crescent",
            Phase::FirstQuarter => "First Quarter",
            Phase::WaxingGibbous => "Waxing Gibbous",
            Phase::Full => "Full Moon",
            Phase::WaningGibbous => "Waning Gibbous",
            Phase::LastQuarter => "Last Quarter",
            Phase::WaningCrescent => "Waning Crescent",
        }
    }
}

/// The sky of one day.
#[derive(Debug, Clone, Copy)]
pub struct Sky {
    pub phase: Phase,
    /// How far the moon is ahead of the sun in the middle of the day, in
    /// degrees: 0 at new moon, 180 at full moon.
    pub elongation: f64,
    /// The sign the sun is in in the middle of the day, as an index of `SIGNS`.
    pub sun_sign: usize,
    /// The same for the moon.
    pub moon_sign: usize,
    /// The quarter of the year by the sun: 0 from the March equinox on, 1
    /// from the June solstice on, and so on.
    pub quarter: usize,
    /// The first new moon from the start of the day on.
    pub next_new: f64,
    /// The first full moon from the start of the day on.
    pub next_full: f64,
    /// The first equinox or solstice from the start of the day on: the
    /// quarter that starts with it, and when.
    pub next_quarter: (usize, f64),
}

/// An angle in degrees brought into 0..360.
fn wrap(degrees: f64) -> f64 {
    degrees.rem_euclid(360.0)
}

/// An angle in degrees brought into -180..180.
fn wrap_half(degrees: f64) -> f64 {
    (degrees + 180.0).rem_euclid(360.0) - 180.0
}

/// Julian centuries since the start of 2000.
fn centuries(jd: f64) -> f64 {
    (jd - 2_451_545.0) / 36_525.0
}

/// The apparent longitude of the sun on the ecliptic, in degrees.
pub fn sun_longitude(jd: f64) -> f64 {
    let t = centuries(jd);
    let mean = 280.466_46 + 36_000.769_83 * t + 0.000_303_2 * t * t;
    let anomaly = (357.529_11 + 35_999.050_29 * t - 0.000_153_7 * t * t).to_radians();

    let center = (1.914_602 - 0.004_817 * t - 0.000_014 * t * t) * anomaly.sin()
        + (0.019_993 - 0.000_101 * t) * (2.0 * anomaly).sin()
        + 0.000_289 * (3.0 * anomaly).sin();

    // Aberration, and the nodding of the Earth's axis.
    let node = (125.04 - 1934.136 * t).to_radians();
    wrap(mean + center - 0.005_69 - 0.004_78 * node.sin())
}

/// The longitude of the moon on the ecliptic, in degrees.
pub fn moon_longitude(jd: f64) -> f64 {
    let t = centuries(jd);
    let mean = 218.316_447_7 + 481_267.881_234_21 * t - 0.001_578_6 * t * t;
    let d = (297.850_192_1 + 445_267.111_403_4 * t - 0.001_881_9 * t * t).to_radians();
    let m = (357.529_109_2 + 35_999.050_290_9 * t - 0.000_153_6 * t * t).to_radians();
    let m_moon = (134.963_396_4 + 477_198.867_505_5 * t + 0.008_741_4 * t * t).to_radians();
    let f = (93.272_095 + 483_202.017_523_3 * t - 0.003_653_9 * t * t).to_radians();

    // The Earth's orbit is slowly getting rounder, which weakens the terms
    // that depend on the sun's anomaly.
    let fading = 1.0 - 0.002_516 * t - 0.000_007_4 * t * t;

    let sum: f64 = MOON_TERMS
        .iter()
        .map(|&(cd, cm, cmm, cf, size)| {
            let weight = if cm == 0.0 { 1.0 } else { fading };
            size * weight * (cd * d + cm * m + cmm * m_moon + cf * f).sin()
        })
        .sum();

    wrap(mean + sum / 1_000_000.0)
}

/// How far the moon is ahead of the sun, in degrees from 0 to 360.
pub fn elongation(jd: f64) -> f64 {
    wrap(moon_longitude(jd) - sun_longitude(jd))
}

/// The share of the moon's disc that is lit, from 0 to 1.
pub fn lit(elongation: f64) -> f64 {
    (1.0 - elongation.to_radians().cos()) / 2.0
}

/// The first time from `jd` on that `angle`, which grows by about `speed`
/// degrees a day, reaches `target`.
fn next_crossing(jd: f64, target: f64, speed: f64, angle: impl Fn(f64) -> f64) -> f64 {
    // The average speed gives a first guess that is never a whole turn off;
    // the same speed then closes in on the crossing next to the guess.
    let mut at = jd + wrap(target - angle(jd)) / speed;

    for _ in 0..6 {
        at += wrap_half(target - angle(at)) / speed;
    }

    at
}

/// The first time from `jd` on that the moon is `target` degrees ahead of
/// the sun: 0 for a new moon, 180 for a full moon.
pub fn next_phase(jd: f64, target: f64) -> f64 {
    next_crossing(jd, target, MOON_GAIN, elongation)
}

/// The sign a longitude is in, as an index of `SIGNS`.
fn sign(longitude: f64) -> usize {
    ((wrap(longitude) / 30.0) as usize).min(11)
}

/// The quarter of the circle an angle is in, from 0 to 3.
fn quadrant(degrees: f64) -> usize {
    ((wrap(degrees) / 90.0) as usize).min(3)
}

/// The sky of the day that lasts from `start` to `end`.
pub fn sky(start: f64, end: f64) -> Sky {
    let noon = (start + end) / 2.0;
    let noon_elongation = elongation(noon);
    let (first, last) = (quadrant(elongation(start)), quadrant(elongation(end)));

    // The four named moments each last an instant; the day one of them falls
    // in carries its name, and the days between go by the stretch they are in.
    let phase = match (first, last) {
        (3, 0) => Phase::New,
        (0, 1) => Phase::FirstQuarter,
        (1, 2) => Phase::Full,
        (2, 3) => Phase::LastQuarter,
        (0, _) => Phase::WaxingCrescent,
        (1, _) => Phase::WaxingGibbous,
        (2, _) => Phase::WaningGibbous,
        _ => Phase::WaningCrescent,
    };

    let sun = sun_longitude(noon);
    let coming = (quadrant(sun_longitude(start)) + 1) % 4;
    let target = coming as f64 * 90.0;

    Sky {
        phase,
        elongation: noon_elongation,
        sun_sign: sign(sun),
        moon_sign: sign(moon_longitude(noon)),
        quarter: quadrant(sun),
        next_new: next_phase(start, 0.0),
        next_full: next_phase(start, 180.0),
        next_quarter: (
            coming,
            next_crossing(start, target, SUN_SPEED, sun_longitude),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Julian day of a time in January 2000 or later, given in UTC.
    fn jd(days_since_2000: f64, hour: f64, minute: f64) -> f64 {
        2_451_544.5 + days_since_2000 + (hour + minute / 60.0) / 24.0
    }

    /// Whether two times are within a quarter of an hour of each other.
    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 15.0 / 1440.0
    }

    #[test]
    fn phases() {
        // New moon of the 6th of January 2000, 18:14 UTC.
        assert!(close(
            next_phase(jd(0.0, 0.0, 0.0), 0.0),
            jd(5.0, 18.0, 14.0)
        ));

        // Full moon of the 24th of December 2026, 01:28 UTC: 9854 days on.
        let full = jd(9854.0, 1.0, 28.0);
        assert!(close(next_phase(jd(9850.0, 0.0, 0.0), 180.0), full));

        assert_eq!(
            sky(jd(9854.0, 0.0, 0.0), jd(9855.0, 0.0, 0.0)).phase,
            Phase::Full
        );

        let before = sky(jd(9852.0, 0.0, 0.0), jd(9853.0, 0.0, 0.0));
        assert_eq!(before.phase, Phase::WaxingGibbous);
        assert!(lit(before.elongation) > 0.9);
    }

    #[test]
    fn sun() {
        // March equinox of 2026, the 20th at 14:46 UTC: 9575 days on.
        let day = sky(jd(9570.0, 0.0, 0.0), jd(9571.0, 0.0, 0.0));
        assert_eq!(SIGNS[day.sun_sign], "Pisces");
        assert_eq!(day.quarter, 3);
        assert_eq!(day.next_quarter.0, 0);
        assert!(close(day.next_quarter.1, jd(9575.0, 14.0, 46.0)));
    }
}
