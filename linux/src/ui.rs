use adw::prelude::*;
use gtk::glib;
use std::cell::Cell;
use std::rc::Rc;

#[derive(Clone, Copy, Eq, PartialEq)]
enum Filter {
    All,
    Active,
    Waiting,
    Paused,
    Completed,
    Failed,
    Cancelled,
}

impl Filter {
    const PAGES: [(Self, &'static str, &'static str); 7] = [
        (Self::All, "All Downloads", "folder-download-symbolic"),
        (Self::Active, "Active", "document-save-symbolic"),
        (Self::Waiting, "Waiting", "appointment-soon-symbolic"),
        (Self::Paused, "Paused", "media-playback-pause-symbolic"),
        (Self::Completed, "Completed", "emblem-ok-symbolic"),
        (Self::Failed, "Failed", "dialog-error-symbolic"),
        (Self::Cancelled, "Cancelled", "process-stop-symbolic"),
    ];

    fn accepts(self, status: &str) -> bool {
        match self {
            Self::All => true,
            Self::Active => status == "shelter-active",
            Self::Waiting => status == "shelter-waiting",
            Self::Paused => status == "shelter-paused",
            Self::Completed => status == "shelter-completed",
            Self::Failed => status == "shelter-failed",
            Self::Cancelled => status == "shelter-cancelled",
        }
    }
}

pub struct Library {
    pub window: adw::ApplicationWindow,
    pub header: adw::HeaderBar,
    pub stack: gtk::Stack,
    pub list: gtk::ListBox,
    pub add: gtk::Button,
}

