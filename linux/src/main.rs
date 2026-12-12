use adw::prelude::*;
mod direct;
mod engine;
mod history;
mod import;
mod media;
mod media_dialog;
mod mediafire;
mod network;
mod network_dialog;
mod preferences;
mod queue;
mod request_headers;
mod tags;
mod torrent;
mod torrent_dialog;
mod traffic;
mod ui;
mod vpn;
mod vpn_dialog;
use gtk::glib;
use std::path::PathBuf;
use std::sync::mpsc;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Duration;

const APP_ID: &str = "io.github.tpch01.Shelter";

fn main() -> glib::ExitCode {
    gtk::gio::resources_register_include!("shelter.gresource").expect("embedded Shelter resources");
    glib::set_application_name("Shelter");
    let app = adw::Application::builder()
        .application_id(APP_ID)
        .flags(gtk::gio::ApplicationFlags::HANDLES_OPEN)
        .build();
    app.connect_startup(|_| {
        if let Some(display) = gtk::gdk::Display::default() {
            gtk::IconTheme::for_display(&display)
                .add_resource_path("/io/github/tpch01/Shelter/icons");
        }
        gtk::Window::set_default_icon_name(APP_ID);
        #[cfg(target_os = "macos")]
        set_macos_app_icon();
    });
    app.connect_activate(build_ui);
    let show = gtk::gio::SimpleAction::new("show", None);
    show.connect_activate(glib::clone!(
        #[weak]
        app,
        move |_, _| app.activate()
    ));
    app.add_action(&show);
    app.connect_open(|app, files, _| {
        build_ui(app);
        if let Some(window) = app.active_window() {
            for file in files {
                let _ = gtk::prelude::WidgetExt::activate_action(
                    &window,
                    "win.open-input",
                    Some(&file.uri().to_variant()),
                );
            }
        }
    });
    app.run()
}

