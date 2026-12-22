//! Times as people say them, in English, Hindi and Hindi in Latin letters:
//! "tomorrow 9am", "kal subah 9 baje", "आधे घंटे बाद", "साढ़े पाँच बजे शाम", "2026-12-05 18:30".

use anyhow::{bail, Result};
use chrono::{
    DateTime, Datelike, Duration, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Weekday,
};

#[derive(Clone, Copy, PartialEq, Debug)]
enum Part {
    Morning,
    Noon,
    Evening,
    Night,
}

fn weekday(w: &str) -> Option<Weekday> {
    Some(match w {
        "monday" | "mon" | "somvar" | "somwar" | "सोमवार" => Weekday::Mon,
        "tuesday" | "tue" | "tues" | "mangalvar" | "mangalwar" | "मंगलवार" | "मंगल" => {
            Weekday::Tue
        }
        "wednesday" | "wed" | "budhvar" | "budhwar" | "बुधवार" | "बुध" => {
            Weekday::Wed
        }
        "thursday"
        | "thu"
        | "thurs"
        | "guruvar"
        | "guruwar"
        | "brihaspativar"
        | "गुरुवार"
        | "गुरूवार"
        | "बृहस्पतिवार" => Weekday::Thu,
        "friday" | "fri" | "shukravar" | "shukrawar" | "शुक्रवार" => Weekday::Fri,
        "saturday" | "sat" | "shanivar" | "shaniwar" | "शनिवार" => Weekday::Sat,
        "sunday" | "sun" | "ravivar" | "raviwar" | "itvar" | "itwar" | "रविवार" | "इतवार" => {
            Weekday::Sun
        }
        _ => return None,
    })
}

fn month(w: &str) -> Option<u32> {
    const EN: [&str; 12] = [
        "january",
        "february",
        "march",
        "april",
        "may",
        "june",
        "july",
        "august",
        "september",
        "october",
        "november",
        "december",
    ];
    const HI: [&str; 12] = [
        "जनवरी",
        "फरवरी",
        "मार्च",
        "अप्रैल",
        "मई",
        "जून",
        "जुलाई",
        "अगस्त",
        "सितंबर",
        "अक्टूबर",
        "नवंबर",
        "दिसंबर",
    ];
    EN.iter()
        .position(|m| *m == w || w.len() >= 3 && m.starts_with(w))
        .or_else(|| HI.iter().position(|m| *m == w))
        .map(|i| i as u32 + 1)
}

fn part_of_day(w: &str) -> Option<Part> {
    Some(match w {
        "morning" | "subah" | "subha" | "sawere" | "savere" | "सुबह" | "सवेरे" => {
            Part::Morning
        }
        "noon" | "afternoon" | "dopahar" | "dopaher" | "दोपहर" => Part::Noon,
        "evening" | "shaam" | "sham" | "शाम" => Part::Evening,
        "night" | "tonight" | "raat" | "rat" | "रात" => Part::Night,
        _ => return None,
    })
}

/// Numbers said as words, as far as times need them.
fn number(w: &str) -> Option<f64> {
    if let Ok(n) = w.parse::<f64>() {
        return (n >= 0.0 && n.is_finite()).then_some(n);
    }
    Some(match w {
        "one" | "ek" | "एक" | "a" | "an" => 1.0,
        "two" | "do" | "दो" => 2.0,
        "three" | "teen" | "तीन" => 3.0,
        "four" | "char" | "chaar" | "चार" => 4.0,
        "five" | "paanch" | "panch" | "पाँच" | "पांच" => 5.0,
        "six" | "chhah" | "chhe" | "che" | "छह" | "छः" | "छे" => 6.0,
        "seven" | "saat" | "सात" => 7.0,
        "eight" | "aath" | "आठ" => 8.0,
        "nine" | "nau" | "नौ" => 9.0,
        "ten" | "das" | "दस" => 10.0,
        "eleven" | "gyarah" | "gyara" | "ग्यारह" => 11.0,
        "twelve" | "barah" | "bara" | "बारह" => 12.0,
        "fifteen" | "pandrah" | "पंद्रह" | "पन्द्रह" => 15.0,
        "twenty" | "bees" | "बीस" => 20.0,
        "thirty" | "tees" | "तीस" => 30.0,
        "forty" | "chalis" | "चालीस" => 40.0,
        "half" | "aadha" | "aadhe" | "adhe" | "आधा" | "आधे" => 0.5,
        "dedh" | "derh" | "डेढ़" => 1.5,
        "dhai" | "dhaai" | "ढाई" => 2.5,
        _ => return None,
    })
}

