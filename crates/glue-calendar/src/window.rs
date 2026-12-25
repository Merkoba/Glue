//! The calendar's window: the month of the selected day between its
//! neighbours, what there is to know about the day, and the day's note.
//! Moving between days by keyboard, wheel and buttons is here too.

use crate::astro::{self, Sky};
use crate::date::{self, Date};
use crate::local;
use crate::month::MonthView;
use crate::notes::Notes;
use glue_common::config::{Calendar, Hemisphere};
use gtk::prelude::*;
use gtk::{gdk, glib};
use std::cell::Cell;
use std::f64::consts::{FRAC_PI_2, PI, TAU};
use std::rc::{Rc, Weak};
use std::time::Duration;

/// The seasons of the northern half by the quarter of the sun's year, which
/// starts at the March equinox; the southern half is two quarters on.
const SEASONS: [&str; 4] = ["Spring", "Summer", "Autumn", "Winter"];
/// What each quarter starts with.
const TURNS: [&str; 4] = [
    "March equinox",
    "June solstice",
    "September equinox",
    "December solstice",
];
/// Milliseconds a change to a note waits before the file is written, so
/// that typing does not write it letter by letter.
const SAVE_DELAY: u64 = 800;
/// Seconds between two looks at the clock for a new day.
const DAY_CHECK: u32 = 30;
/// Width and height of the moon in pixels.
const MOON_SIZE: i32 = 30;
/// Least height of the notes in pixels, when the window is short.
const NOTES_MIN_HEIGHT: i32 = 120;
/// Characters the column of names in the info table is wide: room for the
/// longest one ("September equinox"), so that the values next to it stay
/// where they are when a name changes.
const NAME_CHARS: i32 = 19;
/// The window is split into this many equal columns, of which the months
/// take `MONTHS_SHARE` and the info and the notes the rest. The shares are
/// fixed, so nothing moves when a text gets longer or shorter.
const COLUMNS: i32 = 9;
const MONTHS_SHARE: i32 = 5;

/// What a button above the month does.
type Move = fn(&Window);

/// The values of the info rows.
struct Info {
    day: gtk::Label,
    week: gtk::Label,
    distance: gtk::Label,
    moon: gtk::Label,
    disc: gtk::DrawingArea,
    /// What the disc draws: degrees the moon is ahead of the sun.
    elongation: Rc<Cell<f64>>,
    new_moon: gtk::Label,
    full_moon: gtk::Label,
    sun_sign: gtk::Label,
    moon_sign: gtk::Label,
    season: gtk::Label,
    /// Names the equinox or solstice whose date is in `turn`.
    turn_name: gtk::Label,
    turn: gtk::Label,
}

pub struct Window {
    window: gtk::ApplicationWindow,
    cfg: Calendar,
    notes: Notes,
    selected: Cell<Date>,
    today: Cell<Date>,
    /// Names the month over the months, and the day over what is about it.
    month_title: gtk::Label,
    day_title: gtk::Label,
    /// The month of the selected day, and the ones before and after it.
    month: MonthView,
    before: MonthView,
    after: MonthView,
    before_title: gtk::Label,
    after_title: gtk::Label,
    info: Info,
    editor: gtk::TextView,
    /// The editor is being filled with the note of a day, which is not a
    /// change to that note.
    loading: Cell<bool>,
    /// Shows why notes are not saved, when they are not.
    problem: gtk::Label,
    /// A write of the notes is on its way.
    save_pending: Cell<bool>,
    /// A failed write already kept the window from closing once.
    close_refused: Cell<bool>,
}

/// `1 day`, `5 days`.
fn count(n: i64, unit: &str) -> String {
    if n == 1 {
        format!("1 {unit}")
    } else {
        format!("{n} {unit}s")
    }
}

