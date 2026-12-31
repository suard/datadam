//! Popup that picks a date, a time or both for a row editor field. Picking
//! writes the value into the field; typing in the field moves the popup.
//! Values use MySQL's text forms: `2026-12-23`, `14:05:00`,
//! `2026-12-23 14:05:00`, with any fraction of a second kept.

use iced::widget::{button, column, container, row, space, text, text_input, tooltip};
use iced::{Alignment, Element, Fill, Length};
use jiff::ToSpan;
use jiff::civil::{Date, DateTime};

use crate::ui::navigator::tip;
use crate::ui::style;
use crate::ui::widgets::enter_once;

const DAY_WIDTH: f32 = 36.0;
const DAY_HEIGHT: f32 = 30.0;

/// What the field holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Date,
    Time,
    DateTime,
}

impl Kind {
    fn has_date(self) -> bool {
        self != Kind::Time
    }

    fn has_time(self) -> bool {
        self != Kind::Date
    }
}

#[derive(Debug, Clone)]
pub enum PickerMessage {
    PrevMonth,
    NextMonth,
    Day(Date),
    Hour(String),
    Minute(String),
    Second(String),
    /// Today, or the current time.
    Now,
    Done,
}

/// What the row editor does after the popup handled a message.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    /// New text for the field.
    pub text: Option<String>,
    pub close: bool,
}

pub struct DatePicker {
    /// The row editor field it belongs to.
    pub field: usize,
    pub kind: Kind,
    /// The first day of the month on show.
    month: Date,
    /// The picked day; `None` while the field holds no date.
    date: Option<Date>,
    hour: String,
    minute: String,
    second: String,
    /// Fraction of a second from the field (`.123`), kept as it is.
    fraction: String,
}

/// A value read from the field.
#[derive(Debug, PartialEq, Eq)]
struct Parsed {
    date: Option<Date>,
    time: Option<(i8, i8, i8)>,
    fraction: String,
}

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

impl DatePicker {
    /// Opens on the value in `text`, or on `now` when it holds none.
    pub fn open(field: usize, kind: Kind, text: &str, now: DateTime) -> Self {
        let mut p = Self {
            field,
            kind,
            month: now.date().first_of_month(),
            date: None,
            hour: "00".into(),
            minute: "00".into(),
            second: "00".into(),
            fraction: String::new(),
        };
        p.sync(text);
        p
    }

    /// The field was typed in: show what it holds now. A value that does not
    /// read (yet) changes nothing.
    pub fn sync(&mut self, text: &str) {
        let Some(parsed) = parse(self.kind, text) else {
            return;
        };
        if let Some(d) = parsed.date {
            self.date = Some(d);
            self.month = d.first_of_month();
        }
        if let Some((h, m, s)) = parsed.time {
            self.hour = two(h);
            self.minute = two(m);
            self.second = two(s);
        }
        self.fraction = parsed.fraction;
    }

    pub fn update(&mut self, message: PickerMessage, now: DateTime) -> Outcome {
        match message {
            PickerMessage::PrevMonth => {
                if self.month > Date::constant(1000, 1, 1) {
                    self.month = self.month.saturating_sub(1.month()).first_of_month();
                }
                Outcome::default()
            }
            PickerMessage::NextMonth => {
                if self.month < Date::constant(9999, 12, 1) {
                    self.month = self.month.saturating_add(1.month()).first_of_month();
                }
                Outcome::default()
            }
            PickerMessage::Day(d) => {
                self.date = Some(d);
                self.month = d.first_of_month();
                Outcome {
                    text: self.text(),
                    close: self.kind == Kind::Date,
                }
            }
            PickerMessage::Hour(v) => self.set_time(v, 23, now, |p| &mut p.hour),
            PickerMessage::Minute(v) => self.set_time(v, 59, now, |p| &mut p.minute),
            PickerMessage::Second(v) => self.set_time(v, 59, now, |p| &mut p.second),
            PickerMessage::Now => {
                self.date = Some(now.date());
                self.month = now.date().first_of_month();
                self.hour = two(now.hour());
                self.minute = two(now.minute());
                self.second = two(now.second());
                self.fraction.clear();
                Outcome {
                    text: self.text(),
                    close: false,
                }
            }
            PickerMessage::Done => Outcome {
                text: None,
                close: true,
            },
        }
    }

    fn set_time(
        &mut self,
        value: String,
        max: i8,
        now: DateTime,
        part: impl Fn(&mut Self) -> &mut String,
    ) -> Outcome {
        let fits = value.len() <= 2
            && value.chars().all(|c| c.is_ascii_digit())
            && (value.is_empty() || value.parse::<i8>().is_ok_and(|n| n <= max));
        if !fits {
            return Outcome::default();
        }
        *part(self) = value;
        if self.kind.has_date() && self.date.is_none() {
            self.date = Some(now.date());
            self.month = now.date().first_of_month();
        }
        Outcome {
            text: self.text(),
            close: false,
        }
    }