#[cfg(target_os = "macos")]
fn set_macos_app_icon() {
    use gtk::gio;
    use objc2::{rc::autoreleasepool, AnyThread, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::NSData;

    let png = gio::resources_lookup_data(
        "/io/github/tpch01/Shelter/icons/256x256/apps/io.github.tpch01.Shelter.png",
        gio::ResourceLookupFlags::NONE,
    )
    .expect("embedded Shelter icon");
    autoreleasepool(|_| {
        let main_thread = MainThreadMarker::new().expect("GTK starts on the main thread");
        let app = NSApplication::sharedApplication(main_thread);
        let data = NSData::with_bytes(png.as_ref());
        let icon = NSImage::initWithData(NSImage::alloc(), &data).expect("valid Shelter icon PNG");
        // SAFETY: The icon is a live, non-null NSImage and AppKit retains it.
        unsafe { app.setApplicationIconImage(Some(&icon)) };
    });
}

fn build_ui(app: &adw::Application) {
    if let Some(window) = app.active_window() {
        window.present();
        return;
    }
    let library = ui::Library::new(app);
    let window = library.window.clone();
    let list = &library.list;
    let add = &library.add;
    let queue = queue::Queue::new(&library);
    window.connect_close_request(glib::clone!(
        #[weak]
        queue,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |window| queue.close_when_idle(window)
    ));
    queue.load_tags();
    queue.attach_tag_filter(&library);
    queue.restore();
    queue.attach_automation();
    queue.attach_header(&library);
    queue.attach_details(&library);
    queue.watch_torrents();
    ui::attach_main_menu(&library);
    ui::action(
        &window,
        "download-details",
        &["<Alt>Return"],
        glib::clone!(
            #[weak]
            queue,
            move || {
                queue.show_selected_details();
            }
        ),
    );
    list.connect_row_activated(glib::clone!(
        #[weak]
        queue,
        move |_, row| {
            if let Some(row) = row.downcast_ref::<adw::ActionRow>() {
                queue.show_row_details(row);
            }
        }
    ));
    let settings_queue = queue.clone();
    ui::action(&window, "preferences", &["<Primary>comma"], move || {
        settings_queue.show_preferences()
    });
    let open_input = gtk::gio::SimpleAction::new("open-input", Some(glib::VariantTy::STRING));
    ui::action(
        &window,
        "import-links",
        &["<Primary><Shift>n"],
        glib::clone!(
            #[weak]
            queue,
            move || import::show(&queue, "")
        ),
    );
    open_input.connect_activate(glib::clone!(
        #[weak]
        queue,
        move |_, uri| {
            if let Some(uri) = uri.and_then(glib::Variant::str) {
                import::open(&queue, uri);
            }
        }
    ));
    window.add_action(&open_input);
    add.connect_clicked(glib::clone!(
        #[weak]
        window,
        #[weak]
        queue,
        move |_| {
            let dialog = gtk::Dialog::builder()
                .title("Añadir descarga")
                .transient_for(&window)
                .modal(true)
                .use_header_bar(1)
                .default_width(460)
                .build();
            dialog.add_button("Cancelar", gtk::ResponseType::Cancel);
            dialog.add_button("Descargar", gtk::ResponseType::Accept)
                .add_css_class("suggested-action");
            let content = dialog.content_area();
            content.set_spacing(12);
            content.set_margin_top(18);
            content.set_margin_bottom(18);
            content.set_margin_start(18);
            content.set_margin_end(18);
            let source = adw::PreferencesGroup::new();
            let entry = adw::EntryRow::builder()
                .title("Enlace directo")
                .input_purpose(gtk::InputPurpose::Url)
                .activates_default(true)
                .build();
            source.add(&entry);
            content.append(&source);

            let types = gtk::gio::Menu::new();
            types.append(Some("Video o audio…"), Some("input.media"));
            types.append(Some("Torrent o magnet…"), Some("input.torrent"));
            types.append(Some("Importar enlaces…"), Some("input.import"));
            let formats = gtk::MenuButton::builder()
                .label("Otros tipos de descarga")
                .menu_model(&types)
                .has_frame(false)
                .halign(gtk::Align::Start)
                .build();
            let actions = gtk::gio::SimpleActionGroup::new();
            let media = gtk::gio::SimpleAction::new("media", None);
            let torrent = gtk::gio::SimpleAction::new("torrent", None);
            let import_links = gtk::gio::SimpleAction::new("import", None);
            media.connect_activate(glib::clone!(#[weak] dialog, #[weak] entry, #[weak] queue, move |_, _| {
                let text = entry.text();
                dialog.close();
                media_dialog::show(&queue, text.trim());
            }));
            torrent.connect_activate(glib::clone!(#[weak] dialog, #[weak] entry, #[weak] queue, move |_, _| {
                let text = entry.text();
                let source = url::Url::parse(text.trim()).ok().filter(import::is_torrent);
                dialog.close();
                torrent_dialog::show(&queue, source.as_ref().map(url::Url::as_str));
            }));
            import_links.connect_activate(glib::clone!(#[weak] dialog, #[weak] entry, #[weak] queue, move |_, _| {
                let text = entry.text();
                dialog.close();
                import::show(&queue, text.trim());
            }));
            for action in [&media, &torrent, &import_links] {
                actions.add_action(action);
            }
            formats.insert_action_group("input", Some(&actions));
            content.append(&formats);

            let options = adw::PreferencesGroup::new();
            let headers = gtk::TextView::builder()
                .monospace(true)
                .wrap_mode(gtk::WrapMode::Char)
                .top_margin(8)
                .bottom_margin(8)
                .left_margin(12)
                .right_margin(12)
                .build();
            ui::accessible_label(&headers, "Cabeceras HTTP opcionales");
            let headers_scroll = gtk::ScrolledWindow::builder()
                .child(&headers)
                .min_content_height(80)
                .build();
            let headers_section = adw::ExpanderRow::builder()
                .title("Cabeceras HTTP")
                .build();
            headers_section.add_row(&headers_scroll);
            let connection_row = adw::ActionRow::builder()
                .title("Conexiones")
                .subtitle("Si el servidor lo permite")
                .build();
            let connections = gtk::SpinButton::with_range(1.0, 8.0, 1.0);
            connections.set_value(f64::from(queue.download_connections()));
            connections.set_valign(gtk::Align::Center);
            ui::accessible_label(&connections, "Conexiones si el servidor lo permite");
            connection_row.add_suffix(&connections);
            let start_paused = adw::SwitchRow::builder()
                .title("Añadir en pausa")
                .active(!queue.starts_automatically())
                .build();
            options.add(&connection_row);
            options.add(&start_paused);
            options.add(&headers_section);
            content.append(&options);

            let validation = gtk::Label::new(None);
            validation.add_css_class("error");
            validation.set_xalign(0.0);
            validation.set_wrap(true);
            validation.set_visible(false);
            content.append(&validation);
            entry.connect_changed(glib::clone!(#[weak] validation, move |entry| {
                entry.remove_css_class("error");
                validation.set_visible(false);
            }));
            dialog.set_default_response(gtk::ResponseType::Accept);
            entry.grab_focus();
            dialog.connect_response(glib::clone!(
                #[weak]
                window,
                #[weak]
                queue,
                move |dialog, response| {
                    if response == gtk::ResponseType::Accept {
                        let text = entry.text().to_string();
                        if url::Url::parse(text.trim()).is_ok_and(|url| import::is_torrent(&url)) {
                            dialog.close();
                            torrent_dialog::show(&queue, Some(text.trim()));
                            return;
                        }
                        if url::Url::parse(text.trim()).is_ok_and(|url| media::is_known_host(&url)) {
                            dialog.close();
                            media_dialog::show(&queue, text.trim());
                            return;
                        }
                        match url::Url::parse(&text) {
                            Ok(url) if matches!(url.scheme(), "http" | "https") => {
                                let buffer = headers.buffer();
                                let text =
                                    buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
                                let parsed_headers = match parse_request_headers(&text) {
                                    Ok(headers) => headers,
                                    Err(error) => {
                                        validation.set_text(&error);
                                        validation.set_visible(true);
                                        return;
                                    }
                                };
                                if mediafire::share(&url).is_some() && !parsed_headers.is_empty() {
                                    validation.set_text("Usa el enlace directo al archivo de MediaFire para enviar cabeceras personalizadas.");
                                    validation.set_visible(true);
                                    return;
                                }
                                let folder = queue.desktop_settings().destination(false);
                                let connections = connections.value_as_int() as u8;
                                let paused = start_paused.is_active();
                                choose_download_folder(window.upcast_ref(), folder, glib::clone!(
                                    #[weak]
                                    queue,
                                    move |folder| {
                                        if let Some(mediafire::Share::Folder(key)) = mediafire::share(&url) {
                                            select_mediafire_files(key.to_owned(), folder, connections, paused, &queue);
                                        } else {
                                            let job = direct::Job::new(&url, folder, !parsed_headers.is_empty(), false)
                                                .with_connections(connections);
                                            queue.add(job, parsed_headers.clone(), paused);
                                        }
                                    }
                                ));
                            }
                            _ => {
                                entry.add_css_class("error");
                                validation.set_text("Ingresa un enlace HTTP o HTTPS válido.");
                                validation.set_visible(true);
                                return;
                            }
                        }
                    }
                    dialog.close();
                }
            ));
            dialog.present();
        }
    ));
    gtk::prelude::GtkWindowExt::set_focus(&window, Some(add));
    window.present();
}