impl Library {
    pub fn new(app: &adw::Application) -> Self {
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::Multiple)
            .activate_on_single_click(false)
            .css_classes(["boxed-list"])
            .build();
        accessible_label(&list, "Downloads");
        let add = icon_button("list-add-symbolic", "Add Download");
        add.add_css_class("suggested-action");
        let empty_add = gtk::Button::with_label("Add Download");
        empty_add.add_css_class("suggested-action");
        empty_add.set_halign(gtk::Align::Center);
        empty_add.connect_clicked(glib::clone!(
            #[weak]
            add,
            move |_| add.emit_clicked()
        ));
        let empty = adw::StatusPage::builder()
            .icon_name("folder-download-symbolic")
            .title("No Downloads")
            .child(&empty_add)
            .build();
        let placeholder = adw::StatusPage::builder()
            .icon_name("edit-find-symbolic")
            .title("No Downloads Match")
            .description("Change the search or choose another view.")
            .css_classes(["compact"])
            .build();
        list.set_placeholder(Some(&placeholder));
        let clamp = adw::Clamp::builder()
            .maximum_size(1000)
            .margin_start(18)
            .margin_end(18)
            .margin_top(18)
            .margin_bottom(18)
            .child(&list)
            .build();
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&clamp)
            .vexpand(true)
            .build();
        let stack = gtk::Stack::new();
        stack.add_named(&empty, Some("empty"));
        stack.add_named(&scroll, Some("downloads"));
        stack.set_visible_child_name("empty");

        let header = adw::HeaderBar::new();
        let title = adw::WindowTitle::new("All Downloads", "");
        header.set_title_widget(Some(&title));
        let toggle_sidebar = icon_button("sidebar-show-symbolic", "Show Download Views");
        toggle_sidebar.set_visible(false);
        header.pack_start(&toggle_sidebar);
        header.pack_start(&add);

        let search = gtk::SearchEntry::builder()
            .placeholder_text("Search downloads")
            .hexpand(true)
            .build();
        accessible_label(&search, "Search downloads");
        let search_bar = gtk::SearchBar::builder()
            .child(&search)
            .key_capture_widget(&list)
            .build();
        search_bar.connect_entry(&search);
        let search_button = gtk::ToggleButton::builder()
            .icon_name("system-search-symbolic")
            .tooltip_text("Search Downloads")
            .build();
        accessible_label(&search_button, "Search Downloads");
        search_bar
            .bind_property("search-mode-enabled", &search_button, "active")
            .bidirectional()
            .sync_create()
            .build();
        header.pack_end(&search_button);
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.add_top_bar(&search_bar);
        toolbar.set_content(Some(&stack));

        let navigation = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::Single)
            .css_classes(["navigation-sidebar"])
            .build();
        accessible_label(&navigation, "Download views");
        for (_, name, icon) in Filter::PAGES {
            let row = adw::ActionRow::builder().title(name).build();
            row.add_prefix(&gtk::Image::from_icon_name(icon));
            navigation.append(&row);
        }
        navigation.select_row(navigation.row_at_index(0).as_ref());
        let side_header = adw::HeaderBar::new();
        side_header.set_title_widget(Some(&adw::WindowTitle::new("Shelter", "")));
        side_header.set_show_start_title_buttons(false);
        side_header.set_show_end_title_buttons(false);
        let sidebar = adw::ToolbarView::new();
        sidebar.add_top_bar(&side_header);
        let sidebar_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&navigation)
            .build();
        sidebar.set_content(Some(&sidebar_scroll));
        let split = adw::OverlaySplitView::builder()
            .sidebar(&sidebar)
            .content(&toolbar)
            .min_sidebar_width(194.0)
            .max_sidebar_width(225.0)
            .show_sidebar(true)
            .build();
        toggle_sidebar.connect_clicked(glib::clone!(
            #[weak]
            split,
            move |_| {
                split.set_show_sidebar(!split.shows_sidebar());
            }
        ));

        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("Shelter")
            .default_width(900)
            .default_height(620)
            .width_request(350)
            .height_request(360)
            .content(&split)
            .build();
        let narrow =
            adw::Breakpoint::new(adw::BreakpointCondition::parse("max-width: 670sp").unwrap());
        narrow.add_setter(&split, "collapsed", Some(&true.to_value()));
        narrow.add_setter(&split, "show-sidebar", Some(&false.to_value()));
        narrow.add_setter(&toggle_sidebar, "visible", Some(&true.to_value()));
        window.add_breakpoint(narrow);

        let selected = Rc::new(Cell::new(Filter::All));
        list.set_filter_func(glib::clone!(
            #[weak]
            search,
            #[strong]
            selected,
            #[upgrade_or]
            true,
            move |row| {
                let Some(item) = row.downcast_ref::<adw::ActionRow>() else {
                    return false;
                };
                selected.get().accepts(&item.widget_name())
                    && item
                        .title()
                        .to_lowercase()
                        .contains(&search.text().trim().to_lowercase())
            }
        ));
        search.connect_search_changed(glib::clone!(
            #[weak]
            list,
            move |_| list.invalidate_filter()
        ));
        navigation.connect_row_selected(glib::clone!(
            #[weak]
            list,
            #[weak]
            title,
            #[weak]
            split,
            move |_, row| {
                if let Some((filter, name, _)) =
                    row.and_then(|row| Filter::PAGES.get(row.index() as usize))
                {
                    selected.set(*filter);
                    title.set_title(name);
                    list.invalidate_filter();
                    if split.is_collapsed() {
                        split.set_show_sidebar(false);
                    }
                }
            }
        ));
        action(
            &window,
            "add-download",
            &["<Primary>n"],
            glib::clone!(
                #[weak]
                add,
                move || add.emit_clicked()
            ),
        );
        action(
            &window,
            "search-downloads",
            &["<Primary>f"],
            glib::clone!(
                #[weak]
                search_bar,
                #[weak]
                search,
                move || {
                    search_bar.set_search_mode(true);
                    search.grab_focus();
                }
            ),
        );

        Self {
            window,
            header,
            stack,
            list,
            add,
        }
    }
}

pub fn accessible_label(widget: &impl IsA<gtk::Accessible>, label: &str) {
    widget.update_property(&[gtk::accessible::Property::Label(label)]);
}

pub fn icon_button(icon: &str, label: &str) -> gtk::Button {
    let button = gtk::Button::builder()
        .icon_name(icon)
        .tooltip_text(label)
        .build();
    accessible_label(&button, label);
    button
}

pub fn action(
    window: &adw::ApplicationWindow,
    name: &str,
    keys: &[&str],
    callback: impl Fn() + 'static,
) {
    let action = gtk::gio::SimpleAction::new(name, None);
    action.connect_activate(move |_, _| callback());
    window.add_action(&action);
    if let Some(app) = window.application() {
        app.set_accels_for_action(&format!("win.{name}"), keys);
    }
}