/// Seconds in a unit of time.
fn unit(w: &str) -> Option<i64> {
    Some(match w {
        "second" | "seconds" | "sec" | "secs" | "सेकंड" | "सेकेंड" => 1,
        "minute" | "minutes" | "min" | "mins" | "m" | "मिनट" | "मिनटों" => 60,
        "hour" | "hours" | "hr" | "hrs" | "h" | "ghanta" | "ghante" | "ghanton" | "घंटा" | "घंटे"
        | "घंटों" | "घण्टे" => 3_600,
        "day" | "days" | "din" | "दिन" | "दिनों" => 86_400,
        "week" | "weeks" | "hafta" | "hafte" | "हफ्ता" | "हफ्ते" | "हफ़्ते" => {
            7 * 86_400
        }
        _ => return None,
    })
}

fn words(s: &str) -> Vec<String> {
    let plain: String = s
        .trim()
        .chars()
        .map(|c| match c {
            '०'..='९' => char::from(b'0' + (c as u32 - '०' as u32) as u8),
            c => c,
        })
        .collect::<String>()
        .to_lowercase()
        // A dotted letter is written in one sign or in two.
        .replace('\u{095C}', "\u{0921}\u{093C}")
        .replace('\u{095D}', "\u{0922}\u{093C}")
        .replace('\u{095E}', "\u{092B}\u{093C}")
        .replace("a.m.", "am")
        .replace("p.m.", "pm");
    let mut out: Vec<String> = Vec::new();
    for raw in plain.split(|c: char| c.is_whitespace() || matches!(c, ',' | '|' | '।' | '(' | ')'))
    {
        let raw = raw.trim_matches(['.', ';', '!', '?', '"', '\'']);
        // "9am", "20min", "5th": the number apart from what is stuck to it.
        let digits = raw
            .find(|c: char| !c.is_ascii_digit() && !matches!(c, ':' | '.' | '-' | '/'))
            .unwrap_or(raw.len());
        if digits > 0
            && digits < raw.len()
            && raw[..1].chars().all(|c| c.is_ascii_digit())
            && !(raw.contains('-') && raw[digits..].starts_with('t'))
        {
            out.push(raw[..digits].to_owned());
            out.push(raw[digits..].to_owned());
        } else if !raw.is_empty() {
            out.push(raw.to_owned());
        }
    }
    out
}

fn local(d: NaiveDate, t: NaiveTime) -> Result<DateTime<Local>> {
    match Local.from_local_datetime(&NaiveDateTime::new(d, t)) {
        chrono::LocalResult::Single(x) | chrono::LocalResult::Ambiguous(x, _) => Ok(x),
        chrono::LocalResult::None => bail!("that time does not exist on that day"),
    }
}