/// How far a day is from today, `days` being positive for the future:
/// `in 40 days (5 weeks, 5 days)`.
fn distance(days: i64) -> String {
    let n = days.abs();

    let mut text = match days {
        0 => return "Today".into(),
        1 => return "Tomorrow".into(),
        -1 => return "Yesterday".into(),
        _ if days > 0 => format!("in {}", count(n, "day")),
        _ => format!("{} ago", count(n, "day")),
    };

    if n >= 14 {
        let (weeks, rest) = (n / 7, n % 7);
        text.push_str(&format!(" ({}", count(weeks, "week")));

        if rest > 0 {
            text.push_str(&format!(", {}", count(rest, "day")));
        }

        text.push(')');
    }

    text
}

/// The date of something that comes up, seen from the day `from`:
/// `8 Jan · 16 days later`.
fn coming(jd: f64, from: Date) -> String {
    let date = local::date_of_jd(jd);
    let short = local::short_date(date, from.year);

    match date.to_days() - from.to_days() {
        n if n <= 0 => format!("{short} · this day"),
        1 => format!("{short} · the day after"),
        n => format!("{short} · {n} days later"),
    }
}

/// The label of a value in the info table.
fn value_label() -> gtk::Label {
    let label = gtk::Label::new(None);
    label.set_xalign(0.0);
    label.set_hexpand(true);
    label.set_wrap(true);
    label.add_css_class("info-value");
    label
}

/// Add a row to the info table: its name, and `value` next to it.
fn info_row(grid: &gtk::Grid, row: i32, name: &str, value: &impl IsA<gtk::Widget>) -> gtk::Label {
    let label = gtk::Label::new(Some(name));
    label.set_xalign(0.0);
    label.set_width_chars(NAME_CHARS);
    label.set_valign(gtk::Align::Start);
    label.add_css_class("info-name");
    grid.attach(&label, 0, row, 1, 1);
    grid.attach(value, 1, row, 1, 1);
    label
}

/// Draw the moon as it looks `elongation` degrees ahead of the sun, in the
/// widget's text color: a faint disc with the lit part over it.
fn draw_moon(
    area: &gtk::DrawingArea,
    cr: &gtk::cairo::Context,
    width: i32,
    height: i32,
    elongation: f64,
    southern: bool,
) {
    const STEPS: i32 = 24;

    let color = area.color();

    let (red, green, blue) = (
        f64::from(color.red()),
        f64::from(color.green()),
        f64::from(color.blue()),
    );

    let alpha = f64::from(color.alpha());
    let (cx, cy) = (f64::from(width) / 2.0, f64::from(height) / 2.0);
    let radius = f64::from(width.min(height)) / 2.0 - 1.0;
    cr.set_source_rgba(red, green, blue, alpha * 0.16);
    cr.arc(cx, cy, radius, 0.0, TAU);

    // Drawing errors only leave the moon out; there is nothing to recover.
    let _ = cr.fill();

    // The growing moon is lit on the right seen from the north, and on the
    // left seen from the south, where it stands upside down.
    let side = if (elongation < 180.0) != southern {
        1.0
    } else {
        -1.0
    };

    // The edge of the light is half an ellipse between the poles: on the lit
    // rim at new moon (1), a straight line at the quarters (0), on the far
    // rim at full moon (-1).
    let bulge = elongation.to_radians().cos();

    cr.new_path();

    // Down the lit rim, then back up along the edge of the light.
    for step in 0..=STEPS {
        let angle = -FRAC_PI_2 + PI * f64::from(step) / f64::from(STEPS);
        cr.line_to(cx + side * radius * angle.cos(), cy + radius * angle.sin());
    }

    for step in 0..=STEPS {
        let angle = FRAC_PI_2 - PI * f64::from(step) / f64::from(STEPS);

        cr.line_to(
            cx + side * radius * bulge * angle.cos(),
            cy + radius * angle.sin(),
        );
    }

    cr.close_path();
    cr.set_source_rgba(red, green, blue, alpha);
    let _ = cr.fill();
}

