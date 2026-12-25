//! The window: the pages in a sidebar with a search over all settings, the
//! selected page next to it, and above and below it what the store has to
//! say (a problem with the file, a panel that has to restart).

use crate::bindings::{Bindings, SECTION as BINDINGS_SECTION};
use crate::displays::{Displays, SECTION as DISPLAYS_SECTION};
use crate::pages::{self, Body, Group};
use crate::rows::{self, Row};
use crate::store::Store;
use glue_common::process;
use gtk::prelude::*;
use gtk::{gio, glib};
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

/// What the button of the restart bar runs; glue-session starts the panel
/// again right away. The default binding Super+Shift+P does the same.
const RESTART_PANEL: &str = "pkill -x glue-panel";

/// What a reset button says once clicked, and for how many seconds: a
/// second click within them is what resets.
const CONFIRM: &str = "Click again to reset";
const CONFIRM_SECONDS: u32 = 4;

/// The settings under one heading, as built.
struct GroupView {
    widget: gtk::Box,
    rows: Vec<Row>,
}

struct PageView {
    id: &'static str,
    title: &'static str,
    /// Its entry in the sidebar.
    tab: gtk::ListBoxRow,
    /// Empty for the pages that are not made of settings rows.
    groups: Vec<GroupView>,
}

pub struct Window {
    window: gtk::ApplicationWindow,
    sidebar: gtk::ListBox,
    stack: gtk::Stack,
    pages: Vec<PageView>,
    /// Kept for as long as its page is shown.
    _bindings: Option<Rc<Bindings>>,
    _displays: Option<Rc<Displays>>,
}

/// A heading, what there is to say under it, and its settings on a card.
fn group_view(store: &Rc<Store>, group: &Group) -> GroupView {
    let widget = gtk::Box::new(gtk::Orientation::Vertical, 0);
    widget.add_css_class("group");
    let title = gtk::Label::new(Some(group.title));
    title.add_css_class("group-title");
    title.set_xalign(0.0);
    widget.append(&title);

    if !group.note.is_empty() {
        let note = gtk::Label::new(Some(group.note));
        note.add_css_class("group-note");
        note.set_xalign(0.0);
        note.set_wrap(true);
        widget.append(&note);
    }

    let card = gtk::Box::new(gtk::Orientation::Vertical, 0);
    card.add_css_class("card");
    let rows: Vec<Row> = group.settings.iter().map(|s| rows::row(store, s)).collect();

    for row in &rows {
        card.append(&row.widget);
    }

    widget.append(&card);

    if let Some((label, command)) = group.button {
        let button = gtk::Button::with_label(label);
        button.add_css_class("group-button");
        button.set_halign(gtk::Align::Start);
        let store = store.clone();

        button.connect_clicked(move |_| {
            // What was just changed is to be seen by what is started.
            store.flush();
            process::spawn_shell(command);
        });

        widget.append(&button);
    }

    GroupView { widget, rows }
}

/// A button that takes everything in `sections` back to the defaults, on a
/// second click. It can only be clicked while there is something to reset.
fn reset_button(store: &Rc<Store>, label: &'static str, sections: Vec<String>) -> gtk::Button {
    let button = gtk::Button::with_label(label);
    button.set_valign(gtk::Align::Center);
    let sections = Rc::new(sections);

    // Clicked once, and waiting for the second click.
    let armed = Rc::new(Cell::new(false));
    let (resetting, of) = (store.clone(), sections.clone());

    button.connect_clicked({
        let armed = armed.clone();

        move |button| {
            if armed.replace(false) {
                button.set_label(label);

                // A failure is shown by the window, which the store tells.
                let _ = resetting.reset_sections(&of);
                return;
            }

            armed.set(true);
            button.set_label(CONFIRM);
            let (weak, armed) = (button.downgrade(), armed.clone());

            // Not for long: a click much later is a first click again.
            glib::timeout_add_local_once(Duration::from_secs(CONFIRM_SECONDS.into()), move || {
                if let (Some(button), true) = (weak.upgrade(), armed.replace(false)) {
                    button.set_label(label);
                }
            });
        }
    });

    let (followed, weak) = (store.clone(), button.downgrade());

    let update = move || {
        if let Some(button) = weak.upgrade() {
            button.set_sensitive(followed.any_set(&sections));
        }
    };

    update();
    store.connect(update);
    button
}