fn choose_download_folder(
    parent: &gtk::Window,
    initial: PathBuf,
    selected: impl Fn(PathBuf) + 'static,
) {
    let chooser = gtk::FileChooserNative::new(
        Some("Elegir carpeta de descarga"),
        Some(parent),
        gtk::FileChooserAction::SelectFolder,
        Some("Seleccionar"),
        Some("Cancelar"),
    );
    let _ = chooser.set_current_folder(Some(&gtk::gio::File::for_path(initial)));
    chooser.connect_response(move |chooser, response| {
        if response == gtk::ResponseType::Accept {
            if let Some(folder) = chooser.file().and_then(|file| file.path()) {
                selected(folder);
            }
        }
        chooser.destroy();
    });
    chooser.show();
}

enum Update {
    Name(String),
    Progress(u64, Option<u64>),
    Retry(String),
    Torrent(torrent::Activity),
    TorrentFiles(Vec<torrent::TorrentFile>),
    Finished(Box<direct::Job>, queue::Finished),
}

fn select_mediafire_files(
    key: String,
    folder: PathBuf,
    connections: u8,
    paused: bool,
    queue: &std::rc::Rc<queue::Queue>,
) {
    let Some(window) = queue.parent() else {
        return;
    };
    let proxy = match queue.network().and_then(|settings| settings.proxy_url()) {
        Ok(proxy) => proxy,
        Err(error) => {
            report_error(
                &window,
                "Could not load network preferences",
                &error.to_string(),
            );
            return;
        }
    };
    let dialog = gtk::Dialog::builder()
        .title("MediaFire Folder")
        .transient_for(&window)
        .modal(true)
        .default_width(480)
        .build();
    dialog.add_button("Cancel", gtk::ResponseType::Cancel);
    dialog.set_response_sensitive(gtk::ResponseType::Accept, false);
    let status = gtk::Label::new(Some("Loading public files…"));
    status.set_wrap(true);
    let content = dialog.content_area();
    content.set_margin_start(18);
    content.set_margin_end(18);
    content.set_margin_bottom(12);
    content.append(&status);
    let cancelled = Arc::new(AtomicBool::new(false));
    let dialog_cancelled = cancelled.clone();
    dialog.connect_close_request(move |_| {
        dialog_cancelled.store(true, Ordering::Relaxed);
        glib::Propagation::Proceed
    });
    dialog.connect_response(|dialog, response| {
        if response != gtk::ResponseType::Accept {
            dialog.close();
        }
    });
    let (send, receive) = mpsc::channel();
    let worker_cancelled = cancelled.clone();
    std::thread::spawn(move || {
        let _ = send.send(
            mediafire::list_folder(&key, &worker_cancelled, proxy.as_ref())
                .map_err(|error| error.to_string()),
        );
    });
    glib::timeout_add_local(
        Duration::from_millis(150),
        glib::clone!(
            #[weak]
            dialog,
            #[weak]
            queue,
            #[upgrade_or]
            glib::ControlFlow::Break,
            move || {
                if cancelled.load(Ordering::Relaxed) {
                    return glib::ControlFlow::Break;
                }
                let result = match receive.try_recv() {
                    Ok(result) => result,
                    Err(mpsc::TryRecvError::Empty) => return glib::ControlFlow::Continue,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        Err("Could not load MediaFire files".into())
                    }
                };
                match result {
                    Ok(files) => {
                        status.set_text("Choose files to download");
                        let choices = gtk::Box::new(gtk::Orientation::Vertical, 4);
                        let mut files_with_choices = Vec::new();
                        let accept = dialog.add_button("Download", gtk::ResponseType::Accept);
                        let selected = std::rc::Rc::new(std::cell::Cell::new(files.len()));
                        for (name, url) in files {
                            let check = gtk::CheckButton::with_label(&name);
                            check.set_active(true);
                            let count = selected.clone();
                            check.connect_toggled(glib::clone!(
                                #[weak]
                                accept,
                                move |check| {
                                    count.set(if check.is_active() {
                                        count.get() + 1
                                    } else {
                                        count.get() - 1
                                    });
                                    accept.set_sensitive(count.get() > 0);
                                }
                            ));
                            choices.append(&check);
                            files_with_choices.push((check, url));
                        }
                        let scroll = gtk::ScrolledWindow::builder()
                            .min_content_height(300)
                            .child(&choices)
                            .build();
                        dialog.content_area().append(&scroll);
                        dialog.set_response_sensitive(gtk::ResponseType::Accept, true);
                        let folder = folder.clone();
                        dialog.connect_response(glib::clone!(
                            #[weak]
                            queue,
                            move |dialog, response| {
                                if response == gtk::ResponseType::Accept {
                                    for (choice, url) in &files_with_choices {
                                        if choice.is_active() {
                                            let job =
                                                direct::Job::new(url, folder.clone(), false, false)
                                                    .with_connections(connections);
                                            queue.add(job, Default::default(), paused);
                                        }
                                    }
                                    dialog.close();
                                }
                            }
                        ));
                    }
                    Err(error) => status.set_text(&error),
                }
                glib::ControlFlow::Break
            }
        ),
    );
    dialog.present();
}