impl Info {
    /// The table, and the handles to its values.
    fn new(southern: bool) -> (gtk::Grid, Info) {
        let grid = gtk::Grid::new();
        grid.add_css_class("info");
        grid.set_row_spacing(12);
        grid.set_column_spacing(16);
        let elongation = Rc::new(Cell::new(0.0));
        let disc = gtk::DrawingArea::new();
        disc.add_css_class("moon-disc");
        disc.set_content_width(MOON_SIZE);
        disc.set_content_height(MOON_SIZE);
        disc.set_valign(gtk::Align::Center);
        let shown = elongation.clone();

        disc.set_draw_func(move |area, cr, width, height| {
            draw_moon(area, cr, width, height, shown.get(), southern);
        });

        let moon = value_label();
        let moon_box = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        moon_box.append(&disc);
        moon_box.append(&moon);
        let values: Vec<gtk::Label> = (0..9).map(|_| value_label()).collect();

        let [day, week, distance, new_moon, full_moon, sun_sign, moon_sign, season, turn] =
            <[gtk::Label; 9]>::try_from(values).expect("nine labels were made just above");

        info_row(&grid, 0, "Day of year", &day);
        info_row(&grid, 1, "Week", &week);
        info_row(&grid, 2, "From today", &distance);
        info_row(&grid, 3, "Moon", &moon_box).set_valign(gtk::Align::Center);
        info_row(&grid, 4, "New moon", &new_moon);
        info_row(&grid, 5, "Full moon", &full_moon);
        info_row(&grid, 6, "Sun in", &sun_sign);
        info_row(&grid, 7, "Moon in", &moon_sign);
        info_row(&grid, 8, "Season", &season);
        let turn_name = info_row(&grid, 9, "", &turn);

        let info = Info {
            day,
            week,
            distance,
            moon,
            disc,
            elongation,
            new_moon,
            full_moon,
            sun_sign,
            moon_sign,
            season,
            turn_name,
            turn,
        };

        (grid, info)
    }

    /// Fill in the rows for a day.
    fn show(&self, date: Date, today: Date, sky: &Sky, southern: bool) {
        let in_year = date::days_in_year(date.year);
        let day_of_year = date.day_of_year();
        let left = i64::from(in_year - day_of_year);
        let (week_year, week) = date.iso_week();

        self.day.set_label(&format!(
            "{day_of_year} of {in_year} · {} left",
            count(left, "day")
        ));

        // Around New Year the week can belong to the year next to the day's.
        self.week.set_label(&if week_year == date.year {
            format!("{week} of {}", date::weeks_in_year(week_year))
        } else {
            format!("{week} of {} ({week_year})", date::weeks_in_year(week_year))
        });

        self.distance
            .set_label(&distance(date.to_days() - today.to_days()));

        let lit = (astro::lit(sky.elongation) * 100.0).round();

        self.moon
            .set_label(&format!("{} · {lit}% lit", sky.phase.name()));

        self.elongation.set(sky.elongation);
        self.disc.queue_draw();
        self.new_moon.set_label(&coming(sky.next_new, date));
        self.full_moon.set_label(&coming(sky.next_full, date));
        self.sun_sign.set_label(astro::SIGNS[sky.sun_sign]);
        self.moon_sign.set_label(astro::SIGNS[sky.moon_sign]);
        let shift = if southern { 2 } else { 0 };
        self.season.set_label(SEASONS[(sky.quarter + shift) % 4]);
        let (quarter, at) = sky.next_quarter;
        self.turn_name.set_label(TURNS[quarter]);
        self.turn.set_label(&coming(at, date));
    }
}

/// A button of the row above the month.
fn nav_button(label: &str, tooltip: &str) -> gtk::Button {
    let button = gtk::Button::with_label(label);
    button.add_css_class("cal-nav");
    button.set_tooltip_text(Some(tooltip));
    button.set_focusable(false);
    button.set_focus_on_click(false);
    button
}

/// The large text of a bar above one half of the window.
fn bar_title() -> gtk::Label {
    let title = gtk::Label::new(None);
    title.add_css_class("cal-title");
    title.set_xalign(0.0);
    title.set_hexpand(true);
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);
    title
}