/// A row of the about page: a name, what it is, and a button.
fn about_row(name: &str, hint: &str, button: &gtk::Button) -> gtk::Box {
    let title = gtk::Label::new(Some(name));
    title.add_css_class("setting-name");
    title.set_xalign(0.0);
    let text = gtk::Label::new(Some(hint));
    text.add_css_class("setting-hint");
    text.set_xalign(0.0);
    text.set_wrap(true);
    text.set_selectable(true);
    let texts = gtk::Box::new(gtk::Orientation::Vertical, 2);
    texts.set_hexpand(true);
    texts.append(&title);
    texts.append(&text);
    button.set_valign(gtk::Align::Center);
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    row.add_css_class("setting");
    row.append(&texts);
    row.append(button);
    row
}

/// The about page: where the settings are kept, and the ways around this
/// window.
fn about(store: &Rc<Store>) -> gtk::Box {
    let page = gtk::Box::new(gtk::Orientation::Vertical, 0);

    let note = gtk::Label::new(Some(concat!(
        "glue ",
        env!("CARGO_PKG_VERSION"),
        ". Changes made here are written to the configuration file and applied right \
         away; only what differs from the defaults is kept in it, and its comments stay. \
         Window rules are set from the menu of a window: a right click on its title bar \
         or its taskbar icon."
    )));

    note.add_css_class("group-note");
    note.set_xalign(0.0);
    note.set_wrap(true);
    page.append(&note);
    let card = gtk::Box::new(gtk::Orientation::Vertical, 0);
    card.add_css_class("card");
    let open = gtk::Button::with_label("Open");
    let opened = store.clone();

    open.connect_clicked(move |button| {
        opened.flush();
        opened.ensure_file();
        let launcher = gtk::FileLauncher::new(Some(&gio::File::for_path(opened.path())));
        let window = button.root().and_downcast::<gtk::Window>();

        launcher.launch(window.as_ref(), gio::Cancellable::NONE, |result| {
            if let Err(e) = result {
                log::warn!("cannot open the configuration file: {e}");
            }
        });
    });

    card.append(&about_row(
        "Configuration file",
        &store.path().display().to_string(),
        &open,
    ));

    let reload = gtk::Button::with_label("Reload");
    let reloaded = store.clone();

    reload.connect_clicked(move |_| {
        reloaded.flush();
        reloaded.apply();
    });

    card.append(&about_row(
        "Apply again",
        "Has the window manager read the configuration file and the window rules again.",
        &reload,
    ));

    card.append(&about_row(
        "Reset everything",
        "Takes every setting and key binding back to its default. The comments in the file stay.",
        &reset_button(store, "Reset all", store.sections()),
    ));

    page.append(&card);
    page
}

