use adw::prelude::*;
use gtk::glib;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

pub const ALL_TAGS_LABEL: &str = "Todas";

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
        (Self::All, "Todas las descargas", "shelter-library-symbolic"),
        (Self::Active, "Activas", "shelter-active-symbolic"),
        (Self::Waiting, "En espera", "shelter-waiting-symbolic"),
        (Self::Paused, "Pausadas", "shelter-paused-symbolic"),
        (Self::Completed, "Completadas", "shelter-completed-symbolic"),
        (Self::Failed, "Fallidas", "shelter-failed-symbolic"),
        (Self::Cancelled, "Canceladas", "shelter-cancelled-symbolic"),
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
    pub sidebar_tools: gtk::Box,
    pub rates: gtk::Label,
    pub play: gtk::Button,
    pub clear: gtk::Button,
    pub traffic: gtk::MenuButton,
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
            .show_separators(true)
            .css_classes(["view", "shelter-downloads"])
            .build();
        accessible_label(&list, "Descargas");
        let add = icon_button("list-add-symbolic", "Agregar descarga");
        add.add_css_class("suggested-action");
        let empty_add = gtk::Button::with_label("Agregar descarga");
        empty_add.add_css_class("suggested-action");
        empty_add.set_halign(gtk::Align::Center);
        empty_add.connect_clicked(glib::clone!(
            #[weak]
            add,
            move |_| add.emit_clicked()
        ));
        let empty = adw::StatusPage::builder()
            .icon_name("shelter-active-symbolic")
            .title("No hay descargas")
            .css_classes(["compact"])
            .child(&empty_add)
            .build();
        let placeholder = adw::StatusPage::builder()
            .icon_name("edit-find-symbolic")
            .title("No hay resultados")
            .description("Cambia la búsqueda o selecciona otra vista.")
            .css_classes(["compact"])
            .build();
        list.set_placeholder(Some(&placeholder));
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&list)
            .vexpand(true)
            .build();
        let downloads = gtk::Box::new(gtk::Orientation::Vertical, 0);
        downloads.set_width_request(855);
        downloads.set_vexpand(true);
        downloads.append(&table_heading());
        downloads.append(&scroll);
        let table_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .child(&downloads)
            .build();
        let empty_scroll_header = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::External)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .child(&table_heading())
            .build();
        let empty_panel = gtk::Box::new(gtk::Orientation::Vertical, 0);
        empty.set_vexpand(true);
        empty_panel.append(&empty_scroll_header);
        empty_panel.append(&empty);
        let stack = gtk::Stack::new();
        stack.add_named(&empty_panel, Some("empty"));
        stack.add_named(&table_scroll, Some("downloads"));
        stack.set_visible_child_name("empty");

        let header = adw::HeaderBar::new();
        header.set_title_widget(Some(&gtk::Box::new(gtk::Orientation::Horizontal, 0)));
        let toggle_sidebar = gtk::ToggleButton::builder()
            .icon_name("shelter-sidebar-symbolic")
            .tooltip_text("Ocultar barra lateral")
            .css_classes(["flat"])
            .build();
        accessible_label(&toggle_sidebar, "Ocultar barra lateral");
        let title = gtk::Label::builder()
            .label("Todas las descargas")
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["title", "heading"])
            .build();
        let logo = gtk::Image::builder()
            .icon_name(crate::APP_ID)
            .pixel_size(32)
            .build();
        accessible_label(&logo, "Shelter");
        let title_group = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        title_group.append(&logo);
        title_group.append(&title);
        header.pack_start(&toggle_sidebar);
        header.pack_start(&title_group);

        let rates = gtk::Label::builder()
            .label("↓ 0 KB/s     ↑ 0 KB/s")
            .width_chars(19)
            .css_classes(["numeric", "dim-label"])
            .build();
        rates.set_tooltip_text(Some("Velocidad de descarga de archivos. La subida permanece en cero mientras Shelter solo descargue archivos."));
        accessible_label(&rates, "Descarga: 0 KB/s. Subida: 0 KB/s.");

        let row_actions = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        row_actions.set_valign(gtk::Align::Center);
        let play = icon_button("media-playback-start-symbolic", "Reanudar descargas");
        let clear = icon_button("shelter-completed-symbolic", "Quitar entradas completadas");
        play.add_css_class("flat");
        clear.add_css_class("flat");
        for control in [&add, &play, &clear] {
            row_actions.append(control);
        }

        let traffic = gtk::MenuButton::builder()
            .label("Sin límite")
            .tooltip_text("Modo de tráfico")
            .valign(gtk::Align::Center)
            .build();
        accessible_label(&traffic, "Modo de tráfico");
        let search = gtk::SearchEntry::builder()
            .placeholder_text("Buscar descargas")
            .width_chars(17)
            .hexpand(true)
            .valign(gtk::Align::Center)
            .build();
        accessible_label(&search, "Buscar descargas");

        let controls = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .column_spacing(8)
            .row_spacing(6)
            .min_children_per_line(1)
            .max_children_per_line(4)
            .build();
        controls.insert(&rates, -1);
        controls.insert(&row_actions, -1);
        controls.insert(&traffic, -1);
        controls.insert(&search, -1);
        for index in 0..4 {
            if let Some(child) = controls.child_at_index(index) {
                child.set_focusable(false);
            }
        }
        let wide_controls = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        wide_controls.append(&controls);
        header.pack_end(&wide_controls);

        let narrow_controls = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        narrow_controls.set_visible(false);
        narrow_controls.set_margin_start(6);
        narrow_controls.set_margin_end(6);
        narrow_controls.set_margin_bottom(6);
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.add_top_bar(&narrow_controls);

        let navigation = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::Single)
            .css_classes(["navigation-sidebar"])
            .build();
        accessible_label(&navigation, "Vistas de descargas");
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
        let tags = gtk::DropDown::from_strings(&[ALL_TAGS_LABEL]);
        accessible_label(&tags, "Filtrar descargas por etiqueta");
        tags.set_hexpand(true);
        let manage_tags = gtk::Button::with_label("Editar");
        manage_tags.set_tooltip_text(Some("Gestionar etiquetas"));
        manage_tags.add_css_class("flat");
        accessible_label(&manage_tags, "Gestionar etiquetas");
        let tag_tools = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        tag_tools.append(&tags);
        tag_tools.append(&manage_tags);
        let tag_heading = gtk::Label::builder()
            .label("Etiquetas")
            .xalign(0.0)
            .css_classes(["caption-heading", "dim-label"])
            .build();
        let tag_section = gtk::Box::new(gtk::Orientation::Vertical, 6);
        tag_section.set_margin_start(12);
        tag_section.set_margin_end(12);
        tag_section.set_margin_bottom(12);
        tag_section.append(&tag_heading);
        tag_section.append(&tag_tools);
        let nav_content = gtk::Box::new(gtk::Orientation::Vertical, 6);
        nav_content.append(&navigation);
        nav_content.append(&tag_section);
        let sidebar_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&nav_content)
            .build();
        let sidebar_tools = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        sidebar_tools.set_margin_start(6);
        sidebar_tools.set_margin_end(6);
        sidebar_tools.set_margin_top(6);
        sidebar_tools.set_margin_bottom(6);
        let sidebar = gtk::Box::new(gtk::Orientation::Vertical, 0);
        sidebar.add_css_class("sidebar");
        sidebar.append(&sidebar_scroll);
        sidebar.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        sidebar.append(&sidebar_tools);
        let split = adw::OverlaySplitView::builder()
            .sidebar(&sidebar)
            .content(&stack)
            .min_sidebar_width(194.0)
            .max_sidebar_width(225.0)
            .build();
        toolbar.set_content(Some(&split));
        split.connect_show_sidebar_notify(glib::clone!(
            #[weak]
            toggle_sidebar,
            move |split| {
                let label = if split.shows_sidebar() {
                    "Ocultar barra lateral"
                } else {
                    "Mostrar barra lateral"
                };
                toggle_sidebar.set_tooltip_text(Some(label));
                accessible_label(&toggle_sidebar, label);
            }
        ));
        split
            .bind_property("show-sidebar", &toggle_sidebar, "active")
            .bidirectional()
            .sync_create()
            .build();

        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("Shelter")
            .default_width(1160)
            .default_height(620)
            .width_request(350)
            .height_request(360)
            .content(&toolbar)
            .build();
        let narrow = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            850.0,
            adw::LengthUnit::Sp,
        ));
        narrow.add_setter(&split, "collapsed", Some(&true.to_value()));
        narrow.add_setter(&narrow_controls, "visible", Some(&true.to_value()));
        narrow.connect_apply(glib::clone!(
            #[weak]
            wide_controls,
            #[weak]
            narrow_controls,
            #[weak]
            controls,
            move |_| {
                wide_controls.remove(&controls);
                narrow_controls.append(&controls);
            }
        ));
        narrow.connect_unapply(glib::clone!(
            #[weak]
            wide_controls,
            #[weak]
            narrow_controls,
            #[weak]
            controls,
            move |_| {
                narrow_controls.remove(&controls);
                wide_controls.append(&controls);
            }
        ));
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
        navigation.connect_row_activated(glib::clone!(
            #[weak]
            list,
            #[weak]
            title,
            #[weak]
            split,
            move |_, row| {
                if let Some((filter, name, _)) = Filter::PAGES.get(row.index() as usize) {
                    selected.set(*filter);
                    title.set_text(name);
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
                search,
                move || {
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
            sidebar_tools,
            rates,
            play,
            clear,
            traffic,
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

const TABLE_WIDTHS: [i32; 5] = [120, 145, 112, 92, 83];
const ROW_ACTIONS_WIDTH: i32 = 108;
const COLUMN_GAP: i32 = 10;

fn column(width: i32) -> gtk::Box {
    let cell = gtk::Box::new(gtk::Orientation::Vertical, 3);
    cell.set_width_request(width);
    cell.set_valign(gtk::Align::Center);
    cell
}

fn cell_label() -> gtk::Label {
    gtk::Label::builder()
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .max_width_chars(1)
        .build()
}

fn table_heading() -> gtk::Box {
    let row = adw::ActionRow::builder()
        .title("Nombre")
        .activatable(false)
        .selectable(false)
        .focusable(false)
        .build();
    row.add_css_class("caption-heading");
    let suffix = gtk::Box::new(gtk::Orientation::Horizontal, COLUMN_GAP);
    for (label, width) in ["Estado", "Transferencia", "Origen", "Velocidad", "Creado"]
        .into_iter()
        .zip(TABLE_WIDTHS)
    {
        let cell = column(width);
        let title = cell_label();
        title.set_text(label);
        title.add_css_class("dim-label");
        cell.append(&title);
        suffix.append(&cell);
    }
    suffix.append(&column(ROW_ACTIONS_WIDTH));
    row.add_suffix(&suffix);

    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["shelter-table-heading"])
        .build();
    list.append(&row);
    let heading = gtk::Box::new(gtk::Orientation::Vertical, 0);
    heading.append(&list);
    heading.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    heading
}

#[derive(Clone)]
pub struct RowColumns {
    pub actions: gtk::Box,
    pub progress: gtk::ProgressBar,
    amount: gtk::Label,
    state: gtk::Label,
    status: gtk::Box,
    state_icon: gtk::Image,
    source: gtk::Label,
    source_kind: gtk::Label,
    speed: gtk::Label,
    eta: gtk::Label,
    created: gtk::Label,
}

impl RowColumns {
    pub fn new(row: &adw::ActionRow) -> Self {
        let suffix = gtk::Box::new(gtk::Orientation::Horizontal, COLUMN_GAP);
        let values = gtk::Box::new(gtk::Orientation::Horizontal, COLUMN_GAP);
        let [status_width, transfer_width, source_width, speed_width, date_width] = TABLE_WIDTHS;

        let state_cell = column(status_width);
        let status = gtk::Box::new(gtk::Orientation::Horizontal, 5);
        status.add_css_class("shelter-status");
        status.add_css_class("caption");
        status.set_halign(gtk::Align::Start);
        let state_icon = gtk::Image::from_icon_name("shelter-waiting-symbolic");
        state_icon.set_pixel_size(14);
        let state = cell_label();
        state.set_max_width_chars(-1);
        status.append(&state_icon);
        status.append(&state);
        state_cell.append(&status);
        values.append(&state_cell);

        let transfer = column(transfer_width);
        let progress = gtk::ProgressBar::builder().hexpand(true).build();
        accessible_label(&progress, "Progreso de la descarga");
        let amount = cell_label();
        amount.add_css_class("dim-label");
        amount.add_css_class("caption");
        amount.add_css_class("numeric");
        transfer.append(&progress);
        transfer.append(&amount);
        values.append(&transfer);

        let source_cell = column(source_width);
        let source = cell_label();
        let source_kind = cell_label();
        source_kind.add_css_class("dim-label");
        source_kind.add_css_class("caption");
        source_cell.append(&source);
        source_cell.append(&source_kind);
        values.append(&source_cell);

        let speed_cell = column(speed_width);
        let speed = cell_label();
        speed.add_css_class("numeric");
        let eta = cell_label();
        eta.add_css_class("dim-label");
        eta.add_css_class("caption");
        speed_cell.append(&speed);
        speed_cell.append(&eta);
        values.append(&speed_cell);

        let created_cell = column(date_width);
        let created = cell_label();
        created.add_css_class("numeric");
        created_cell.append(&created);
        values.append(&created_cell);
        let actions_cell = column(ROW_ACTIONS_WIDTH);
        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        actions.set_halign(gtk::Align::End);
        actions_cell.append(&actions);
        suffix.append(&values);
        suffix.append(&actions_cell);
        row.add_suffix(&suffix);
        Self {
            actions,
            progress,
            amount,
            state,
            status,
            state_icon,
            source,
            source_kind,
            speed,
            eta,
            created,
        }
    }

    pub fn set_source(&self, source: Option<&str>, created: u64) {
        let url = source.and_then(|source| url::Url::parse(source).ok());
        let host = url.as_ref().and_then(url::Url::host_str);
        self.source.set_text(host.unwrap_or("—"));
        self.source.set_tooltip_text(host);
        let kind = match url.as_ref() {
            Some(url) if crate::mediafire::share(url).is_some() => "MediaFire",
            Some(_) => "Descarga directa",
            None => "",
        };
        self.source_kind.set_text(kind);
        let date = (created > 0)
            .then(|| glib::DateTime::from_unix_local((created / 1_000_000) as i64).ok())
            .flatten();
        if let Some(date) = date {
            let short = date.format("%x").unwrap_or_default();
            let full = date.format("%x %X").unwrap_or_default();
            self.created.set_text(&short);
            self.created.set_tooltip_text(Some(&full));
        } else {
            self.created.set_text("—");
            self.created.set_tooltip_text(None);
        }
    }

    pub fn set_state(&self, state: &str, icon: &str, tone: &str) {
        self.state.set_text(state);
        self.state.set_tooltip_text(Some(state));
        self.state_icon.set_icon_name(Some(icon));
        for class in ["success", "warning", "error", "accent", "dim-label"] {
            if tone == class {
                self.status.add_css_class(class);
            } else {
                self.status.remove_css_class(class);
            }
        }
    }

    pub fn set_transfer(&self, amount: &str, speed: &str, eta: &str) {
        self.amount.set_text(amount);
        self.speed.set_text(speed);
        self.eta.set_text(eta);
    }
}
