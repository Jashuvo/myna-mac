//! Times and sizes the way people read them.

/// 0:07, 12:34, 1:02:03.
pub fn clock(seconds: i64) -> String {
    let s = seconds.max(0);
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

/// 45 sec, 12 min, 1 hr 5 min.
pub fn long(seconds: f64) -> String {
    let s = seconds.max(0.0).round() as i64;
    let m = (s + 30) / 60;
    if s < 60 {
        format!("{s} sec")
    } else if m < 60 {
        format!("{m} min")
    } else if m % 60 == 0 {
        format!("{} hr", m / 60)
    } else {
        format!("{} hr {} min", m / 60, m % 60)
    }
}

/// The way Finder counts: 1 MB is a million bytes.
pub fn bytes(n: u64) -> String {
    let n = n as f64;
    if n < 1e6 {
        format!("{:.0} KB", n / 1e3)
    } else if n < 1e8 {
        format!("{:.1} MB", n / 1e6)
    } else if n < 1e9 {
        format!("{:.0} MB", n / 1e6)
    } else {
        format!("{:.2} GB", n / 1e9)
    }
}

/// Room for about 32 hours.
pub fn room(seconds: f64) -> String {
    let m = seconds / 60.0;
    if m < 2.0 {
        "The disk is nearly full".into()
    } else if m < 90.0 {
        format!("Room for about {:.0} min", m)
    } else if m < 100.0 * 60.0 {
        format!("Room for about {:.0} hours", (m / 60.0).floor().max(2.0))
    } else {
        "Room for more than 100 hours".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_well() {
        assert_eq!([clock(7), clock(754), clock(3723), clock(-3)], ["0:07", "12:34", "1:02:03", "0:00"]);
        assert_eq!([long(44.6), long(59.0), long(61.0), long(3570.0), long(3600.0), long(3900.0)], ["45 sec", "59 sec", "1 min", "1 hr", "1 hr", "1 hr 5 min"]);
        assert_eq!([bytes(340_000), bytes(2_340_000), bytes(812_000_000), bytes(1_345_000_000)], ["340 KB", "2.3 MB", "812 MB", "1.34 GB"]);
        assert_eq!([room(30.0), room(1800.0), room(7200.0), room(32.6 * 3600.0), room(9e9)], ["The disk is nearly full", "Room for about 30 min", "Room for about 2 hours", "Room for about 32 hours", "Room for more than 100 hours"]);
    }
}
