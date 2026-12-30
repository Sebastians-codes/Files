//! Sizes and dates as the columns show them.

use std::time::{SystemTime, UNIX_EPOCH};

pub fn size(bytes: u64) -> String {
    if bytes < 1000 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 999.5 && unit < 5 {
        value /= 1000.0;
        unit += 1;
    }
    let unit = ["B", "kB", "MB", "GB", "TB", "PB"][unit];
    match value < 9.95 {
        true => format!("{value:.1} {unit}"),
        false => format!("{value:.0} {unit}"),
    }
}

struct Day {
    year: i32,
    month: usize,
    day: i32,
    hour: i32,
    minute: i32,
}

fn local(time: SystemTime) -> Option<Day> {
    let seconds = match time.duration_since(UNIX_EPOCH) {
        Ok(after) => i64::try_from(after.as_secs()).ok()?,
        Err(before) => -i64::try_from(before.duration().as_secs()).ok()?,
    };
    let seconds: libc::time_t = seconds;
    let mut parts = std::mem::MaybeUninit::<libc::tm>::uninit();
    // SAFETY: both pointers are to values of this frame, and `tm` is read only when
    // localtime_r says it filled it.
    let tm = unsafe {
        if libc::localtime_r(&seconds, parts.as_mut_ptr()).is_null() {
            return None;
        }
        parts.assume_init()
    };
    Some(Day {
        year: tm.tm_year + 1900,
        month: tm.tm_mon.clamp(0, 11) as usize,
        day: tm.tm_mday,
        hour: tm.tm_hour,
        minute: tm.tm_min,
    })
}

const MONTHS: [&str; 12] =
    ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// The time of day for today, the day for this year, else the year too.
pub fn date(time: SystemTime, now: SystemTime) -> String {
    let (Some(then), Some(now)) = (local(time), local(now)) else { return String::new() };
    let Day { year, month, day, hour, minute } = then;
    let month_name = MONTHS[month];
    if (year, month, day) == (now.year, now.month, now.day) {
        format!("Today {hour:02}:{minute:02}")
    } else if year == now.year {
        format!("{day} {month_name} {hour:02}:{minute:02}")
    } else {
        format!("{day} {month_name} {year}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_keep_two_or_three_digits() {
        let said = [0, 999, 1000, 9_960, 999_400, 999_600, 3_200_000_000].map(size);
        assert_eq!(said, ["0 B", "999 B", "1.0 kB", "10 kB", "999 kB", "1.0 MB", "3.2 GB"]);
    }
}