fn report_error(window: &gtk::Window, title: &str, detail: &str) {
    let dialog = gtk::MessageDialog::builder()
        .transient_for(window)
        .modal(true)
        .message_type(gtk::MessageType::Error)
        .buttons(gtk::ButtonsType::Close)
        .text(title)
        .secondary_text(detail)
        .build();
    dialog.connect_response(|dialog, _| dialog.close());
    dialog.present();
}

fn estimate_remaining(bytes: u64, total: u64, elapsed: f64) -> Option<u64> {
    if bytes == 0 || bytes >= total || !elapsed.is_finite() || elapsed <= 0.0 {
        return None;
    }
    Some((((total - bytes) as f64 * elapsed) / bytes as f64).ceil() as u64)
}

#[derive(Debug)]
struct HttpStatus(reqwest::StatusCode);

impl std::fmt::Display for HttpStatus {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "HTTP {}", self.0)
    }
}

impl std::error::Error for HttpStatus {}

fn request_with_retry(
    url: &url::Url,
    headers: &reqwest::header::HeaderMap,
    cancelled: &AtomicBool,
    proxy: Option<&url::Url>,
    interface: Option<&str>,
) -> Result<reqwest::blocking::Response, Box<dyn std::error::Error>> {
    let restrict_redirects = headers
        .keys()
        .any(|name| !matches!(name.as_str(), "range" | "if-range"));
    let mut client = reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() >= 10 {
                return attempt.error("Too many redirects");
            }
            if let Some(first) = attempt.previous().first() {
                if restrict_redirects
                    && (first.scheme() != attempt.url().scheme()
                        || first.host_str() != attempt.url().host_str()
                        || first.port_or_known_default() != attempt.url().port_or_known_default())
                {
                    return attempt
                        .error("Redirect to another origin is not allowed with custom headers");
                }
            }
            attempt.follow()
        }));
    if let Some(proxy) = proxy {
        client =
            client.proxy(reqwest::Proxy::all(proxy.as_str()).map_err(|error| error.without_url())?);
    }
    if let Some(interface) = interface {
        network::interface_addresses(interface)?;
        client = client.interface(interface);
    }
    let client = client.build()?;
    for attempt in 0..3 {
        if cancelled.load(Ordering::Relaxed) {
            return Err("Download cancelled".into());
        }
        match client.get(url.clone()).headers(headers.clone()).send() {
            Ok(response)
                if attempt < 2
                    && (response.status().is_server_error()
                        || response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS) => {}
            Ok(response) if !response.status().is_success() => {
                return Err(HttpStatus(response.status()).into())
            }
            Ok(response) => return Ok(response),
            Err(error) if attempt == 2 || !(error.is_connect() || error.is_timeout()) => {
                return Err(format!("Network request failed: {}", error.without_url()).into())
            }
            Err(_) => {}
        }
        std::thread::sleep(Duration::from_millis(250 * (attempt + 1)));
    }
    unreachable!("the last request returns a result")
}

fn safe_filename(name: &str) -> bool {
    !name.trim().is_empty()
        && name != "."
        && name != ".."
        && name.len() <= 240
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control)
}

fn download_name(url: &url::Url, disposition: Option<&str>) -> String {
    let mut plain = None;
    let mut extended = None;
    if let Some(header) = disposition {
        let mut quoted = false;
        let mut escaped = false;
        let parts = header.split(|character| {
            if escaped {
                escaped = false;
            } else if quoted && character == '\\' {
                escaped = true;
            } else if character == '"' {
                quoted = !quoted;
            } else if !quoted && character == ';' {
                return true;
            }
            false
        });
        for (key, value) in parts.skip(1).filter_map(|part| part.trim().split_once('=')) {
            let value = value.trim();
            if key.trim().eq_ignore_ascii_case("filename*") {
                let mut fields = value.splitn(3, '\'');
                if let (Some(charset), Some(_), Some(encoded)) =
                    (fields.next(), fields.next(), fields.next())
                {
                    let decoded = percent_encoding::percent_decode_str(encoded);
                    extended = if charset.eq_ignore_ascii_case("UTF-8") {
                        decoded.decode_utf8().ok().map(|value| value.into_owned())
                    } else if charset.eq_ignore_ascii_case("ISO-8859-1") {
                        Some(decoded.map(char::from).collect())
                    } else {
                        None
                    };
                }
            } else if key.trim().eq_ignore_ascii_case("filename") {
                plain = Some(value.trim_matches('"').to_owned());
            }
        }
    }
    extended
        .filter(|name| safe_filename(name))
        .or_else(|| plain.filter(|name| safe_filename(name)))
        .or_else(|| {
            let segment = url.path_segments()?.next_back()?;
            let name = percent_encoding::percent_decode_str(segment)
                .decode_utf8()
                .ok()?;
            safe_filename(&name).then(|| name.into_owned())
        })
        .unwrap_or_else(|| "download".into())
}