/// Show the two small months only where the window has the room for them:
/// in a window snapped to a half or a quarter of the screen the large month,
/// the info and the notes are what stays.
fn fit_small_months(scroller: &gtk::ScrolledWindow, root: &gtk::Grid, small: &gtk::Grid) {
    // The least width and height of the layout with the small months in it,
    // measured while they are shown: hidden, they measure as nothing.
    let needed = Rc::new(Cell::new((0, 0)));

    let fit = {
        let (scroller, root, small) = (scroller.clone(), root.clone(), small.clone());

        move || {
            let width = scroller.hadjustment().page_size() as i32;
            let height = scroller.vadjustment().page_size() as i32;

            if width <= 0 || height <= 0 {
                return;
            }

            if small.is_visible() {
                let (min_width, ..) = root.measure(gtk::Orientation::Horizontal, -1);
                let (min_height, ..) = root.measure(gtk::Orientation::Vertical, -1);
                needed.set((min_width, min_height));
            }

            let (min_width, min_height) = needed.get();
            small.set_visible(width >= min_width && height >= min_height);
        }
    };

    // The adjustments change with the room the scrolled window has. They do
    // so while the window is being laid out, when the layout must not be
    // changed, so the months are shown or hidden right after it.
    for adjustment in [scroller.hadjustment(), scroller.vadjustment()] {
        let fit = fit.clone();

        adjustment.connect_changed(move |_| {
            glib::idle_add_local_once(fit.clone());
        });
    }
}

/// The title over one of the two small months.
fn small_title() -> gtk::Label {
    let title = gtk::Label::new(None);
    title.add_css_class("month-title");
    title
}

