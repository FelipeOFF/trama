//! When a message was sent, as the card of the rail of messages tells it (#171): how long ago,
//! then the day and the time, as "8 minutes ago (today at 12:30 PM)".

use jiff::{Unit, Zoned};
use trama_core::Timestamp;

/// How long before `now` the message was sent, and the day and time it was, on `now`'s clock.
pub fn sent_label(sent: Timestamp, now: &Zoned) -> String {
    let Ok(at) = jiff::Timestamp::from_millisecond(sent.as_millis()) else {
        return String::new();
    };
    let at = at.to_zoned(now.time_zone().clone());
    format!("{} ({})", relative(&at, now), absolute(&at, now))
}

fn relative(at: &Zoned, now: &Zoned) -> String {
    let minutes = (now.timestamp().as_second() - at.timestamp().as_second()).max(0) / 60;
    let days = now
        .date()
        .since((Unit::Day, at.date()))
        .map_or(0, |span| span.get_days());
    let months = now
        .date()
        .since((Unit::Month, at.date()))
        .map_or(0, |span| span.get_months());
    match () {
        () if minutes < 1 => "just now".to_owned(),
        () if minutes < 60 => ago(minutes, "minute"),
        () if minutes < 24 * 60 => ago(minutes / 60, "hour"),
        () if days < 7 => ago(i64::from(days.max(1)), "day"),
        () if months < 1 => ago(i64::from(days / 7), "week"),
        () if months < 12 => ago(i64::from(months), "month"),
        () => ago(i64::from(months / 12), "year"),
    }
}

fn ago(count: i64, unit: &str) -> String {
    if count == 1 {
        format!("1 {unit} ago")
    } else {
        format!("{count} {unit}s ago")
    }
}

fn absolute(at: &Zoned, now: &Zoned) -> String {
    let time = at.strftime("%-I:%M %p");
    let today = now.date();
    let day = if at.date() == today {
        "today".to_owned()
    } else if today
        .yesterday()
        .is_ok_and(|yesterday| yesterday == at.date())
    {
        "yesterday".to_owned()
    } else if at.year() == today.year() {
        at.strftime("%b %-d").to_string()
    } else {
        at.strftime("%b %-d, %Y").to_string()
    };
    format!("{day} at {time}")
}
