//! Excel's 1900 date system. Day 60 is the fictitious 1900-02-29.
use std::ops::Range;

fn first(year: i32, month: i32) -> i32 {
    let y = year - 1;
    let days = 365 * y + y / 4 - y / 100 + y / 400;
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let prior = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334][month as usize - 1];
    days + prior + i32::from(month > 2 && leap) - 693593 - i32::from((year, month) < (1900, 3))
}

pub(crate) fn serial(date: &str) -> Option<i32> {
    let mut parts = date.split('-').map(str::parse::<i32>);
    let (year, month, day) = (parts.next()?.ok()?, parts.next()?.ok()?, parts.next()?.ok()?);
    if !(1900..=9999).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) { return None; }
    Some(first(year, month) + day - 1)
}

fn month_start(month: i32) -> i32 {
    first(month / 12, month % 12 + 1)
}

pub(super) fn period(name: &str, today: Option<i32>) -> Option<Range<i32>> {
    let day = today.unwrap_or_else(|| {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        25569 + (now.as_secs() / 86400) as i32
    });
    let sunday = day - (day - 1).rem_euclid(7);
    Some(match name {
        "today" => day..day + 1,
        "yesterday" => day - 1..day,
        "tomorrow" => day + 1..day + 2,
        "last7Days" => day - 6..day + 1,
        "thisWeek" => sunday..sunday + 7,
        "lastWeek" => sunday - 7..sunday,
        "nextWeek" => sunday + 7..sunday + 14,
        "lastMonth" | "thisMonth" | "nextMonth" => {
            let (mut low, mut high) = (1900 * 12, 10000 * 12);
            while high - low > 1 {
                let mid = (low + high) / 2;
                if month_start(mid) <= day { low = mid; } else { high = mid; }
            }
            let m = low + i32::from(name == "nextMonth") - i32::from(name == "lastMonth");
            month_start(m)..month_start(m + 1)
        }
        _ => return None,
    })
}