impl Window {
    /// Build the window, on today.
    pub fn new(app: &gtk::Application, cfg: &Calendar) -> Rc<Window> {
        let (notes, notes_error) = Notes::load();
        let southern = cfg.hemisphere == Hemisphere::South;

        let window = gtk::ApplicationWindow::builder()
            .application(app)
            .title("Calendar")
            .icon_name("org.glue.Calendar")
            .default_width(1200)
            .default_height(780)
            .build();

        window.add_css_class("glue-calendar");

        let this = Rc::new_cyclic(|weak: &Weak<Window>| {
            // What a click on a day of any of the three months does.
            let pick = || {
                let weak = weak.clone();

                move |date| {
                    if let Some(this) = weak.upgrade() {
                        this.select(date);
                    }
                }
            };

            let month = MonthView::new(cfg, pick());
            let before = MonthView::new(cfg, pick());
            let after = MonthView::new(cfg, pick());
            month.widget.set_vexpand(true);
            before.widget.add_css_class("small");
            after.widget.add_css_class("small");
            let (info_grid, info) = Info::new(southern);
            let today = local::today();

            // Above the months: the name of the month, and at its end the
            // buttons that move it.
            let month_title = bar_title();
            let bar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
            bar.add_css_class("cal-bar");
            bar.append(&month_title);

            let moves: [(&str, &str, Move); 5] = [
                ("Today", "Today (Home)", |w| w.select(local::today())),
                ("«", "Previous year (Shift+Page Up)", |w| {
                    w.move_months(-12)
                }),
                ("‹", "Previous month (Page Up)", |w| w.move_months(-1)),
                ("›", "Next month (Page Down)", |w| w.move_months(1)),
                ("»", "Next year (Shift+Page Down)", |w| w.move_months(12)),
            ];

            for (index, (label, tooltip, action)) in moves.into_iter().enumerate() {
                let button = nav_button(label, tooltip);
                let weak = weak.clone();

                // The arrows are drawn larger than the word in front of them.
                button.add_css_class(if index == 0 { "cal-today" } else { "cal-arrow" });

                button.connect_clicked(move |_| {
                    if let Some(this) = weak.upgrade() {
                        action(&this);
                    }
                });

                bar.append(&button);
            }

            // Above the info and the notes: the day they are about. A bar
            // like the one over the months, so that what is under the two
            // starts at the same height.
            let day_title = bar_title();
            let day_bar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
            day_bar.add_css_class("cal-bar");
            day_bar.append(&day_title);

            // The month before and the month after, side by side below.
            let small = gtk::Grid::new();
            small.add_css_class("small-months");
            small.set_column_spacing(28);
            small.set_column_homogeneous(true);
            let (before_title, after_title) = (small_title(), small_title());
            small.attach(&before_title, 0, 0, 1, 1);
            small.attach(&after_title, 1, 0, 1, 1);
            small.attach(&before.widget, 0, 1, 1, 1);
            small.attach(&after.widget, 1, 1, 1, 1);

            let months = gtk::Box::new(gtk::Orientation::Vertical, 0);
            months.set_hexpand(true);
            months.append(&bar);
            months.append(&month.widget);
            months.append(&small);

            // The wheel over the months turns them.
            let scroll = gtk::EventControllerScroll::new(
                gtk::EventControllerScrollFlags::VERTICAL
                    | gtk::EventControllerScrollFlags::DISCRETE,
            );

            let on_scroll = weak.clone();

            scroll.connect_scroll(move |_, _, dy| {
                // A scroll that goes nowhere (part of a notch, on some
                // devices) is not one back.
                if dy != 0.0 {
                    if let Some(this) = on_scroll.upgrade() {
                        this.move_months(if dy > 0.0 { 1 } else { -1 });
                    }
                }

                glib::Propagation::Stop
            });

            months.add_controller(scroll);

            // The note of the day, under what there is to know about it.
            let notes_title = gtk::Label::new(Some("Notes"));
            notes_title.add_css_class("notes-title");
            notes_title.set_xalign(0.0);
            let hint = gtk::Label::new(Some("Enter to write · Esc to go back to the days"));
            hint.add_css_class("notes-hint");
            hint.set_xalign(1.0);
            hint.set_hexpand(true);
            hint.set_ellipsize(gtk::pango::EllipsizeMode::End);
            let notes_bar = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            notes_bar.add_css_class("notes-bar");
            notes_bar.append(&notes_title);
            notes_bar.append(&hint);
            let editor = gtk::TextView::new();
            editor.add_css_class("notes");
            editor.set_wrap_mode(gtk::WrapMode::WordChar);
            let frame = gtk::ScrolledWindow::new();
            frame.add_css_class("notes-frame");
            frame.set_hscrollbar_policy(gtk::PolicyType::Never);
            frame.set_vexpand(true);
            frame.set_focusable(false);
            frame.set_child(Some(&editor));
            let problem = gtk::Label::new(notes_error.as_deref());
            problem.add_css_class("cal-error");
            problem.set_xalign(0.0);
            problem.set_wrap(true);
            problem.set_visible(notes_error.is_some());

            // A file that cannot be read is not written over, so there is
            // no point in taking notes.
            editor.set_editable(notes_error.is_none());

            let on_change = weak.clone();

            editor.buffer().connect_changed(move |_| {
                if let Some(this) = on_change.upgrade() {
                    this.note_edited();
                }
            });

            // What is under the day's title scrolls on its own when the
            // window is too short for it, so that the months stay whole.
            // With room to spare nothing scrolls and the notes take the rest.
            frame.set_min_content_height(NOTES_MIN_HEIGHT);
            let side_body = gtk::Box::new(gtk::Orientation::Vertical, 0);
            side_body.append(&info_grid);
            side_body.append(&notes_bar);
            side_body.append(&frame);
            side_body.append(&problem);
            let side_scroller = gtk::ScrolledWindow::new();
            side_scroller.set_hscrollbar_policy(gtk::PolicyType::Never);
            side_scroller.set_vexpand(true);
            side_scroller.set_focusable(false);
            side_scroller.set_child(Some(&side_body));

            let side = gtk::Box::new(gtk::Orientation::Vertical, 0);
            side.add_css_class("cal-side");
            side.set_hexpand(true);
            side.append(&day_bar);
            side.append(&side_scroller);

            let root = gtk::Grid::new();
            root.add_css_class("cal-root");
            root.set_column_homogeneous(true);
            root.set_column_spacing(8);
            root.attach(&months, 0, 0, MONTHS_SHARE, 1);
            root.attach(&side, MONTHS_SHARE, 0, COLUMNS - MONTHS_SHARE, 1);

            // Inside a scrolled window the room the layout needs is not the
            // least size of the window, so it can be snapped to a half or a
            // quarter of the screen. The layout gives way first (see
            // `fit_small_months`); scrolling is for what is smaller still.
            let scroller = gtk::ScrolledWindow::new();
            scroller.set_focusable(false);
            scroller.set_child(Some(&root));

            fit_small_months(&scroller, &root, &small);
            window.set_child(Some(&scroller));

            Window {
                window: window.clone(),
                cfg: cfg.clone(),
                notes,
                selected: Cell::new(today),
                today: Cell::new(today),
                month_title,
                day_title,
                month,
                before,
                after,
                before_title,
                after_title,
                info,
                editor,
                loading: Cell::new(false),
                problem,
                save_pending: Cell::new(false),
                close_refused: Cell::new(false),
            }
        });

        this.connect_keys();
        this.watch_clock();
        let weak = Rc::downgrade(&this);

        this.window
            .connect_close_request(move |_| match weak.upgrade() {
                Some(this) => this.closing(),
                None => glib::Propagation::Proceed,
            });

        this.refresh();
        this
    }