impl Window {
    pub fn new(app: &gtk::Application, store: &Rc<Store>) -> Rc<Window> {
        let window = gtk::ApplicationWindow::new(app);
        window.set_title(Some("Glue Settings"));
        window.set_default_size(1080, 780);
        window.add_css_class("glue-settings");
        let search = gtk::SearchEntry::new();
        search.set_placeholder_text(Some("Search settings"));
        let sidebar = gtk::ListBox::new();
        sidebar.set_selection_mode(gtk::SelectionMode::Browse);
        let tabs = gtk::ScrolledWindow::new();
        tabs.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        tabs.set_vexpand(true);
        tabs.set_child(Some(&sidebar));
        let side = gtk::Box::new(gtk::Orientation::Vertical, 0);
        side.add_css_class("sidebar");
        side.append(&search);
        side.append(&tabs);
        let stack = gtk::Stack::new();
        stack.set_vexpand(true);
        let mut views = Vec::new();
        let mut bindings = None;
        let mut displays = None;

        for page in pages::pages(store) {
            let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
            content.add_css_class("page");
            let title = gtk::Label::new(Some(page.title));
            title.add_css_class("page-title");
            title.set_xalign(0.0);
            title.set_hexpand(true);
            let head = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            head.append(&title);

            // What the page is about, to reset it as a whole. Every section
            // is on one page only, with all of its keys.
            let mut sections: Vec<String> = match &page.body {
                Body::Groups(list) => list
                    .iter()
                    .flat_map(|group| &group.settings)
                    .map(|setting| setting.section.to_string())
                    .collect(),
                Body::Bindings => vec![BINDINGS_SECTION.to_string()],
                Body::Displays => vec![DISPLAYS_SECTION.to_string()],
                Body::About => Vec::new(),
            };

            sections.dedup();

            if !sections.is_empty() {
                head.append(&reset_button(store, "Reset page", sections));
            }

            content.append(&head);
            let mut groups = Vec::new();

            match &page.body {
                Body::Groups(list) => {
                    for group in list {
                        let view = group_view(store, group);
                        content.append(&view.widget);
                        groups.push(view);
                    }
                }
                Body::Bindings => {
                    let view = Bindings::new(store);
                    content.append(&view.widget);
                    bindings = Some(view);
                }
                Body::Displays => {
                    let view = Displays::new(store);
                    content.append(&view.widget);
                    displays = Some(view);
                }
                Body::About => content.append(&about(store)),
            }

            let scrolled = gtk::ScrolledWindow::new();
            scrolled.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
            scrolled.set_child(Some(&content));
            stack.add_named(&scrolled, Some(page.id));
            let name = gtk::Label::new(Some(page.title));
            name.set_xalign(0.0);
            let tab = gtk::ListBoxRow::new();
            tab.set_child(Some(&name));
            sidebar.append(&tab);

            views.push(PageView {
                id: page.id,
                title: page.title,
                tab,
                groups,
            });
        }

        // Above the page, what is wrong with the file or the last change.
        let problem = gtk::Label::new(None);
        problem.add_css_class("problem");
        problem.set_xalign(0.0);
        problem.set_wrap(true);
        problem.set_selectable(true);

        // Under it, the way to see the changes glue-panel only reads when
        // it starts.
        let restart_text = gtk::Label::new(Some("The panel shows these changes after a restart."));
        restart_text.set_xalign(0.0);
        restart_text.set_hexpand(true);
        let restart = gtk::Button::with_label("Restart the panel");
        let restart_bar = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        restart_bar.add_css_class("restart-bar");
        restart_bar.append(&restart_text);
        restart_bar.append(&restart);
        let restarted = store.clone();

        restart.connect_clicked(move |_| {
            // The panel reads the file as it starts.
            restarted.flush();
            process::spawn_shell(RESTART_PANEL);
            restarted.clear_panel_stale();
        });

        let update = {
            let (store, problem, restart_bar) =
                (store.clone(), problem.clone(), restart_bar.clone());

            move || {
                let text = store.problem();
                problem.set_text(text.as_deref().unwrap_or_default());
                problem.set_visible(text.is_some());
                restart_bar.set_visible(store.panel_stale());
            }
        };

        update();
        store.connect(update);
        let main = gtk::Box::new(gtk::Orientation::Vertical, 0);
        main.set_hexpand(true);
        main.append(&problem);
        main.append(&stack);
        main.append(&restart_bar);
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        root.append(&side);
        root.append(&main);
        window.set_child(Some(&root));

        let this = Rc::new(Window {
            window,
            sidebar,
            stack,
            pages: views,
            _bindings: bindings,
            _displays: displays,
        });

        // Weak references below: the widgets are owned by the window.
        let weak = Rc::downgrade(&this);

        this.sidebar.connect_row_selected(move |_, tab| {
            let (Some(this), Some(tab)) = (weak.upgrade(), tab) else {
                return;
            };

            if let Some(page) = this.pages.iter().find(|page| page.tab == *tab) {
                this.stack.set_visible_child_name(page.id);
            }
        });

        let weak = Rc::downgrade(&this);

        search.connect_search_changed(move |search| {
            if let Some(this) = weak.upgrade() {
                this.search(&search.text());
            }
        });

        // Nothing waits for its write when the window goes.
        let closing = store.clone();

        this.window.connect_close_request(move |_| {
            closing.flush();
            glib::Propagation::Proceed
        });

        this.show_page(None);
        this
    }

    /// Bring the window to the front, on the page of that name if given.
    pub fn present(&self, page: Option<&str>) {
        if page.is_some() {
            self.show_page(page);
        }

        self.window.present();
    }

    /// Select a page by its name; the first one for no name or an unknown one.
    fn show_page(&self, id: Option<&str>) {
        let page = self
            .pages
            .iter()
            .find(|page| Some(page.id) == id)
            .or(self.pages.first());

        if let Some(page) = page {
            self.sidebar.select_row(Some(&page.tab));
        }
    }

    /// Show only the settings that have the searched text, and only the
    /// pages with any of them. A page whose name has it shows as a whole.
    fn search(&self, text: &str) {
        let wanted = text.trim().to_lowercase();

        for page in &self.pages {
            let whole = wanted.is_empty() || page.title.to_lowercase().contains(&wanted);
            let mut any = whole;

            for group in &page.groups {
                let mut shown = false;

                for row in &group.rows {
                    let matches = whole || row.words.contains(&wanted);
                    row.widget.set_visible(matches);
                    shown |= matches;
                }

                group.widget.set_visible(shown);
                any |= shown;
            }

            page.tab.set_visible(any);
        }

        let selected = self
            .sidebar
            .selected_row()
            .is_some_and(|tab| tab.get_visible());

        // The selected page has nothing of it: on to the first that has.
        if !selected {
            if let Some(page) = self.pages.iter().find(|page| page.tab.get_visible()) {
                self.sidebar.select_row(Some(&page.tab));
            }
        }
    }
}
