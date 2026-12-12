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

pub struct Library {
    pub window: adw::ApplicationWindow,
    pub sidebar_header: adw::HeaderBar,
    pub details_split: adw::OverlaySplitView,
    pub details: Rc<DetailsPane>,
    pub rates: gtk::Label,
    pub play: adw::SplitButton,
    pub clear: gtk::Button,
    pub clear_failed: gtk::Button,
    pub selection_bar: gtk::ActionBar,
    pub traffic: gtk::MenuButton,
    pub tags: gtk::MenuButton,
    search: gtk::SearchEntry,
    navigation: gtk::ListBox,
    pub stack: gtk::Stack,
    pub list: gtk::ListBox,
    pub table_metadata: gtk::Box,
    pub add: gtk::Button,
}

impl Library {
    pub fn new(app: &adw::Application) -> Self {
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::Multiple)
            .activate_on_single_click(false)
            .css_classes(["view", "shelter-downloads"])
            .build();
        accessible_label(&list, "Descargas");
        enable_alternating_rows(&list);
        let add = icon_button("list-add-symbolic", "Agregar descarga");
        add.add_css_class("flat");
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
        let (heading, table_metadata) = table_heading();
        downloads.append(&heading);
        downloads.append(&scroll);
        let table_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .child(&downloads)
            .build();
        let (empty_heading, empty_metadata) = table_heading();
        table_metadata
            .bind_property("visible", &empty_metadata, "visible")
            .sync_create()
            .build();
        let empty_scroll_header = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::External)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .child(&empty_heading)
            .build();
        let empty_panel = gtk::Box::new(gtk::Orientation::Vertical, 0);
        empty.set_vexpand(true);
        empty_panel.append(&empty_scroll_header);
        empty_panel.append(&empty);
        let stack = gtk::Stack::new();
        stack.add_named(&empty_panel, Some("empty"));
        stack.add_named(&table_scroll, Some("downloads"));
        stack.set_visible_child_name("empty");
        let table = adw::BreakpointBin::new();
        table.set_size_request(230, 160);
        table.set_child(Some(&stack));
        let compact_table = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            854.0,
            adw::LengthUnit::Px,
        ));
        compact_table.add_setter(&table_metadata, "visible", Some(&false.to_value()));
        compact_table.add_setter(&downloads, "width-request", Some(&450_i32.to_value()));
        table.add_breakpoint(compact_table);

        let header = adw::HeaderBar::new();
        header.set_title_widget(Some(&gtk::Box::new(gtk::Orientation::Horizontal, 0)));
        let clear_failed = icon_button("edit-clear-all-symbolic", "Limpiar todas las fallidas");
        clear_failed.add_css_class("flat");
        clear_failed.set_visible(false);
        clear_failed.set_sensitive(false);
        header.pack_start(&clear_failed);
        let tags = gtk::MenuButton::builder().has_frame(false).build();
        header.pack_start(&tags);

        let rates = gtk::Label::builder()
            .label("↓ 0 KB/s     ↑ 0 KB/s")
            .width_chars(19)
            .css_classes(["numeric", "dim-label"])
            .build();
        rates.set_tooltip_text(Some("Velocidad de descarga de archivos. La subida permanece en cero mientras Shelter solo descargue archivos."));
        accessible_label(&rates, "Descarga: 0 KB/s. Subida: 0 KB/s.");

        let row_actions = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        row_actions.set_valign(gtk::Align::Center);
        let play = adw::SplitButton::builder()
            .icon_name("media-playback-start-symbolic")
            .tooltip_text("Reanudar descargas")
            .dropdown_tooltip("Acciones de la cola")
            .build();
        accessible_label(&play, "Reanudar descargas");
        play.set_sensitive(false);
        let clear = icon_button("shelter-completed-symbolic", "Quitar entradas completadas");
        play.add_css_class("flat");
        clear.add_css_class("flat");
        row_actions.append(&add);
        row_actions.append(&play);
        row_actions.append(&clear);

        let traffic = gtk::MenuButton::builder()
            .label("Sin límite")
            .tooltip_text("Modo de tráfico")
            .has_frame(false)
            .valign(gtk::Align::Center)
            .build();
        accessible_label(&traffic, "Modo de tráfico");

        let controls = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .column_spacing(8)
            .row_spacing(6)
            .min_children_per_line(1)
            .max_children_per_line(3)
            .build();
        controls.insert(&rates, -1);
        controls.insert(&row_actions, -1);
        controls.insert(&traffic, -1);
        for index in 0..3 {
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
        toolbar.set_hexpand(true);
        toolbar.add_top_bar(&header);
        toolbar.add_top_bar(&narrow_controls);
        let selection_bar = gtk::ActionBar::new();
        selection_bar.set_visible(false);
        toolbar.add_bottom_bar(&selection_bar);
        toolbar.set_content(Some(&table));
        let details = Rc::new(DetailsPane::new());
        let details_split = adw::OverlaySplitView::builder()
            .content(&toolbar)
            .sidebar(&details.widget)
            .sidebar_position(gtk::PackType::End)
            .sidebar_width_unit(adw::LengthUnit::Px)
            .min_sidebar_width(258.0)
            .max_sidebar_width(330.0)
            .sidebar_width_fraction(0.33)
            .pin_sidebar(true)
            .show_sidebar(false)
            .enable_show_gesture(false)
            .build();

        let sidebar_header = adw::HeaderBar::builder()
            .title_widget(
                &gtk::Label::builder()
                    .label("Shelter")
                    .css_classes(["heading"])
                    .build(),
            )
            .show_end_title_buttons(false)
            .centering_policy(adw::CenteringPolicy::Loose)
            .css_classes(["flat"])
            .build();
        let sidebar_search = gtk::ToggleButton::builder()
            .icon_name("edit-find-symbolic")
            .tooltip_text("Buscar descargas")
            .css_classes(["flat"])
            .build();
        accessible_label(&sidebar_search, "Buscar descargas");
        sidebar_header.pack_start(&sidebar_search);
        let search = gtk::SearchEntry::builder()
            .placeholder_text("Buscar descargas")
            .width_chars(14)
            .hexpand(true)
            .build();
        accessible_label(&search, "Buscar descargas");
        let search_bar = gtk::SearchBar::builder().child(&search).build();
        search_bar.connect_entry(&search);
        search_bar
            .bind_property("search-mode-enabled", &sidebar_search, "active")
            .bidirectional()
            .sync_create()
            .build();

        let navigation = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::Single)
            .css_classes(["navigation-sidebar"])
            .build();
        accessible_label(&navigation, "Vistas de descargas");
        for (_, name, icon) in Filter::PAGES {
            let item = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            item.set_margin_top(6);
            item.set_margin_bottom(6);
            item.set_margin_start(10);
            item.set_margin_end(10);
            let image = gtk::Image::from_icon_name(icon);
            image.add_css_class("dim-label");
            item.append(&image);
            let label = gtk::Label::builder().label(name).xalign(0.0).build();
            item.append(&label);
            navigation.append(&item);
        }
        navigation.select_row(navigation.row_at_index(0).as_ref());
        let sidebar_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&navigation)
            .build();
        let sidebar = gtk::Box::new(gtk::Orientation::Vertical, 0);
        sidebar.append(&sidebar_header);
        sidebar.append(&search_bar);
        sidebar.append(&sidebar_scroll);

        let layout = adw::OverlaySplitView::builder()
            .sidebar(&sidebar)
            .content(&details_split)
            .min_sidebar_width(200.0)
            .max_sidebar_width(224.0)
            .sidebar_width_fraction(0.2)
            .enable_show_gesture(false)
            .enable_hide_gesture(false)
            .build();

        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("Shelter")
            .default_width(1160)
            .default_height(620)
            .width_request(520)
            .height_request(360)
            .content(&layout)
            .build();
        let compact_details = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            940.0,
            adw::LengthUnit::Px,
        ));
        compact_details.add_setter(&details_split, "collapsed", Some(&true.to_value()));
        compact_details.add_setter(
            &details_split,
            "max-sidebar-width",
            Some(&1200.0.to_value()),
        );
        window.add_breakpoint(compact_details);
        let narrow = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            780.0,
            adw::LengthUnit::Sp,
        ));
        narrow.add_setter(&details_split, "collapsed", Some(&true.to_value()));
        narrow.add_setter(
            &details_split,
            "max-sidebar-width",
            Some(&1200.0.to_value()),
        );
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

        search.connect_search_changed(glib::clone!(
            #[weak]
            list,
            move |_| list.invalidate_filter()
        ));
        navigation.connect_row_selected(glib::clone!(
            #[weak]
            list,
            #[weak]
            clear_failed,
            move |_, row| {
                let filter = row.and_then(|row| Filter::PAGES.get(row.index() as usize));
                clear_failed
                    .set_visible(filter.is_some_and(|(filter, _, _)| *filter == Filter::Failed));
                list.invalidate_filter();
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
            sidebar_header,
            details_split,
            details,
            rates,
            play,
            clear,
            clear_failed,
            selection_bar,
            traffic,
            tags,
            search,
            navigation,
            stack,
            list,
            table_metadata,
            add,
        }
    }
    pub fn attach_filter(&self, queue: &Rc<crate::queue::Queue>) {
        let search = &self.search;
        let navigation = &self.navigation;
        self.list.set_filter_func(glib::clone!(
            #[weak]
            search,
            #[weak]
            navigation,
            #[weak]
            queue,
            #[upgrade_or]
            true,
            move |row| {
                let Some(row) = row.downcast_ref::<adw::ActionRow>() else {
                    return false;
                };
                let filter = navigation
                    .selected_row()
                    .and_then(|row| Filter::PAGES.get(row.index() as usize))
                    .map_or(Filter::All, |(filter, _, _)| *filter);
                filter.accepts(&row.widget_name())
                    && row
                        .title()
                        .to_lowercase()
                        .contains(&search.text().trim().to_lowercase())
                    && queue.matches_tag(row)
            }
        ));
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

pub fn attach_main_menu(library: &Library) {
    let model = gtk::gio::Menu::new();
    for (label, action) in [
        ("_Preferencias…", "win.preferences"),
        ("_Atajos de teclado", "win.show-help-overlay"),
        ("A_cerca de Shelter", "win.about"),
    ] {
        model.append(Some(label), Some(action));
    }
    let menu = gtk::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .tooltip_text("Menú principal")
        .menu_model(&model)
        .css_classes(["flat"])
        .build();
    accessible_label(&menu, "Menú principal");
    library.sidebar_header.pack_end(&menu);
    let window = &library.window;
    let overlay: gtk::ShortcutsWindow =
        gtk::Builder::from_string(include_str!("../data/shortcuts.ui"))
            .object("shortcuts")
            .expect("Shelter keyboard shortcuts");
    window.set_help_overlay(Some(&overlay));
    if let Some(app) = window.application() {
        app.set_accels_for_action("win.show-help-overlay", &["<Primary>question"]);
    }
    action(
        window,
        "main-menu",
        &["F10"],
        glib::clone!(
            #[weak]
            menu,
            move || menu.popup()
        ),
    );
    action(
        window,
        "about",
        &[],
        glib::clone!(
            #[weak]
            window,
            move || {
                adw::AboutWindow::builder()
                    .transient_for(&window)
                    .modal(true)
                    .application_name("Shelter")
                    .application_icon(crate::APP_ID)
                    .version(env!("CARGO_PKG_VERSION"))
                    .website("https://github.com/tpch01/shelter")
                    .license_type(gtk::License::Gpl30Only)
                    .build()
                    .present();
            }
        ),
    );
}

pub struct Detail {
    pub name: String,
    pub state: &'static str,
    pub icon: &'static str,
    pub tone: &'static str,
    pub source: Option<String>,
    pub destination: Option<std::path::PathBuf>,
    pub kind: &'static str,
    pub amount: Option<String>,
    pub progress: Option<f64>,
    pub indeterminate: bool,
    pub speed: Option<String>,
    pub eta: Option<String>,
    pub message: Option<String>,
    pub tags: Vec<String>,
    pub file: Option<std::path::PathBuf>,
    pub created_at: u64,
    pub started_at: Option<u64>,
    pub completed_at: Option<u64>,
}

pub struct DetailsPane {
    pub widget: adw::ToolbarView,
    pub close: gtk::Button,
    pub primary: gtk::Button,
    pub more: gtk::Button,
    pub copy_source: gtk::Button,
    pub edit_tags: gtk::Button,
    scroll: gtk::ScrolledWindow,
    toasts: adw::ToastOverlay,
    primary_content: adw::ButtonContent,
    name: gtk::Label,
    origin: gtk::Label,
    source: gtk::Label,
    state: gtk::Label,
    state_icon: gtk::Image,
    status: gtk::Box,
    progress: gtk::ProgressBar,
    percent: gtk::Label,
    message: gtk::Label,
    amount: gtk::Label,
    transfer: adw::PreferencesGroup,
    speed: adw::ActionRow,
    eta: adw::ActionRow,
    location: adw::PreferencesGroup,
    folder: adw::ActionRow,
    file: adw::ActionRow,
    tags: gtk::Label,
    activity: adw::PreferencesGroup,
    created: adw::ActionRow,
    started: adw::ActionRow,
    completed: adw::ActionRow,
}

impl DetailsPane {
    fn new() -> Self {
        let widget = adw::ToolbarView::new();
        widget.add_css_class("shelter-details-pane");
        let header = adw::HeaderBar::builder()
            .title_widget(&adw::WindowTitle::new("Detalles", ""))
            .show_start_title_buttons(false)
            .build();
        let close = icon_button("go-previous-symbolic", "Volver a las descargas");
        close.add_css_class("flat");
        header.pack_start(&close);
        widget.add_top_bar(&header);

        let body = gtk::Box::new(gtk::Orientation::Vertical, 16);
        body.set_margin_start(16);
        body.set_margin_end(16);
        body.set_margin_top(12);
        body.set_margin_bottom(16);
        let identity = gtk::Box::new(gtk::Orientation::Vertical, 5);
        let name = detail_label();
        name.add_css_class("title-3");
        name.set_ellipsize(gtk::pango::EllipsizeMode::End);
        name.set_lines(2);
        let origin = detail_label();
        origin.add_css_class("caption");
        origin.add_css_class("dim-label");
        let source = detail_label();
        source.add_css_class("dim-label");
        source.add_css_class("caption");
        source.set_ellipsize(gtk::pango::EllipsizeMode::End);
        source.set_lines(2);
        source.set_hexpand(true);
        let copy_source = icon_button("edit-copy-symbolic", "Copiar enlace de origen");
        copy_source.add_css_class("flat");
        copy_source.set_valign(gtk::Align::Start);
        let source_line = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        source_line.append(&source);
        source_line.append(&copy_source);
        let tags = detail_label();
        tags.add_css_class("caption");
        let edit_tags = icon_button("list-add-symbolic", "Editar etiquetas");
        edit_tags.add_css_class("flat");
        edit_tags.set_valign(gtk::Align::Center);
        let tag_line = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        tag_line.append(&edit_tags);
        tag_line.append(&tags);
        identity.append(&name);
        identity.append(&origin);
        identity.append(&source_line);
        identity.append(&tag_line);
        body.append(&identity);

        let state_block = gtk::Box::new(gtk::Orientation::Vertical, 8);
        let status = gtk::Box::new(gtk::Orientation::Horizontal, 5);
        status.set_halign(gtk::Align::Start);
        status.add_css_class("shelter-status");
        let state_icon = gtk::Image::new();
        state_icon.set_pixel_size(14);
        let state = gtk::Label::new(None);
        status.append(&state_icon);
        status.append(&state);
        let percent = gtk::Label::builder()
            .halign(gtk::Align::End)
            .hexpand(true)
            .css_classes(["numeric", "caption-heading"])
            .build();
        let state_line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        state_line.append(&status);
        state_line.append(&percent);
        state_block.append(&state_line);
        let progress = gtk::ProgressBar::new();
        accessible_label(&progress, "Progreso de la descarga");
        state_block.append(&progress);
        let amount = detail_label();
        amount.add_css_class("numeric");
        amount.add_css_class("caption");
        state_block.append(&amount);
        let message = detail_label();
        message.add_css_class("dim-label");
        state_block.append(&message);
        body.append(&state_block);

        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let primary_content = adw::ButtonContent::new();
        let primary = gtk::Button::builder()
            .child(&primary_content)
            .css_classes(["suggested-action"])
            .build();
        let more = icon_button("view-more-symbolic", "Más acciones de la descarga");
        more.add_css_class("flat");
        actions.append(&primary);
        actions.append(&more);
        body.append(&actions);

        let transfer = adw::PreferencesGroup::builder()
            .title("Transferencia")
            .build();
        let speed = detail_row(&transfer, "Velocidad de descarga");
        let eta = detail_row(&transfer, "Tiempo restante");
        body.append(&transfer);

        let location = adw::PreferencesGroup::builder().title("Ubicación").build();
        let folder = detail_row(&location, "Destino");
        let file = detail_row(&location, "Archivo guardado");
        body.append(&location);

        let activity = adw::PreferencesGroup::builder().title("Actividad").build();
        let [completed, started, created] = [
            ("Completado", "shelter-completed-symbolic", "success"),
            ("Iniciado", "media-playback-start-symbolic", "accent"),
            ("Añadido", "list-add-symbolic", "accent"),
        ]
        .map(|(title, icon, tone)| {
            let row = detail_row(&activity, title);
            let image = gtk::Image::from_icon_name(icon);
            image.add_css_class(tone);
            row.add_prefix(&image);
            row
        });
        body.append(&activity);
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&body)
            .build();
        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&scroll));
        toasts.set_vexpand(true);
        widget.set_content(Some(&toasts));
        Self {
            widget,
            close,
            primary,
            more,
            copy_source,
            edit_tags,
            scroll,
            toasts,
            primary_content,
            name,
            origin,
            source,
            state,
            state_icon,
            status,
            progress,
            percent,
            message,
            amount,
            transfer,
            speed,
            eta,
            location,
            folder,
            file,
            tags,
            activity,
            created,
            started,
            completed,
        }
    }

    pub fn source_copied(&self) {
        self.toasts.add_toast(adw::Toast::new("Enlace copiado"));
    }

    pub fn reset_scroll(&self) {
        let adjustment = self.scroll.vadjustment();
        adjustment.set_value(adjustment.lower());
    }

    pub fn update(&self, detail: &Detail, primary: Option<(&str, &str)>) {
        let host = detail
            .source
            .as_deref()
            .and_then(|link| url::Url::parse(link).ok())
            .and_then(|url| url.host_str().map(str::to_owned));
        let origin = host.map_or_else(
            || detail.kind.to_owned(),
            |host| format!("{} · {host}", detail.kind),
        );
        let tags = (!detail.tags.is_empty()).then(|| detail.tags.join(", "));
        let percent = detail
            .progress
            .map(|fraction| format!("{:.0}%", fraction * 100.0));
        let date_and_time =
            |timestamp| recorded_date(timestamp).and_then(|date| date.format("%x %X").ok());
        let created = date_and_time(detail.created_at);
        let started = detail.started_at.and_then(date_and_time);
        let completed = detail.completed_at.and_then(date_and_time);
        let folder = detail
            .destination
            .as_deref()
            .map(|path| path.to_string_lossy());
        let file = detail.file.as_deref().map(|path| path.to_string_lossy());
        for (label, value) in [
            (&self.name, Some(detail.name.as_str())),
            (&self.origin, Some(origin.as_str())),
            (&self.source, detail.source.as_deref()),
            (&self.state, Some(detail.state)),
            (&self.percent, percent.as_deref()),
            (&self.amount, detail.amount.as_deref()),
            (&self.tags, tags.as_deref()),
            (
                &self.message,
                detail.message.as_deref().filter(|text| !text.is_empty()),
            ),
        ] {
            label.set_visible(value.is_some());
            let text = value.unwrap_or_default();
            if label.text() != text {
                label.set_text(text);
            }
        }
        if self.name.tooltip_text().as_deref() != Some(detail.name.as_str()) {
            self.name.set_tooltip_text(Some(&detail.name));
        }
        if self.source.tooltip_text().as_deref() != detail.source.as_deref() {
            self.source.set_tooltip_text(detail.source.as_deref());
        }
        self.copy_source.set_visible(detail.source.is_some());
        self.state_icon.set_icon_name(Some(detail.icon));
        set_status_tone(&self.status, detail.tone);
        self.progress
            .set_visible(detail.progress.is_some() || detail.indeterminate);
        set_status_tone(&self.progress, detail.tone);
        if let Some(fraction) = detail.progress {
            self.progress.set_fraction(fraction);
        } else if detail.indeterminate {
            self.progress.pulse();
        }
        self.primary.set_visible(primary.is_some());
        if let Some((label, icon)) = primary {
            self.primary_content.set_label(label);
            self.primary_content.set_icon_name(icon);
        }
        self.transfer
            .set_visible(detail.speed.is_some() || detail.eta.is_some());
        self.location
            .set_visible(folder.is_some() || file.is_some());
        self.activity
            .set_visible(created.is_some() || started.is_some() || completed.is_some());
        for (row, value) in [
            (&self.speed, detail.speed.as_deref()),
            (&self.eta, detail.eta.as_deref()),
            (&self.folder, folder.as_deref()),
            (&self.file, file.as_deref()),
            (&self.created, created.as_deref()),
            (&self.started, started.as_deref()),
            (&self.completed, completed.as_deref()),
        ] {
            row.set_visible(value.is_some());
            if let Some(text) = value {
                if row.subtitle().as_deref() != Some(text) {
                    row.set_subtitle(text);
                }
            }
        }
    }
}