    /// Show the window, in front when it is already up.
    pub fn present(&self) {
        let fresh = !self.window.is_visible();
        self.window.present();

        // A window that comes up starts on the days, where the arrow keys
        // move around; GTK would put the keyboard into the notes.
        if fresh {
            self.leave_editor();
        }
    }

    /// Select a day and show everything for it. Days outside the years the
    /// calendar goes to are ignored.
    fn select(&self, date: Date) {
        if !date::YEARS.contains(&date.year) {
            return;
        }

        self.selected.set(date);
        self.refresh();
    }

    /// Select the day that many days from the selected one.
    fn move_days(&self, days: i64) {
        self.select(self.selected.get().add_days(days));
    }

    /// Select the same day that many months from the selected one.
    fn move_months(&self, months: i32) {
        self.select(self.selected.get().add_months(months));
    }

    /// Bring the three months up to date: the selected day, today, and the
    /// days that have notes.
    fn show_months(&self) {
        let (selected, today) = (self.selected.get(), self.today.get());
        let (before, after) = (selected.add_months(-1), selected.add_months(1));

        self.month
            .show(selected, Some(selected), today, &self.notes);

        self.before.show(before, None, today, &self.notes);
        self.after.show(after, None, today, &self.notes);

        for (title, month) in [(&self.before_title, before), (&self.after_title, after)] {
            title.set_label(&format!("{} {}", local::month_name(month), month.year));
        }
    }

    /// Bring the whole window up to date with the selected day and the clock.
    fn refresh(&self) {
        let selected = self.selected.get();
        self.today.set(local::today());
        self.day_title.set_label(&local::long_date(selected));

        self.month_title.set_label(&format!(
            "{} {}",
            local::month_name(selected),
            selected.year
        ));

        self.show_months();

        let sky = astro::sky(
            local::start_jd(selected),
            local::start_jd(selected.add_days(1)),
        );

        let southern = self.cfg.hemisphere == Hemisphere::South;
        self.info.show(selected, self.today.get(), &sky, southern);
        let note = self.notes.get(selected);
        let buffer = self.editor.buffer();

        // Only when it is another text: setting it moves the cursor to the end.
        if buffer.text(&buffer.start_iter(), &buffer.end_iter(), false) != note.as_str() {
            self.loading.set(true);
            buffer.set_text(&note);
            self.loading.set(false);
        }
    }

    /// The note in the editor was changed by the user: keep it, and write
    /// the file once the typing pauses.
    fn note_edited(self: &Rc<Self>) {
        if self.loading.get() {
            return;
        }

        let buffer = self.editor.buffer();
        let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);