    /// The value in MySQL's form; `None` while a needed date is missing.
    fn text(&self) -> Option<String> {
        let num = |s: &str| s.parse::<i8>().unwrap_or(0);
        let time = format!(
            "{:02}:{:02}:{:02}{}",
            num(&self.hour),
            num(&self.minute),
            num(&self.second),
            self.fraction
        );
        if !self.kind.has_date() {
            return Some(time);
        }
        let d = self.date?;
        let date = format!("{:04}-{:02}-{:02}", d.year(), d.month(), d.day());
        Some(if self.kind.has_time() {
            format!("{date} {time}")
        } else {
            date
        })
    }

    /// The month on show, as `December 2026`.
    pub fn month_label(&self) -> String {
        format!(
            "{} {}",
            MONTHS[(self.month.month() - 1) as usize],
            self.month.year()
        )
    }

    /// Six weeks, Monday first, around the month on show.
    pub fn weeks(&self) -> Vec<[Date; 7]> {
        let back = self.month.weekday().to_monday_zero_offset();
        let start = self.month.saturating_sub(i64::from(back).days());
        (0..6)
            .map(|w| std::array::from_fn(|d| start.saturating_add((w * 7 + d as i64).days())))
            .collect()
    }

    /// The picked day.
    pub fn selected(&self) -> Option<Date> {
        self.date
    }

    /// The first day of the month on show.
    pub fn month(&self) -> Date {
        self.month
    }

    /// The hour, minute and second boxes as typed.
    pub fn time_parts(&self) -> (&str, &str, &str) {
        (&self.hour, &self.minute, &self.second)
    }
}

impl DatePicker {
    /// The popup for the field `name`; `today` is marked in the calendar.
    pub fn view<'a>(&'a self, name: &str, today: Date) -> Element<'a, PickerMessage> {
        let what = match self.kind {
            Kind::Date => "Pick a date",
            Kind::Time => "Pick a time",
            Kind::DateTime => "Pick a date and time",
        };
        let mut body = column![
            column![
                text(what).size(style::size::TITLE).font(style::BOLD),
                text(name.to_string())
                    .size(style::size::SMALL)
                    .font(style::MONO)
                    .style(style::weak_text),
            ]
            .spacing(2)
        ]
        .spacing(12);
        if self.kind.has_date() {
            body = body.push(self.calendar(today));
        }
        if self.kind.has_time() {
            let part = |value: &'a str, hint: &'a str, msg: fn(String) -> PickerMessage| {
                enter_once(
                    text_input(hint, value)
                        .on_input(msg)
                        .on_submit(PickerMessage::Done)
                        .font(style::MONO)
                        .width(Length::Fixed(46.0)),
                )
            };
            body = body.push(
                row![
                    text("Time").width(Fill),
                    part(&self.hour, "HH", PickerMessage::Hour),
                    text(":"),
                    part(&self.minute, "MM", PickerMessage::Minute),
                    text(":"),
                    part(&self.second, "SS", PickerMessage::Second),
                ]
                .spacing(4)
                .align_y(Alignment::Center),
            );
        }
        let now = if self.kind == Kind::Date {
            "Today"
        } else {
            "Now"
        };
        body = body.push(
            row![
                tooltip(
                    button(now)
                        .style(style::secondary)
                        .on_press(PickerMessage::Now),
                    tip("From this computer's clock".to_string()),
                    tooltip::Position::Top,
                ),
                space().width(Fill),
                button("Done")
                    .style(style::primary)
                    .on_press(PickerMessage::Done),
            ]
            .spacing(8),
        );
        container(body)
            .padding(16)
            .width(Length::Fixed(DAY_WIDTH * 7.0 + 32.0 + 12.0))
            .style(style::popup)
            .into()
    }

    fn calendar(&self, today: Date) -> Element<'_, PickerMessage> {
        let nav = |label: &'static str, msg: PickerMessage| {
            button(text(label).center().width(Fill))
                .width(Length::Fixed(DAY_WIDTH))
                .style(style::flat)
                .on_press(msg)
        };
        let header = row![
            nav("‹", PickerMessage::PrevMonth),
            text(self.month_label())
                .font(style::BOLD)
                .center()
                .width(Fill),
            nav("›", PickerMessage::NextMonth),
        ]
        .align_y(Alignment::Center);
        let weekdays = row(["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"].map(|d| {
            text(d)
                .size(style::size::SMALL)
                .style(style::weak_text)
                .center()
                .width(Length::Fixed(DAY_WIDTH))
                .into()
        }))
        .spacing(2);
        let selected = self.date;
        let shown = self.month.month();
        let weeks = column(self.weeks().into_iter().map(|week| {
            row(week.map(|d| {
                let picked = selected == Some(d);
                let outside = d.month() != shown;
                let is_today = d == today;
                button(
                    text(d.day().to_string())
                        .center()
                        .width(Fill)
                        .style(move |t| {
                            if picked {
                                text::Style::default()
                            } else if outside {
                                style::weak_text(t)
                            } else if is_today {
                                style::accent_text(t)
                            } else {
                                text::Style::default()
                            }
                        }),
                )
                .width(Length::Fixed(DAY_WIDTH))
                .height(Length::Fixed(DAY_HEIGHT))
                .padding(0)
                .style(move |t, st| {
                    if picked {
                        style::toggle(true)(t, st)
                    } else {
                        style::flat(t, st)
                    }
                })
                .on_press(PickerMessage::Day(d))
                .into()
            }))
            .spacing(2)
            .into()
        }))
        .spacing(2);
        column![header, weekdays, weeks].spacing(6).into()
    }
}