/// When that is. Always in the future; what cannot be understood is an error, never a guess.
pub fn parse(said: &str, now: DateTime<Local>) -> Result<DateTime<Local>> {
    let text = said.trim();
    if let Ok(t) = DateTime::parse_from_rfc3339(text) {
        return future(t.with_timezone(&Local), now, said);
    }
    for f in [
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M",
        "%Y-%m-%dT%H:%M",
        "%d/%m/%Y %H:%M",
        "%d-%m-%Y %H:%M",
        "%Y-%m-%d %I:%M %p",
        "%d/%m/%Y %I:%M %p",
    ] {
        if let Ok(t) = NaiveDateTime::parse_from_str(text, f) {
            return future(local(t.date(), t.time())?, now, said);
        }
    }
    let w = words(text);
    if w.is_empty() {
        bail!("give a time, e.g. \"tomorrow 9:00\" or \"in 20 minutes\"");
    }
    let mut date: Option<NaiveDate> = None;
    let mut part: Option<Part> = None;
    let mut clock: Option<(u32, u32)> = None;
    let mut half: Option<bool> = None; // am = false, pm = true
    let mut after = Duration::zero();
    let mut relative = false;
    // साढ़े = half past, सवा = quarter past, पौने = quarter to
    let mut quarter = 0i64;
    let mut bare: Vec<(usize, f64)> = Vec::new();
    let mut unknown: Vec<&str> = Vec::new();
    let today = now.date_naive();
    let mut i = 0;
    while i < w.len() {
        let x = w[i].as_str();
        let next = w.get(i + 1).map(String::as_str);
        if let (Some(n), Some(u)) = (number(x), next.and_then(unit)) {
            // "5 din": five days; "half an hour": the number before counts.
            let mut n = n + if quarter == 30 {
                0.5
            } else if quarter == 15 {
                0.25
            } else if quarter == -15 {
                -0.25
            } else {
                0.0
            };
            quarter = 0;
            if x == "an" || x == "a" {
                if let Some((_, h)) = bare.pop().filter(|(at, h)| *at + 1 == i && *h == 0.5) {
                    n = h;
                }
            }
            after += Duration::milliseconds((n * u as f64 * 1000.0) as i64);
            relative = true;
            i += 2;
            continue;
        }
        if let Some(d) = weekday(x) {
            let mut ahead = (i64::from(d.num_days_from_monday())
                - i64::from(today.weekday().num_days_from_monday()))
            .rem_euclid(7);
            if ahead == 0 && i > 0 && matches!(w[i - 1].as_str(), "next" | "agle" | "अगले")
            {
                ahead = 7;
            }
            date = Some(today + Duration::days(ahead));
        } else if let Some(p) = part_of_day(x) {
            part = Some(p);
            if x == "tonight" {
                date = Some(today);
            }
            if x == "noon" && clock.is_none() && bare.is_empty() && next.is_none() {
                clock = Some((12, 0));
            }
        } else if let Some(m) = month(x) {
            // "5 december" or "december 5"
            let day = bare.pop().map(|(_, n)| n).or_else(|| {
                let n = next.and_then(number);
                if n.is_some() {
                    i += 1;
                }
                n
            });
            let Some(day) = day else {
                bail!("which day of {x}? (in {said:?})")
            };
            let make = |y: i32| NaiveDate::from_ymd_opt(y, m, day as u32);
            date = make(today.year())
                .filter(|d| *d >= today)
                .or_else(|| make(today.year() + 1));
            if date.is_none() {
                bail!("{said:?} is not a day that exists");
            }
        } else if let Ok(d) = NaiveDate::parse_from_str(x, "%Y-%m-%d")
            .or_else(|_| NaiveDate::parse_from_str(x, "%d/%m/%Y"))
            .or_else(|_| NaiveDate::parse_from_str(x, "%d-%m-%Y"))
        {
            date = Some(d);
        } else if let Some((h, m)) = x.split_once([':', '.']).and_then(|(h, m)| {
            Some((
                h.parse::<u32>().ok()?,
                m.parse::<u32>().ok().filter(|_| m.len() == 2)?,
            ))
        }) {
            if h > 24 || m > 59 {
                bail!("{x} is not a time");
            }
            clock = Some((h % 24, m));
        } else if let Some(n) = number(x).filter(|_| !matches!(x, "a" | "an")) {
            if matches!(
                next,
                Some("baje" | "bje" | "बजे" | "o'clock" | "oclock" | "am" | "pm")
            ) && n.fract() == 0.0
                && n <= 24.0
            {
                clock = Some((n as u32 % 24, 0));
            } else if matches!(next, Some("baje" | "बजे")) && (n == 1.5 || n == 2.5) {
                clock = Some((n as u32, 30));
            } else {
                bare.push((i, n));
            }
        } else {
            match x {
                "today" | "aaj" | "आज" => date = Some(today),
                "tomorrow" | "tmrw" | "kal" | "कल" => date = Some(today + Duration::days(1)),
                "parso" | "parson" | "परसों" | "परसो" => {
                    date = Some(today + Duration::days(2))
                }
                "after" if next == Some("tomorrow") => {
                    date = Some(today + Duration::days(2));
                    i += 1;
                }
                "am" => half = Some(false),
                "pm" => half = Some(true),
                "midnight" | "aadhiraat" | "आधीरात" => {
                    clock = Some((0, 0));
                    date = date.or(Some(today + Duration::days(1)));
                }
                "now" | "abhi" | "अभी" => relative = true,
                "sadhe" | "saadhe" | "साढ़े" => quarter = 30,
                "sava" | "sawa" | "सवा" => quarter = 15,
                "paune" | "पौने" => quarter = -15,
                "in" | "at" | "on" | "by" | "the" | "of" | "after" | "from" | "this" | "next"
                | "day" | "and" | "ko" | "ke" | "me" | "mein" | "par" | "pe" | "baad" | "bad"
                | "baje" | "bje" | "o'clock" | "oclock" | "se" | "agle" | "अगले" | "इस" | "को"
                | "के" | "में" | "पर" | "बाद" | "बजे" | "तक" | "st" | "nd" | "rd" | "th" | "तारीख"
                | "tarikh" | "hi" | "ही" | "thik" | "ठीक" | "exactly" | "sharp" => {}
                _ => unknown.push(x),
            }
        }
        i += 1;
    }
    if !unknown.is_empty() {
        bail!("could not understand {:?} in the time {said:?}; write it like \"2026-12-05 18:30\", \"tomorrow 9:00\" or \"in 20 minutes\"", unknown.join(" "));
    }
    if relative {
        if clock.is_some() || date.is_some() || after < Duration::zero() {
            bail!("{said:?} says both a length of time and a point in time; give one of them");
        }
        return future(now + after.max(Duration::seconds(1)), now, said);
    }
    if clock.is_none() {
        if let Some((_, n)) = bare.pop().filter(|(_, n)| n.fract() == 0.0 && *n <= 24.0) {
            clock = Some((n as u32 % 24, 0));
        }
    }
    if !bare.is_empty() {
        bail!("could not understand the number in {said:?}");
    }
    if clock.is_none() && date.is_none() && part.is_none() {
        bail!("could not understand the time {said:?}; write it like \"2026-12-05 18:30\", \"tomorrow 9:00\" or \"in 20 minutes\"");
    }
    let told = clock.is_some();
    let (h, m) = clock.unwrap_or(match part {
        Some(Part::Noon) => (14, 0),
        Some(Part::Evening) => (18, 0),
        Some(Part::Night) => (21, 0),
        _ => (9, 0),
    });
    let minutes = i64::from(h) * 60 + i64::from(m) + quarter;
    let (h, m) = (
        (minutes.rem_euclid(24 * 60) / 60) as u32,
        (minutes.rem_euclid(60)) as u32,
    );
    let mut next_day = false;
    // 9 in the morning or in the evening?
    let sure = half.is_some() || part.is_some() || h > 12 || h == 0 || !told;
    let hour = match (half, part) {
        (Some(true), _) if h < 12 => h + 12,
        (Some(false), _) if h == 12 => 0,
        (Some(_), _) => h,
        (None, Some(Part::Noon)) if (1..=5).contains(&h) => h + 12,
        (None, Some(Part::Evening)) if (3..=11).contains(&h) => h + 12,
        (None, Some(Part::Night)) if (6..=11).contains(&h) => h + 12,
        (None, Some(Part::Night)) if h == 12 || h <= 5 => {
            next_day = true;
            h % 12
        }
        _ => h,
    };
    let at = |d: NaiveDate, hour: u32| -> Result<DateTime<Local>> {
        local(d, NaiveTime::from_hms_opt(hour, m, 0).unwrap_or_default())
    };
    match date {
        Some(d) => {
            let d = if next_day { d + Duration::days(1) } else { d };
            if sure {
                // "Monday" on a Monday whose time is over is the next one.
                let t = at(d, hour)?;
                if t <= now && d == today && w.iter().any(|x| weekday(x).is_some()) {
                    return at(d + Duration::days(7), hour);
                }
                return future(t, now, said);
            }
            // Nobody means 3 at night when they say "tomorrow at 3".
            let guess = if (1..=6).contains(&hour) {
                hour + 12
            } else {
                hour
            };
            let t = at(d, guess)?;
            if t <= now && guess < 12 {
                return future(at(d, guess + 12)?, now, said);
            }
            future(t, now, said)
        }
        None => {
            if sure {
                let t = at(
                    if next_day {
                        today + Duration::days(1)
                    } else {
                        today
                    },
                    hour,
                )?;
                return Ok(if t > now {
                    t
                } else {
                    at(t.date_naive() + Duration::days(1), hour)?
                });
            }
            // The next time the clock shows that, but not at night.
            let mut options: Vec<DateTime<Local>> = Vec::new();
            for d in 0..=1 {
                for h in [hour % 12, hour % 12 + 12] {
                    if (6..=23).contains(&h) {
                        options.push(at(today + Duration::days(d), h)?);
                    }
                }
            }
            options.sort();
            match options.into_iter().find(|t| *t > now) {
                Some(t) => Ok(t),
                None => bail!("could not place {said:?}"),
            }
        }
    }
}