fn detail_label() -> gtk::Label {
    gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .selectable(true)
        .build()
}

fn detail_row(group: &adw::PreferencesGroup, title: &str) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .title(title)
        .use_markup(false)
        .subtitle_selectable(true)
        .build();
    group.add(&row);
    row
}

fn recorded_date(timestamp: u64) -> Option<glib::DateTime> {
    (timestamp > 0)
        .then(|| glib::DateTime::from_unix_local((timestamp / 1_000_000) as i64).ok())
        .flatten()
}

fn set_status_tone(widget: &impl IsA<gtk::Widget>, tone: &str) {
    for class in ["success", "warning", "error", "accent", "dim-label"] {
        if tone == class {
            widget.add_css_class(class);
        } else {
            widget.remove_css_class(class);
        }
    }
}

type DetailListener = Box<dyn Fn(&[Detail])>;

pub struct BatchInspector {
    window: adw::Window,
    fields: Vec<gtk::Label>,
    actions: gtk::FlowBox,
    listeners: Rc<std::cell::RefCell<Vec<DetailListener>>>,
}

impl BatchInspector {
    pub fn new(parent: &gtk::Window) -> Self {
        let title = "Selected Downloads";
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
        let mut fields = vec![name];
        for (i, key) in ["Status", "Downloads"].into_iter().enumerate() {
            let caption = gtk::Label::builder()
                .label(key)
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
            .default_height(320)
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
            let mut counts = std::collections::BTreeMap::new();
            for detail in &details {
                *counts.entry(detail.state).or_insert(0u32) += 1;
            }
            let values = [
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
            ];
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

const TABLE_WIDTHS: [i32; 5] = [112, 128, 108, 83, 80];
const ROW_ACTIONS_WIDTH: i32 = 76;
const COMPACT_ACTIONS_WIDTH: i32 = 36;
const COLUMN_GAP: i32 = 10;

fn enable_alternating_rows(list: &gtk::ListBox) {
    let weak_list = list.downgrade();
    let pending = Rc::new(Cell::new(false));
    // GTK updates row headers when visible neighbors change. Update the stripes once per batch.
    list.set_header_func(move |_, _| {
        if pending.replace(true) {
            return;
        }
        let pending = pending.clone();
        let list = weak_list.clone();
        glib::idle_add_local_once(move || {
            pending.set(false);
            let Some(list) = list.upgrade() else {
                return;
            };
            let mut shaded = false;
            let mut child = list.first_child();
            while let Some(widget) = child {
                child = widget.next_sibling();
                if widget.is::<gtk::ListBoxRow>() && widget.is_child_visible() {
                    if shaded {
                        widget.add_css_class("shelter-striped-row");
                    } else {
                        widget.remove_css_class("shelter-striped-row");
                    }
                    shaded = !shaded;
                }
            }
        });
    });
}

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

fn table_heading() -> (gtk::Box, gtk::Box) {
    let row = adw::ActionRow::builder()
        .title("Nombre")
        .activatable(false)
        .selectable(false)
        .focusable(false)
        .build();
    row.add_css_class("caption-heading");
    row.add_css_class("dim-label");
    let suffix = gtk::Box::new(gtk::Orientation::Horizontal, COLUMN_GAP);
    let metadata = gtk::Box::new(gtk::Orientation::Horizontal, COLUMN_GAP);
    for (index, (label, width)) in ["Estado", "Transferencia", "Origen", "Velocidad", "Creado"]
        .into_iter()
        .zip(TABLE_WIDTHS)
        .enumerate()
    {
        let cell = column(width);
        let title = cell_label();
        title.set_text(label);
        cell.append(&title);
        if index < 2 {
            suffix.append(&cell);
        } else {
            metadata.append(&cell);
        }
    }
    suffix.append(&metadata);
    let actions = column(ROW_ACTIONS_WIDTH);
    bind_actions_width(&metadata, &actions);
    suffix.append(&actions);
    row.add_suffix(&suffix);

    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["shelter-table-heading"])
        .build();
    list.append(&row);
    let heading = gtk::Box::new(gtk::Orientation::Vertical, 0);
    heading.append(&list);
    heading.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    (heading, metadata)
}

fn bind_actions_width(metadata: &gtk::Box, actions: &gtk::Box) {
    metadata
        .bind_property("visible", actions, "width-request")
        .transform_to(|_, wide: bool| {
            Some(if wide {
                ROW_ACTIONS_WIDTH
            } else {
                COMPACT_ACTIONS_WIDTH
            })
        })
        .sync_create()
        .build();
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
    pub fn new(row: &adw::ActionRow, table_metadata: &gtk::Box, menu: &gtk::Button) -> Self {
        let suffix = gtk::Box::new(gtk::Orientation::Horizontal, COLUMN_GAP);
        let values = gtk::Box::new(gtk::Orientation::Horizontal, COLUMN_GAP);
        let [status_width, transfer_width, source_width, speed_width, date_width] = TABLE_WIDTHS;
        let metadata = gtk::Box::new(gtk::Orientation::Horizontal, COLUMN_GAP);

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
        metadata.append(&source_cell);

        let speed_cell = column(speed_width);
        let speed = cell_label();
        speed.add_css_class("numeric");
        let eta = cell_label();
        eta.add_css_class("dim-label");
        eta.add_css_class("caption");
        speed_cell.append(&speed);
        speed_cell.append(&eta);
        metadata.append(&speed_cell);

        let created_cell = column(date_width);
        let created = cell_label();
        created.add_css_class("numeric");
        created_cell.append(&created);
        metadata.append(&created_cell);
        values.append(&metadata);

        let actions_cell = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        actions_cell.set_valign(gtk::Align::Center);
        actions_cell.set_halign(gtk::Align::End);
        actions_cell.set_hexpand(false);
        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        actions.set_hexpand(true);
        actions.set_halign(gtk::Align::End);
        actions_cell.append(&actions);
        actions_cell.append(menu);
        bind_actions_width(table_metadata, &actions_cell);
        for widget in [&metadata, &actions] {
            table_metadata
                .bind_property("visible", widget, "visible")
                .sync_create()
                .build();
        }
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

    pub fn set_source(&self, source: Option<&str>, created: u64, kind: &str) {
        let url = source.and_then(|source| url::Url::parse(source).ok());
        let host = url.as_ref().and_then(url::Url::host_str);
        self.source.set_text(host.unwrap_or("—"));
        self.source.set_tooltip_text(host);
        self.source_kind.set_text(kind);
        if let Some(date) = recorded_date(created) {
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
        set_status_tone(&self.status, tone);
    }

    pub fn set_transfer(&self, amount: &str, speed: &str, eta: &str) {
        self.amount.set_text(amount);
        self.speed.set_text(speed);
        self.eta.set_text(eta);
    }
}