        // The day got its first note or lost its note: its mark changes.
        if self.notes.set(self.selected.get(), &text) {
            self.show_months();
        }

        if self.save_pending.replace(true) {
            return;
        }

        let weak = Rc::downgrade(self);

        glib::timeout_add_local_once(Duration::from_millis(SAVE_DELAY), move || {
            if let Some(this) = weak.upgrade() {
                this.save_pending.set(false);
                this.save();
            }
        });
    }

    /// Write the notes that changed, and show the problem if that fails.
    /// Says whether they are safe.
    fn save(&self) -> bool {
        match self.notes.save() {
            Ok(()) => {
                // A problem from the start (a file that cannot be read) stays.
                if self.editor.is_editable() {
                    self.problem.set_visible(false);
                }

                true
            }
            Err(e) => {
                self.problem.set_label(&e);
                self.problem.set_visible(true);
                false
            }
        }
    }

    /// The window is asked to close: write the notes first. When that fails
    /// the window stays, once, so that the problem is seen and the text can
    /// be copied somewhere else.
    fn closing(&self) -> glib::Propagation {
        if self.save() || self.close_refused.replace(true) {
            glib::Propagation::Proceed
        } else {
            glib::Propagation::Stop
        }
    }

    /// Whether the keyboard is in the notes.
    fn in_editor(&self) -> bool {
        GtkWindowExt::focus(&self.window)
            .is_some_and(|focus| &focus == self.editor.upcast_ref::<gtk::Widget>())
    }

    /// Take the keyboard out of the notes, back to the days.
    fn leave_editor(&self) {
        GtkWindowExt::set_focus(&self.window, None::<&gtk::Widget>);
    }

    /// The keys of the window. They are looked at before the widgets get
    /// them, so that the notes only see the keys meant for them.
    fn connect_keys(self: &Rc<Self>) {
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);

        keys.connect_key_pressed(move |_, key, _, modifiers| match weak.upgrade() {
            Some(this) if this.key_pressed(key, modifiers) => glib::Propagation::Stop,
            _ => glib::Propagation::Proceed,
        });

        self.window.add_controller(keys);
    }

    /// Act on a key; says whether it was one of ours.
    fn key_pressed(&self, key: gdk::Key, modifiers: gdk::ModifierType) -> bool {
        // While a note is written every key but Escape belongs to it.
        if self.in_editor() {
            if key == gdk::Key::Escape {
                self.leave_editor();
                return true;
            }

            return false;
        }

        let held = gdk::ModifierType::CONTROL_MASK
            | gdk::ModifierType::ALT_MASK
            | gdk::ModifierType::SUPER_MASK;

        if modifiers.intersects(held) {
            return false;
        }

        let shift = modifiers.contains(gdk::ModifierType::SHIFT_MASK);
        let months = if shift { 12 } else { 1 };

        match key {
            gdk::Key::Left | gdk::Key::KP_Left => self.move_days(-1),
            gdk::Key::Right | gdk::Key::KP_Right => self.move_days(1),
            gdk::Key::Up | gdk::Key::KP_Up => self.move_days(-7),
            gdk::Key::Down | gdk::Key::KP_Down => self.move_days(7),
            gdk::Key::Page_Up | gdk::Key::KP_Page_Up => self.move_months(-months),
            gdk::Key::Page_Down | gdk::Key::KP_Page_Down => self.move_months(months),
            gdk::Key::Home | gdk::Key::KP_Home => self.select(local::today()),
            gdk::Key::Return | gdk::Key::KP_Enter => {
                self.editor.grab_focus();
            }
            gdk::Key::Escape => self.window.close(),
            _ => return false,
        }

        true
    }

    /// Notice the day changing while the window is up, for the mark of
    /// today and the distances from it.
    fn watch_clock(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);

        glib::timeout_add_seconds_local(DAY_CHECK, move || {
            let Some(this) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };

            if local::today() != this.today.get() {
                this.refresh();
            }

            glib::ControlFlow::Continue
        });
    }
}
