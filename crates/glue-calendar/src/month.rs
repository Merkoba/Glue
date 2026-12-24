//! One month as a grid of days: six weeks under the names of the weekdays,
//! with the number of each week in front when wanted.

use crate::date::Date;
use crate::local;
use crate::notes::Notes;
use glue_common::config::Calendar;
use gtk::prelude::*;
use std::cell::Cell;
use std::rc::Rc;

/// Six weeks always hold a month, wherever it starts.
const WEEKS: usize = 6;

pub struct MonthView {
    pub widget: gtk::Grid,
    /// The 42 days, week after week.
    days: Vec<gtk::Button>,
    /// The number of each week; none when they are not shown.
    numbers: Vec<gtk::Label>,
    /// The date of the first button.
    first: Rc<Cell<Date>>,
    /// The weekday (0 for Monday) of the first column.
    first_day: u32,
    /// The weekdays shown as the weekend.
    weekend: [bool; 7],
}

/// Give a widget a style class, or take it away.
fn set_class(widget: &impl IsA<gtk::Widget>, class: &str, on: bool) {
    if on {
        widget.add_css_class(class);
    } else {
        widget.remove_css_class(class);
    }
}

impl MonthView {
    /// An empty grid; `picked` is called with the day that is clicked.
    pub fn new(cfg: &Calendar, picked: impl Fn(Date) + 'static) -> MonthView {
        let widget = gtk::Grid::new();
        widget.add_css_class("month");
        widget.set_row_homogeneous(true);
        widget.set_column_homogeneous(true);

        // Keeps the band of weekday names inside the rounded corners.
        widget.set_overflow(gtk::Overflow::Hidden);

        let first_day = cfg.first_day.index();
        let mut weekend = [false; 7];

        for day in &cfg.weekend {
            weekend[day.index() as usize] = true;
        }

        // The numbers of the weeks take the first column.
        let left = i32::from(cfg.week_numbers);

        // Nothing stands over the week numbers, but the band of the weekday
        // names goes on over them.
        if cfg.week_numbers {
            let corner = gtk::Label::new(None);
            corner.add_css_class("weekday-name");
            widget.attach(&corner, 0, 0, 1, 1);
        }

        for column in 0..7 {
            let weekday = (first_day + column) % 7;
            let name = gtk::Label::new(Some(&local::weekday_name(weekday)));
            name.add_css_class("weekday-name");
            set_class(&name, "weekend", weekend[weekday as usize]);
            widget.attach(&name, left + column as i32, 0, 1, 1);
        }

        let first = Rc::new(Cell::new(Date::new(1970, 1, 1)));
        let picked: Rc<dyn Fn(Date)> = Rc::new(picked);
        let mut days = Vec::with_capacity(WEEKS * 7);
        let mut numbers = Vec::new();

        for week in 0..WEEKS {
            if cfg.week_numbers {
                let number = gtk::Label::new(None);
                number.add_css_class("week-number");
                number.set_tooltip_text(Some("Week of the year"));
                widget.attach(&number, 0, week as i32 + 1, 1, 1);
                numbers.push(number);
            }

            for column in 0..7 {
                let day = gtk::Button::new();
                day.add_css_class("day");
                day.set_hexpand(true);
                day.set_vexpand(true);

                // The keyboard moves the selected day, not a focus of its
                // own, and a click must not take the keyboard off the notes.
                day.set_focusable(false);
                day.set_focus_on_click(false);

                let offset = (week * 7 + column) as i64;
                let (first, picked) = (first.clone(), picked.clone());
                day.connect_clicked(move |_| picked(first.get().add_days(offset)));
                widget.attach(&day, left + column as i32, week as i32 + 1, 1, 1);
                days.push(day);
            }
        }

        MonthView {
            widget,
            days,
            numbers,
            first,
            first_day,
            weekend,
        }
    }

    /// Show the month `month` is in. `selected` is the day to mark as picked,
    /// if any; the days that have a note are marked too.
    pub fn show(&self, month: Date, selected: Option<Date>, today: Date, notes: &Notes) {
        let start = month.first_of_month();

        // Back to the day the week of the 1st starts with.
        let lead = (start.weekday() + 7 - self.first_day) % 7;
        let first = start.add_days(-i64::from(lead));
        self.first.set(first);

        for (index, button) in self.days.iter().enumerate() {
            let date = first.add_days(index as i64);
            button.set_label(&date.day.to_string());
            set_class(button, "other-month", date.month != month.month);
            set_class(button, "weekend", self.weekend[date.weekday() as usize]);
            set_class(button, "today", date == today);
            set_class(button, "selected", selected == Some(date));
            set_class(button, "noted", notes.has(date));
        }

        for (week, number) in self.numbers.iter().enumerate() {
            // The fourth day of the row: with weeks that start on Monday it
            // is the Thursday that names the ISO week, and with any other
            // start it is in the ISO week most of the row is in.
            let middle = first.add_days(week as i64 * 7 + 3);
            number.set_label(&middle.iso_week().1.to_string());
        }
    }
}