fn two(n: i8) -> String {
    format!("{n:02}")
}

fn parse(kind: Kind, text: &str) -> Option<Parsed> {
    let t = text.trim();
    let (date, time) = match kind {
        Kind::Date => (Some(parse_date(t)?), None),
        Kind::Time => (None, Some(parse_time(t)?)),
        Kind::DateTime => {
            let (d, tm) = t.split_once([' ', 'T']).unwrap_or((t, ""));
            let time = if tm.trim().is_empty() {
                ((0, 0, 0), String::new())
            } else {
                parse_time(tm.trim())?
            };
            (Some(parse_date(d)?), Some(time))
        }
    };
    let (time, fraction) = match time {
        Some((t, f)) => (Some(t), f),
        None => (None, String::new()),
    };
    Some(Parsed {
        date,
        time,
        fraction,
    })
}

fn parse_date(s: &str) -> Option<Date> {
    let mut parts = s.split('-');
    let (y, m, d) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || y.len() != 4 || m.len() != 2 || d.len() != 2 {
        return None;
    }
    Date::new(y.parse().ok()?, m.parse().ok()?, d.parse().ok()?).ok()
}

/// `HH:MM[:SS][.fraction]` within a day.
fn parse_time(s: &str) -> Option<((i8, i8, i8), String)> {
    let (main, frac) = s.split_once('.').unwrap_or((s, ""));
    if !frac.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let parts: Vec<&str> = main.split(':').collect();
    if !(2..=3).contains(&parts.len()) {
        return None;
    }
    let num = |p: &str, max: i8| -> Option<i8> {
        if p.is_empty() || p.len() > 2 || !p.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        p.parse::<i8>().ok().filter(|n| *n <= max)
    };
    let h = num(parts[0], 23)?;
    let m = num(parts[1], 59)?;
    let sec = match parts.get(2) {
        Some(p) => num(p, 59)?,
        None => 0,
    };
    let fraction = if frac.is_empty() {
        String::new()
    } else {
        format!(".{frac}")
    };
    Some(((h, m, sec), fraction))
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    fn now() -> DateTime {
        date(2026, 12, 23).at(14, 5, 9, 0)
    }

    fn picked(p: &mut DatePicker, m: PickerMessage) -> Option<String> {
        p.update(m, now()).text
    }

    #[test]
    fn reads_mysql_values() {
        assert_eq!(
            parse(Kind::DateTime, "2025-02-03 04:05:06.789"),
            Some(Parsed {
                date: Some(date(2025, 2, 3)),
                time: Some((4, 5, 6)),
                fraction: ".789".into(),
            })
        );
        assert_eq!(
            parse(Kind::Date, " 2025-02-03 "),
            Some(Parsed {
                date: Some(date(2025, 2, 3)),
                time: None,
                fraction: String::new(),
            })
        );
        assert_eq!(
            parse(Kind::Time, "23:59"),
            Some(Parsed {
                date: None,
                time: Some((23, 59, 0)),
                fraction: String::new(),
            })
        );
        for bad in [
            "",
            "0000-00-00",
            "2025-13-01",
            "yesterday",
            "25:00:00",
            "838:59:59",
        ] {
            assert_eq!(parse(Kind::DateTime, bad), None, "{bad}");
            assert_eq!(parse(Kind::Time, bad), None, "{bad}");
        }
    }

    #[test]
    fn opens_on_the_fields_value_or_on_today() {
        let p = DatePicker::open(0, Kind::DateTime, "2025-02-03 04:05:06", now());
        assert_eq!(p.month_label(), "February 2025");
        assert_eq!(p.date, Some(date(2025, 2, 3)));
        assert_eq!((p.hour.as_str(), p.minute.as_str()), ("04", "05"));

        let p = DatePicker::open(0, Kind::DateTime, "0000-00-00 00:00:00", now());
        assert_eq!(p.month_label(), "December 2026");
        assert_eq!(p.date, None, "opening changes nothing");
    }

    #[test]
    fn picking_a_day_keeps_the_time_and_its_fraction() {
        let mut p = DatePicker::open(0, Kind::DateTime, "2025-02-03 04:05:06.5", now());
        assert_eq!(
            picked(&mut p, PickerMessage::Day(date(2025, 2, 14))).as_deref(),
            Some("2025-02-14 04:05:06.5")
        );
    }

    #[test]
    fn picking_a_date_closes_the_popup() {
        let mut p = DatePicker::open(0, Kind::Date, "", now());
        let out = p.update(PickerMessage::Day(date(2026, 12, 1)), now());
        assert_eq!(
            out,
            Outcome {
                text: Some("2026-12-01".into()),
                close: true
            }
        );
        let mut p = DatePicker::open(0, Kind::DateTime, "", now());
        assert!(!p.update(PickerMessage::Day(date(2026, 12, 1)), now()).close);
    }

    #[test]
    fn typing_a_time_pads_it_and_refuses_nonsense() {
        let mut p = DatePicker::open(0, Kind::Time, "10:00:00", now());
        assert_eq!(
            picked(&mut p, PickerMessage::Hour("7".into())).as_deref(),
            Some("07:00:00")
        );
        assert_eq!(picked(&mut p, PickerMessage::Minute("61".into())), None);
        assert_eq!(picked(&mut p, PickerMessage::Second("x".into())), None);
        assert_eq!(p.minute, "00");
        assert_eq!(
            picked(&mut p, PickerMessage::Minute("".into())).as_deref(),
            Some("07:00:00"),
            "an emptied box counts as 00"
        );
    }

    #[test]
    fn a_time_without_a_date_takes_today() {
        let mut p = DatePicker::open(0, Kind::DateTime, "", now());
        assert_eq!(
            picked(&mut p, PickerMessage::Hour("9".into())).as_deref(),
            Some("2026-12-23 09:00:00")
        );
    }

    #[test]
    fn now_fills_in_the_current_value() {
        for (kind, expect) in [
            (Kind::Date, "2026-12-23"),
            (Kind::Time, "14:05:09"),
            (Kind::DateTime, "2026-12-23 14:05:09"),
        ] {
            let mut p = DatePicker::open(0, kind, "2001-01-01 01:01:01.25", now());
            assert_eq!(picked(&mut p, PickerMessage::Now).as_deref(), Some(expect));
        }
    }

    #[test]
    fn months_go_back_and_forth_over_the_year() {
        let mut p = DatePicker::open(0, Kind::Date, "2026-12-23", now());
        assert_eq!(picked(&mut p, PickerMessage::NextMonth), None);
        assert_eq!(p.month_label(), "January 2027");
        p.update(PickerMessage::PrevMonth, now());
        p.update(PickerMessage::PrevMonth, now());
        assert_eq!(p.month_label(), "November 2026");
    }

    #[test]
    fn months_stay_within_mysqls_years() {
        let mut p = DatePicker::open(0, Kind::Date, "1000-01-15", now());
        p.update(PickerMessage::PrevMonth, now());
        assert_eq!(p.month_label(), "January 1000");
        let mut p = DatePicker::open(0, Kind::Date, "9999-12-15", now());
        p.update(PickerMessage::NextMonth, now());
        assert_eq!(p.month_label(), "December 9999");
    }

    #[test]
    fn weeks_start_on_monday_around_the_month() {
        let p = DatePicker::open(0, Kind::Date, "2026-12-23", now());
        let weeks = p.weeks();
        assert_eq!(weeks.len(), 6);
        // 1 December 2026 is a Tuesday.
        assert_eq!(weeks[0][0], date(2026, 11, 30));
        assert_eq!(weeks[0][1], date(2026, 12, 1));
        assert_eq!(weeks[5][6], date(2027, 1, 10));
    }

    #[test]
    fn typing_in_the_field_moves_the_popup() {
        let mut p = DatePicker::open(0, Kind::DateTime, "", now());
        p.sync("2024-07-01 08:30:00");
        assert_eq!(p.month_label(), "July 2024");
        assert_eq!(p.date, Some(date(2024, 7, 1)));
        assert_eq!(p.minute, "30");
        p.sync("2024-07-");
        assert_eq!(p.date, Some(date(2024, 7, 1)), "half typed: stays");
    }

    #[test]
    fn done_closes_without_changing_the_field() {
        let mut p = DatePicker::open(0, Kind::Date, "2026-12-23", now());
        assert_eq!(
            p.update(PickerMessage::Done, now()),
            Outcome {
                text: None,
                close: true
            }
        );
    }
}