fn parse_request_headers(input: &str) -> Result<reqwest::header::HeaderMap, String> {
    use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
    let mut headers = HeaderMap::new();
    for (index, line) in input.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let (name, value) = line
            .split_once(':')
            .ok_or_else(|| format!("Header {} must contain ':'", index + 1))?;
        let name = HeaderName::from_bytes(name.trim().as_bytes())
            .map_err(|_| format!("Invalid header name on line {}", index + 1))?;
        if matches!(
            name.as_str(),
            "host" | "range" | "if-range" | "content-length" | "transfer-encoding" | "connection"
        ) {
            return Err(format!("Header {} is controlled by Shelter", name));
        }
        let mut value = HeaderValue::from_str(value.trim())
            .map_err(|_| format!("Invalid header value on line {}", index + 1))?;
        value.set_sensitive(true);
        headers.append(name, value);
    }
    Ok(headers)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::AtomicU64;
    use std::sync::{Condvar, Mutex};
    use std::time::Instant;

    fn download(
        url: &url::Url,
        directory: PathBuf,
        headers: &reqwest::header::HeaderMap,
        sender: &mpsc::Sender<Update>,
        cancelled: &AtomicBool,
        paused: &(Mutex<bool>, Condvar),
    ) -> Result<PathBuf, Box<dyn std::error::Error>> {
        let mut job = direct::Job::new(url, directory.clone(), !headers.is_empty(), false);
        let store = directory.join("records");
        job.save(&store)?;
        direct::download(
            &mut job,
            &store,
            headers,
            false,
            &direct::Controls {
                cancelled,
                paused,
                updates: sender,
                yield_when_paused: false,
                traffic: None,
                torrent: None,
                proxy: None,
            },
        )
    }

    fn partial(directory: &std::path::Path) -> Option<PathBuf> {
        std::fs::read_dir(directory)
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .find(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "part")
            })
    }

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    fn fixture_directory() -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "shelter-test-{}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        path
    }

    fn serve(
        responses: Vec<(&'static str, &'static [u8])>,
    ) -> (url::Url, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let worker = std::thread::spawn(move || {
            for (expected, response) in responses {
                let deadline = Instant::now() + Duration::from_secs(5);
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(error)
                            if error.kind() == std::io::ErrorKind::WouldBlock
                                && Instant::now() < deadline =>
                        {
                            std::thread::sleep(Duration::from_millis(5))
                        }
                        Err(error) => panic!("Fixture did not receive {expected}: {error}"),
                    }
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut reader = std::io::BufReader::new(&mut stream);
                let mut request = String::new();
                use std::io::BufRead;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                        break;
                    }
                    request.push_str(&line.to_ascii_lowercase());
                }
                assert!(request.contains(expected), "{request}");
                stream.write_all(response).unwrap();
            }
        });
        (
            url::Url::parse(&format!("http://{address}/file.txt")).unwrap(),
            worker,
        )
    }

    #[test]
    fn restores_a_checkpoint_and_discards_uncommitted_bytes() {
        let (url, server) = serve(vec![
            ("get /file.txt", b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nETag: \"same\"\r\nConnection: close\r\n\r\nhello"),
            ("range: bytes=5-9", b"HTTP/1.1 206 Partial Content\r\nContent-Length: 5\r\nContent-Range: bytes 5-9/10\r\nETag: \"changed\"\r\nConnection: close\r\n\r\nother"),
            ("range: bytes=5-9", b"HTTP/1.1 206 Partial Content\r\nContent-Length: 5\r\nContent-Range: bytes 5-9/10\r\nETag: \"same\"\r\nConnection: close\r\n\r\nworld"),
        ]);
        let directory = fixture_directory();
        let store = directory.join("records");
        let mut job = direct::Job::new(&url, directory.clone(), false, false);
        job.save(&store).unwrap();
        let (updates, _) = mpsc::channel();
        let controls = direct::Controls {
            cancelled: &AtomicBool::new(false),
            paused: &(Mutex::new(false), Condvar::new()),
            updates: &updates,
            yield_when_paused: false,
            traffic: None,
            torrent: None,
            proxy: None,
        };
        assert!(direct::download(&mut job, &store, &Default::default(), false, &controls).is_err());
        drop(job);
        std::fs::OpenOptions::new()
            .append(true)
            .open(partial(&directory).unwrap())
            .unwrap()
            .write_all(b"uncommitted")
            .unwrap();
        let mut job = direct::Job::load_all(&store)
            .unwrap()
            .pop()
            .unwrap()
            .unwrap();
        let path =
            direct::download(&mut job, &store, &Default::default(), false, &controls).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"helloworld");
        // A close after publication but before updating history returns the same file.
        let mut job = direct::Job::load_all(&store)
            .unwrap()
            .pop()
            .unwrap()
            .unwrap();
        assert_eq!(
            direct::download(&mut job, &store, &Default::default(), false, &controls).unwrap(),
            path
        );
        server.join().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn keeps_both_files_after_a_destination_conflict() {
        const FULL: &[u8] =
            b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello";
        let (url, server) = serve(vec![("get /file.txt", FULL), ("get /file.txt", FULL)]);
        let directory = fixture_directory();
        std::fs::write(directory.join("file.txt"), b"original").unwrap();
        std::fs::write(directory.join("file (1).txt"), b"first").unwrap();
        let store = directory.join("records");
        let mut job = direct::Job::new(&url, directory.clone(), false, false);
        job.save(&store).unwrap();
        let (updates, _) = mpsc::channel();
        let controls = direct::Controls {
            cancelled: &AtomicBool::new(false),
            paused: &(Mutex::new(false), Condvar::new()),
            updates: &updates,
            yield_when_paused: false,
            traffic: None,
            torrent: None,
            proxy: None,
        };
        assert!(
            direct::download(&mut job, &store, &Default::default(), false, &controls)
                .unwrap_err()
                .is::<direct::Conflict>()
        );
        let path =
            direct::download(&mut job, &store, &Default::default(), true, &controls).unwrap();
        assert_eq!(path, directory.join("file (2).txt"));
        assert_eq!(std::fs::read(path).unwrap(), b"hello");
        assert_eq!(
            std::fs::read(directory.join("file.txt")).unwrap(),
            b"original"
        );
        assert_eq!(
            std::fs::read(directory.join("file (1).txt")).unwrap(),
            b"first"
        );
        server.join().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn downloads_two_validated_ranges_concurrently() {
        const SIZE: usize = 4 * 1024 * 1024;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let worker = std::thread::spawn(move || {
            use std::io::BufRead;
            let accept = || {
                let deadline = Instant::now() + Duration::from_secs(5);
                loop {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            stream.set_nonblocking(false).unwrap();
                            stream
                                .set_read_timeout(Some(Duration::from_secs(3)))
                                .unwrap();
                            stream
                                .set_write_timeout(Some(Duration::from_secs(3)))
                                .unwrap();
                            break stream;
                        }
                        Err(error)
                            if error.kind() == std::io::ErrorKind::WouldBlock
                                && Instant::now() < deadline =>
                        {
                            std::thread::sleep(Duration::from_millis(5))
                        }
                        Err(error) => panic!("Expected concurrent range request: {error}"),
                    }
                }
            };
            let request = |stream: &mut std::net::TcpStream| {
                let mut reader = std::io::BufReader::new(stream);
                let mut lines = String::new();
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                        break;
                    }
                    lines.push_str(&line.to_ascii_lowercase());
                }
                lines
            };
            let mut initial = accept();
            assert!(!request(&mut initial).contains("range:"));
            write!(initial, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nETag: \"test\"\r\n\r\n", SIZE * 2).unwrap();
            let mut first = accept();
            let mut second = accept();
            let mut starts = Vec::new();
            for stream in [&mut first, &mut second] {
                let request = request(stream);
                assert!(request.contains("if-range: \"test\""));
                let start = if request.contains(&format!("range: bytes=0-{}", SIZE - 1)) {
                    0
                } else {
                    assert!(request.contains(&format!("range: bytes={SIZE}-{}", SIZE * 2 - 1)));
                    SIZE
                };
                starts.push(start);
                write!(stream, "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{}/{}\r\nContent-Length: {SIZE}\r\nETag: \"test\"\r\nConnection: close\r\n\r\n", start + SIZE - 1, SIZE * 2).unwrap();
                stream
                    .write_all(&vec![if start == 0 { b'a' } else { b'b' }; SIZE])
                    .unwrap();
            }
            starts.sort_unstable();
            assert_eq!(starts, [0, SIZE]);
        });
        let url = url::Url::parse(&format!("http://{address}/file.txt")).unwrap();
        let directory = fixture_directory();
        let store = directory.join("records");
        let mut job = direct::Job::new(&url, directory.clone(), false, true);
        job.save(&store).unwrap();
        let (updates, _) = mpsc::channel();
        let meter = traffic::Meter::new(0);
        let controls = direct::Controls {
            cancelled: &AtomicBool::new(false),
            paused: &(Mutex::new(false), Condvar::new()),
            updates: &updates,
            yield_when_paused: false,
            traffic: Some(&meter),
            torrent: None,
            proxy: None,
        };
        let result = direct::download(&mut job, &store, &Default::default(), false, &controls);
        worker.join().unwrap();
        let bytes = std::fs::read(result.unwrap()).unwrap();
        assert_eq!(bytes.len(), SIZE * 2);
        assert_eq!(meter.received(), (SIZE * 2) as u64);
        assert!(bytes[..SIZE].iter().all(|byte| *byte == b'a'));
        assert!(bytes[SIZE..].iter().all(|byte| *byte == b'b'));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn pause_closes_the_connection_and_resume_requests_only_missing_bytes() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (send_byte, paused_by_user) = mpsc::channel();
        let (closed, connection_closed) = mpsc::channel();
        let server = std::thread::spawn(move || {
            use std::io::BufRead;
            let read_request = |stream: &mut std::net::TcpStream| {
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut reader = std::io::BufReader::new(stream);
                let mut request = String::new();
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                        break;
                    }
                    request.push_str(&line.to_ascii_lowercase());
                }
                request
            };
            let (mut initial, _) = listener.accept().unwrap();
            assert!(!read_request(&mut initial).contains("range:"));
            initial.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nETag: \"same\"\r\nConnection: close\r\n\r\nhello").unwrap();
            paused_by_user.recv_timeout(Duration::from_secs(3)).unwrap();
            // Allow an in-flight read to wake up. The byte must not be committed.
            let _ = initial.write_all(b"!");
            match initial.read(&mut [0]) {
                Ok(0) => {}
                Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => {}
                other => panic!("The initial connection should close while paused: {other:?}"),
            }
            closed.send(()).unwrap();
            let (mut resumed, _) = listener.accept().unwrap();
            let request = read_request(&mut resumed);
            assert!(request.contains("range: bytes=5-9"), "{request}");
            assert!(request.contains("if-range: \"same\""), "{request}");
            resumed.write_all(b"HTTP/1.1 206 Partial Content\r\nContent-Length: 5\r\nContent-Range: bytes 5-9/10\r\nETag: \"same\"\r\nConnection: close\r\n\r\nworld").unwrap();
        });
        let directory = fixture_directory();
        let target = directory.clone();
        let (sender, events) = mpsc::channel();
        let paused = Arc::new((Mutex::new(false), Condvar::new()));
        let worker_paused = paused.clone();
        let (finish, finished) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let url = url::Url::parse(&format!("http://{address}/file.txt")).unwrap();
            let result = download(
                &url,
                target,
                &Default::default(),
                &sender,
                &AtomicBool::new(false),
                &worker_paused,
            );
            finish
                .send(result.map_err(|error| error.to_string()))
                .unwrap();
        });
        loop {
            if let Update::Progress(bytes, total) =
                events.recv_timeout(Duration::from_secs(3)).unwrap()
            {
                assert_eq!((bytes, total), (5, Some(10)));
                *paused.0.lock().unwrap() = true;
                send_byte.send(()).unwrap();
                break;
            }
        }
        connection_closed
            .recv_timeout(Duration::from_secs(3))
            .unwrap();
        {
            let mut paused_state = paused.0.lock().unwrap();
            *paused_state = false;
            paused.1.notify_one();
        }
        let path = finished
            .recv_timeout(Duration::from_secs(3))
            .unwrap()
            .unwrap();
        assert_eq!(std::fs::read(path).unwrap(), b"helloworld");
        worker.join().unwrap();
        server.join().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn estimates_remaining_time_when_progress_is_known() {
        assert_eq!(estimate_remaining(25, 100, 10.0), Some(30));
        assert_eq!(estimate_remaining(0, 100, 10.0), None);
        assert_eq!(estimate_remaining(100, 100, 10.0), None);
        assert_eq!(estimate_remaining(10, 100, 0.0), None);
    }

    #[test]
    fn chooses_safe_download_names() {
        let url = url::Url::parse("https://example.test/folder/hello%20world.zip").unwrap();
        assert_eq!(download_name(&url, None), "hello world.zip");
        assert_eq!(
            download_name(&url, Some("attachment; filename=\"report.pdf\"")),
            "report.pdf"
        );
        assert_eq!(
            download_name(&url, Some("attachment; filename=\"../unsafe\"")),
            "hello world.zip"
        );
        let bad = url::Url::parse("https://example.test/%2F").unwrap();
        assert_eq!(download_name(&bad, None), "download");
        let disposition =
            "attachment; filename=\"fallback; name.txt\"; filename*=UTF-8''caf%C3%A9.txt";
        assert_eq!(download_name(&url, Some(disposition)), "café.txt");
        let root = url::Url::parse("https://example.test/").unwrap();
        assert_eq!(download_name(&root, None), "download");
    }

    #[test]
    fn validates_custom_headers() {
        let parsed = parse_request_headers("Authorization: Bearer example\nX-Test: value").unwrap();
        assert_eq!(parsed.get("x-test").unwrap(), "value");
        assert!(parsed.get("authorization").unwrap().is_sensitive());
        assert!(parse_request_headers("Range: bytes=1-").is_err());
        assert!(parse_request_headers("bad header").is_err());
        assert!(parse_request_headers("Bad Name: value").is_err());
    }

    #[test]
    fn sends_headers_but_blocks_cross_origin_redirects() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 4096];
            let count = stream.read(&mut request).unwrap();
            assert!(String::from_utf8_lossy(&request[..count])
                .to_lowercase()
                .contains("x-secret: example"));
            stream.write_all(b"HTTP/1.1 302 Found\r\nLocation: http://example.invalid/file\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        });
        let url = url::Url::parse(&format!("http://{address}/file")).unwrap();
        let headers = parse_request_headers("X-Secret: example").unwrap();
        assert!(request_with_retry(&url, &headers, &AtomicBool::new(false), None, None).is_err());
        server.join().unwrap();
    }

    fn run_download(
        response: &'static [u8],
        existing: Option<&[u8]>,
    ) -> (Result<PathBuf, String>, Vec<u8>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 1024];
            let _ = stream.read(&mut request);
            stream.write_all(response).unwrap();
        });
        let directory = std::env::temp_dir().join(format!(
            "shelter-test-{}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&directory).unwrap();
        let path = directory.join("file.txt");
        if let Some(contents) = existing {
            std::fs::write(&path, contents).unwrap();
        }
        let (sender, _) = mpsc::channel();
        let url = url::Url::parse(&format!("http://{address}/file.txt")).unwrap();
        let result = download(
            &url,
            directory.clone(),
            &reqwest::header::HeaderMap::new(),
            &sender,
            &AtomicBool::new(false),
            &(Mutex::new(false), Condvar::new()),
        )
        .map_err(|error| error.to_string());
        server.join().unwrap();
        let contents = std::fs::read(&path).unwrap_or_default();
        std::fs::remove_dir_all(directory).unwrap();
        (result, contents)
    }

    #[test]
    fn downloads_complete_response() {
        let (result, contents) = run_download(
            b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello",
            None,
        );
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(contents, b"hello");
    }

    #[test]
    fn rejects_login_html_instead_of_publishing_it() {
        let html = b"<html><body>Sign in</body></html>";
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            html.len()
        );
        let mut bytes = response.into_bytes();
        bytes.extend_from_slice(html);
        let (result, contents) = run_download(Box::leak(bytes.into_boxed_slice()), None);
        assert!(result.unwrap_err().contains("HTML"));
        assert!(contents.is_empty());
    }

    #[test]
    fn rejects_truncated_response() {
        let (result, _) = run_download(
            b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\nhello",
            None,
        );
        assert!(result.is_err());
    }

    #[test]
    fn resumes_truncated_body_only_with_matching_validator_and_range() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut first, _) = listener.accept().unwrap();
            let mut request = [0; 2048];
            let _ = first.read(&mut request).unwrap();
            first.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nETag: \"version1\"\r\nConnection: close\r\n\r\nhello").unwrap();
            drop(first);
            let (mut second, _) = listener.accept().unwrap();
            let count = second.read(&mut request).unwrap();
            let text = String::from_utf8_lossy(&request[..count]).to_lowercase();
            assert!(text.contains("range: bytes=5-9"));
            assert!(text.contains("if-range: \"version1\""));
            second.write_all(b"HTTP/1.1 206 Partial Content\r\nContent-Length: 5\r\nContent-Range: bytes 5-9/10\r\nETag: \"version1\"\r\nConnection: close\r\n\r\nworld").unwrap();
        });
        let directory = std::env::temp_dir().join(format!(
            "shelter-test-{}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&directory).unwrap();
        let (sender, _) = mpsc::channel();
        let url = url::Url::parse(&format!("http://{address}/file.txt")).unwrap();
        let result = download(
            &url,
            directory.clone(),
            &reqwest::header::HeaderMap::new(),
            &sender,
            &AtomicBool::new(false),
            &(Mutex::new(false), Condvar::new()),
        );
        server.join().unwrap();
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(
            std::fs::read(directory.join("file.txt")).unwrap(),
            b"helloworld"
        );
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn refuses_resumption_when_resource_validator_changes() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            for response in [
                b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nETag: \"old\"\r\nConnection: close\r\n\r\nhello".as_slice(),
                b"HTTP/1.1 206 Partial Content\r\nContent-Length: 5\r\nContent-Range: bytes 5-9/10\r\nETag: \"new\"\r\nConnection: close\r\n\r\nworld".as_slice(),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = [0; 2048];
                let _ = stream.read(&mut request).unwrap();
                stream.write_all(response).unwrap();
            }
        });
        let directory = std::env::temp_dir().join(format!(
            "shelter-test-{}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&directory).unwrap();
        let (sender, _) = mpsc::channel();
        let url = url::Url::parse(&format!("http://{address}/file.txt")).unwrap();
        let result = download(
            &url,
            directory.clone(),
            &reqwest::header::HeaderMap::new(),
            &sender,
            &AtomicBool::new(false),
            &(Mutex::new(false), Condvar::new()),
        );
        server.join().unwrap();
        assert!(result.is_err());
        assert!(!directory.join("file.txt").exists());
        assert_eq!(
            std::fs::read(partial(&directory).unwrap()).unwrap(),
            b"hello"
        );
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn rejects_unrequested_partial_response() {
        let (result, contents) = run_download(
            b"HTTP/1.1 206 Partial Content\r\nContent-Length: 5\r\nContent-Range: bytes 5-9/10\r\nConnection: close\r\n\r\nworld",
            None,
        );
        assert!(result.is_err());
        assert!(contents.is_empty());
    }

    #[test]
    fn rejects_http_errors() {
        let (result, contents) = run_download(
            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            None,
        );
        assert!(result.is_err());
        assert!(contents.is_empty());
    }

    #[test]
    fn retries_temporary_server_errors_before_writing() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            for response in [
                b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".as_slice(),
                b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello".as_slice(),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = [0; 1024];
                let _ = stream.read(&mut request);
                stream.write_all(response).unwrap();
            }
        });
        let url = url::Url::parse(&format!("http://{address}/file.txt")).unwrap();
        let response = request_with_retry(
            &url,
            &reqwest::header::HeaderMap::new(),
            &AtomicBool::new(false),
            None,
            None,
        )
        .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::OK);
        server.join().unwrap();
    }

    #[test]
    fn does_not_overwrite_existing_file() {
        let (result, contents) = run_download(
            b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello",
            Some(b"original"),
        );
        assert!(result.is_err());
        assert_eq!(contents, b"original");
    }

    #[test]
    fn cancelling_a_paused_download_unblocks_the_worker() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 1024];
            let _ = stream.read(&mut request);
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello",
                )
                .unwrap();
        });
        let directory = std::env::temp_dir().join(format!(
            "shelter-test-{}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&directory).unwrap();
        let cancelled = Arc::new(AtomicBool::new(false));
        let paused = Arc::new((Mutex::new(true), Condvar::new()));
        let worker_cancelled = cancelled.clone();
        let worker_paused = paused.clone();
        let worker_directory = directory.clone();
        let (updates, _) = mpsc::channel();
        let (done, result) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let url = url::Url::parse(&format!("http://{address}/file.txt")).unwrap();
            let outcome = download(
                &url,
                worker_directory,
                &reqwest::header::HeaderMap::new(),
                &updates,
                &worker_cancelled,
                &worker_paused,
            );
            done.send(outcome.is_err()).unwrap();
        });
        server.join().unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while partial(&directory).is_none() && Instant::now() < deadline {
            std::thread::yield_now();
        }
        let path = partial(&directory).expect("download did not start");
        {
            let _guard = paused.0.lock().unwrap();
            cancelled.store(true, Ordering::Relaxed);
            paused.1.notify_one();
        }
        assert!(result.recv_timeout(Duration::from_secs(3)).unwrap());
        worker.join().unwrap();
        assert!(std::fs::read(&path).unwrap().is_empty());
        std::fs::remove_dir_all(directory).unwrap();
    }
}
