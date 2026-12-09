use adw::prelude::*;
use gtk::glib;
use std::cell::{Cell, RefCell};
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
        (Self::All, "All Downloads", "shelter-library-symbolic"),
        (Self::Active, "Active", "shelter-active-symbolic"),
        (Self::Waiting, "Waiting", "shelter-waiting-symbolic"),
        (Self::Paused, "Paused", "shelter-paused-symbolic"),
        (Self::Completed, "Completed", "shelter-completed-symbolic"),
        (Self::Failed, "Failed", "shelter-failed-symbolic"),
        (Self::Cancelled, "Cancelled", "shelter-cancelled-symbolic"),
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

type RowFilter = Box<dyn Fn(&adw::ActionRow) -> bool>;

pub struct Library {
    pub window: adw::ApplicationWindow,
    pub header: adw::HeaderBar,
    pub stack: gtk::Stack,
    pub list: gtk::ListBox,
    pub add: gtk::Button,
    pub tags: gtk::DropDown,
    pub manage_tags: gtk::Button,
    extra_filter: Rc<RefCell<Option<RowFilter>>>,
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
            .icon_name("shelter-active-symbolic")
            .title("No Downloads")
            .css_classes(["compact"])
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
            let item = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            item.set_margin_top(8);
            item.set_margin_bottom(8);
            item.set_margin_start(10);
            item.set_margin_end(10);
            item.append(&gtk::Image::from_icon_name(icon));
            let label = gtk::Label::builder().label(name).xalign(0.0).build();
            item.append(&label);
            navigation.append(&item);
        }
        navigation.select_row(navigation.row_at_index(0).as_ref());
        let tags = gtk::DropDown::from_strings(&["All Tags"]);
        accessible_label(&tags, "Filter downloads by tag");
        tags.set_hexpand(true);
        let manage_tags = icon_button("emblem-system-symbolic", "Manage Tags");
        let tag_tools = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        tag_tools.append(&tags);
        tag_tools.append(&manage_tags);
        tag_tools.set_margin_start(12);
        tag_tools.set_margin_end(12);
        tag_tools.set_margin_bottom(12);
        let nav_content = gtk::Box::new(gtk::Orientation::Vertical, 6);
        nav_content.append(&navigation);
        nav_content.append(&tag_tools);
        let side_header = adw::HeaderBar::new();
        side_header.set_title_widget(Some(&adw::WindowTitle::new("Shelter", "")));
        side_header.set_show_start_title_buttons(false);
        side_header.set_show_end_title_buttons(false);
        let sidebar = adw::ToolbarView::new();
        sidebar.add_top_bar(&side_header);
        let sidebar_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&nav_content)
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
        let extra_filter: Rc<RefCell<Option<RowFilter>>> = Rc::default();
        let tag_filter = extra_filter.clone();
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
                    && tag_filter
                        .borrow()
                        .as_ref()
                        .is_none_or(|filter| filter(item))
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

        tags.connect_selected_notify(glib::clone!(
            #[weak]
            list,
            move |_| list.invalidate_filter()
        ));
        Self {
            window,
            header,
            stack,
            list,
            add,
            tags,
            manage_tags,
            extra_filter,
        }
    }

    pub fn set_tag_filter(&self, filter: impl Fn(&adw::ActionRow) -> bool + 'static) {
        *self.extra_filter.borrow_mut() = Some(Box::new(filter));
        self.list.invalidate_filter();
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

pub struct Detail {
    pub name: String,
    pub state: &'static str,
    pub source: Option<String>,
    pub destination: Option<std::path::PathBuf>,
    pub kind: &'static str,
    pub amount: Option<String>,
    pub progress: Option<String>,
    pub speed: Option<String>,
    pub eta: Option<String>,
    pub message: Option<String>,
    pub tags: Vec<String>,
    pub file: Option<std::path::PathBuf>,
}

type DetailListener = Box<dyn Fn(&[Detail])>;

pub struct Inspector {
    window: adw::Window,
    fields: Vec<gtk::Label>,
    actions: gtk::FlowBox,
    listeners: Rc<std::cell::RefCell<Vec<DetailListener>>>,
    batch: bool,
}

impl Inspector {
    pub fn new(parent: &gtk::Window, batch: bool) -> Self {
        let title = if batch {
            "Selected Downloads"
        } else {
            "Download Details"
        };
        let header = adw::HeaderBar::new();
        header.set_title_widget(Some(&adw::WindowTitle::new(title, "")));
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        let panel = gtk::Box::new(gtk::Orientation::Vertical, 18);
        panel.set_margin_start(20);
        panel.set_margin_end(20);
        panel.set_margin_top(20);
        panel.set_margin_bottom(20);
        let name = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .selectable(true)
            .css_classes(["title-2"])
            .build();
        panel.append(&name);
        let grid = gtk::Grid::builder()
            .column_spacing(18)
            .row_spacing(10)
            .build();
        let keys: &[&str] = if batch {
            &["Status", "Downloads"]
        } else {
            &[
                "Status",
                "Type",
                "Source",
                "Destination",
                "Size",
                "Progress",
                "Speed",
                "Remaining",
                "Details",
                "Tags",
            ]
        };
        let mut fields = vec![name];
        for (i, key) in keys.iter().enumerate() {
            let caption = gtk::Label::builder()
                .label(*key)
                .xalign(0.0)
                .valign(gtk::Align::Start)
                .css_classes(["dim-label"])
                .build();
            let value = gtk::Label::builder()
                .xalign(0.0)
                .hexpand(true)
                .wrap(true)
                .wrap_mode(gtk::pango::WrapMode::WordChar)
                .selectable(true)
                .build();
            use gtk::accessible::Relation;
            value.update_relation(&[Relation::LabelledBy(&[caption.upcast_ref()])]);
            grid.attach(&caption, 0, i as i32, 1, 1);
            grid.attach(&value, 1, i as i32, 1, 1);
            fields.push(value);
        }
        panel.append(&grid);
        let actions = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .column_spacing(6)
            .row_spacing(6)
            .build();
        panel.append(&actions);
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&panel)
            .build();
        toolbar.set_content(Some(&scroll));
        let window = adw::Window::builder()
            .title(title)
            .transient_for(parent)
            .destroy_with_parent(true)
            .default_width(500)
            .default_height(if batch { 320 } else { 450 })
            .content(&toolbar)
            .build();
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(glib::clone!(
            #[weak]
            window,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, _| {
                if key == gtk::gdk::Key::Escape {
                    window.close();
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            }
        ));
        window.add_controller(keys);
        Self {
            window,
            fields,
            actions,
            listeners: Rc::default(),
            batch,
        }
    }

    pub fn add_action(&self, button: &gtk::Button) {
        self.actions.insert(button, -1);
    }

    pub fn when_updated(&self, listener: impl Fn(&[Detail]) + 'static) {
        self.listeners.borrow_mut().push(Box::new(listener));
    }

    pub fn bind(&self, details: impl Fn() -> Option<Vec<Detail>> + 'static) {
        let weak_fields = self
            .fields
            .iter()
            .map(|field| field.downgrade())
            .collect::<Vec<_>>();
        let window = self.window.downgrade();
        let batch = self.batch;
        let listeners = self.listeners.clone();
        glib::timeout_add_local(std::time::Duration::from_millis(200), move || {
            let Some(window) = window.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if !window.is_visible() {
                return glib::ControlFlow::Break;
            }
            let Some(details) = details() else {
                return glib::ControlFlow::Break;
            };
            let values = if batch {
                let mut counts = std::collections::BTreeMap::new();
                for detail in &details {
                    *counts.entry(detail.state).or_insert(0u32) += 1;
                }
                vec![
                    format!("{} Selected", details.len()),
                    counts
                        .into_iter()
                        .map(|(state, count)| format!("{count} {state}"))
                        .collect::<Vec<_>>()
                        .join(" · "),
                    details
                        .iter()
                        .map(|detail| detail.name.as_str())
                        .collect::<Vec<_>>()
                        .join("\n"),
                ]
            } else if let Some(detail) = details.first() {
                let or_dash = |value: Option<&str>| value.unwrap_or("—").to_owned();
                vec![
                    detail.name.clone(),
                    detail.state.into(),
                    detail.kind.into(),
                    or_dash(detail.source.as_deref()),
                    detail
                        .file
                        .as_ref()
                        .or(detail.destination.as_ref())
                        .map_or_else(|| "—".into(), |path| path.display().to_string()),
                    or_dash(detail.amount.as_deref()),
                    or_dash(detail.progress.as_deref()),
                    or_dash(detail.speed.as_deref()),
                    or_dash(detail.eta.as_deref()),
                    or_dash(detail.message.as_deref()),
                    if detail.tags.is_empty() {
                        "—".into()
                    } else {
                        detail.tags.join(", ")
                    },
                ]
            } else {
                vec!["Download Removed".into()]
            };
            for (index, field) in weak_fields.iter().enumerate() {
                if let Some(field) = field.upgrade() {
                    let value = values.get(index).map_or("—", String::as_str);
                    if field.text() != value {
                        field.set_text(value);
                    }
                }
            }
            for listener in listeners.borrow().iter() {
                listener(&details);
            }
            glib::ControlFlow::Continue
        });
    }

    pub fn present(&self) {
        self.window.present();
    }
}

pub fn open_file(path: &std::path::Path, parent: Option<&gtk::Window>) {
    let file = gtk::gio::File::for_path(path);
    if let Err(error) =
        gtk::gio::AppInfo::launch_default_for_uri(&file.uri(), gtk::gio::AppLaunchContext::NONE)
    {
        if let Some(parent) = parent {
            crate::report_error(parent, "Could not open the file", &error.to_string());
        }
    }
}

pub fn reveal_file(path: std::path::PathBuf, parent: Option<gtk::Window>) {
    let folder = path.parent().map(std::path::Path::to_path_buf);
    glib::MainContext::default().spawn_local(async move {
        #[cfg(target_os = "linux")]
        {
            use gtk::gio;
            let uri = gio::File::for_path(&path).uri().to_string();
            let arguments = (vec![uri], "").to_variant();
            if let Ok(bus) = gio::bus_get_future(gio::BusType::Session).await {
                if bus
                    .call_future(
                        Some("org.freedesktop.FileManager1"),
                        "/org/freedesktop/FileManager1",
                        "org.freedesktop.FileManager1",
                        "ShowItems",
                        Some(&arguments),
                        None,
                        gio::DBusCallFlags::NONE,
                        2000,
                    )
                    .await
                    .is_ok()
                {
                    return;
                }
            }
        }
        if let Some(folder) = folder {
            open_file(&folder, parent.as_ref());
        }
    });
}