fn future(t: DateTime<Local>, now: DateTime<Local>, said: &str) -> Result<DateTime<Local>> {
    if t <= now {
        bail!(
            "{said:?} is {}, which is already over (it is {} now)",
            t.format("%a %d %b %Y %H:%M"),
            now.format("%a %d %b %Y %H:%M")
        );
    }
    Ok(t)
}

/// "Wed 02 Dec 2026 09:00 (in 18 h 30 min)"
pub fn show(t: DateTime<Local>, now: DateTime<Local>) -> String {
    let mins = ((t - now).num_seconds().max(0) + 59) / 60;
    let left = match mins {
        0..=59 => format!("in {mins} min"),
        60..=2879 => format!("in {} h {} min", mins / 60, mins % 60),
        _ => format!("in {} days", mins / 1440),
    };
    format!("{} ({left})", t.format("%a %d %b %Y %H:%M"))
}

/// The cron line for "every day / weekday / week / month at that time".
pub fn cron(repeat: &str, t: DateTime<Local>) -> Option<String> {
    use chrono::Timelike;
    let (m, h) = (t.minute(), t.hour());
    Some(match repeat {
        "hourly" => format!("{m} * * * *"),
        "daily" => format!("{m} {h} * * *"),
        "weekdays" => format!("{m} {h} * * 1-5"),
        "weekly" => format!("{m} {h} * * {}", t.weekday().num_days_from_sunday()),
        "monthly" => format!("{m} {h} {} * *", t.day()),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<Local> {
        Local.with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap()
    }

    #[test]
    fn times_as_people_say_them() {
        // Tuesday, 1 December 2026, half past two in the afternoon.
        let now = at(2026, 12, 1, 14, 30);
        let is = |said: &str, y, mo, d, h, mi| {
            assert_eq!(
                parse(said, now).unwrap_or_else(|e| panic!("{said}: {e}")),
                at(y, mo, d, h, mi),
                "{said}"
            )
        };
        is("tomorrow 9am", 2026, 12, 2, 9, 0);
        is("kal subah 9 baje", 2026, 12, 2, 9, 0);
        is("कल सुबह ९ बजे", 2026, 12, 2, 9, 0);
        is("aaj shaam 6 baje", 2026, 12, 1, 18, 0);
        is("शाम साढ़े पाँच बजे", 2026, 12, 1, 17, 30);
        is("raat 10 baje", 2026, 12, 1, 22, 0);
        is("रात 12 बजे", 2026, 12, 2, 0, 0);
        is("पौने 8 बजे शाम", 2026, 12, 1, 19, 45);
        is("sava 4 baje", 2026, 12, 1, 16, 15);
        is("5 baje", 2026, 12, 1, 17, 0);
        is("2 बजे", 2026, 12, 2, 14, 0);
        is("17:45", 2026, 12, 1, 17, 45);
        is("9:15", 2026, 12, 1, 21, 15);
        is("at 8 am", 2026, 12, 2, 8, 0);
        is("in 20 minutes", 2026, 12, 1, 14, 50);
        is("20min", 2026, 12, 1, 14, 50);
        is("2 ghante baad", 2026, 12, 1, 16, 30);
        is("आधे घंटे बाद", 2026, 12, 1, 15, 0);
        is("डेढ़ घंटे में", 2026, 12, 1, 16, 0);
        is("half an hour", 2026, 12, 1, 15, 0);
        is("in an hour", 2026, 12, 1, 15, 30);
        is("1 hour 15 minutes", 2026, 12, 1, 15, 45);
        is("3 din baad", 2026, 12, 4, 14, 30);
        is("parso dopahar 1 baje", 2026, 12, 3, 13, 0);
        is("day after tomorrow at 3", 2026, 12, 3, 15, 0);
        is("friday 10:00", 2026, 12, 4, 10, 0);
        is("सोमवार सुबह 11 बजे", 2026, 12, 7, 11, 0);
        is("tuesday 9am", 2026, 12, 8, 9, 0);
        is("next tuesday 4pm", 2026, 12, 8, 16, 0);
        is("5 december 6pm", 2026, 12, 5, 18, 0);
        is("dec 25th 8:00", 2026, 12, 25, 8, 0);
        is("3 जनवरी सुबह 10 बजे", 2027, 1, 3, 10, 0);
        is("2026-12-05 18:30", 2026, 12, 5, 18, 30);
        is("2026-12-05T18:30", 2026, 12, 5, 18, 30);
        is("05/12/2026 9pm", 2026, 12, 5, 21, 0);
        is("tomorrow", 2026, 12, 2, 9, 0);
        is("tomorrow evening", 2026, 12, 2, 18, 0);
        is("tonight", 2026, 12, 1, 21, 0);
        is("noon", 2026, 12, 2, 12, 0);
        for wrong in [
            "",
            "soon",
            "25:00",
            "today 9am",
            "2020-01-01 10:00",
            "32 december 9am",
            "kabhi bhi",
            "in some time",
            "tomorrow in 5 minutes",
        ] {
            assert!(
                parse(wrong, now).is_err(),
                "{wrong:?} -> {:?}",
                parse(wrong, now)
            );
        }
        assert_eq!(
            show(at(2026, 12, 2, 9, 0), now),
            "Wed 02 Dec 2026 09:00 (in 18 h 30 min)"
        );
        assert_eq!(
            cron("weekly", at(2026, 12, 6, 7, 5)).as_deref(),
            Some("5 7 * * 0")
        );
        assert_eq!(
            (cron("daily", now).as_deref(), cron("sometimes", now)),
            (Some("30 14 * * *"), None)
        );
    }
}
