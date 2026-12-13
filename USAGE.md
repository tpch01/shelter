# Shelter for Linux (early prototype)

Shelter downloads HTTP and HTTPS URLs to a folder you choose. The Add Download
dialog accepts optional request headers and can use up to sixteen connections for large
files on servers that provide byte ranges and a strong ETag. Public MediaFire
file and view links resolve to the download, and public folder links open a
file picker that includes entries from subfolders.

**Video o audio…** under **Añadir descarga** uses `yt-dlp` to look up a
single item's title and formats before adding it to the queue. You can keep the
best available video, choose a specific resolution or audio stream, or extract
audio as MP3. Install `yt-dlp` and `ffmpeg` in the application’s PATH. FFmpeg
merges separate video and audio streams and converts audio when requested.
Shelter resumes media fragments when the source and yt-dlp support it.
Media files are published from a private staging directory using the same
destination conflict handling as direct downloads.
Set the default media format and the default number of HTTP connections in
**Preferencias → Descargas**.

**Preferencias → General** controls the color scheme and completion
notifications. On Linux, Shelter can start at login and request that the
session stay awake while transfers run. Set the initial download and torrent
folders and the temporary folder in **Preferencias → Descargas**. Temporary
and destination folders must share a filesystem so Shelter can publish a
completed download atomically. Existing jobs retain their staging location.

**Torrent o magnet…** under **Añadir descarga** previews the contents of a local `.torrent`,
a torrent URL, or a magnet. Choose files, sequential mode, and which trackers
to use before queuing. The active torrent's row menu shows trackers and can
reannounce. Pause the torrent to edit its trackers from the row menu.
The desktop entry advertises torrent files and magnet links.
Torrents share the same queue limit as HTTP and media downloads. When a configured
incoming port is occupied by a Shelter worker, additional torrents use distinct
ports. The configured upload limit is divided between active torrent workers. Pause
and cancel preserve private engine state for a later retry. After completion,
Shelter publishes the selected files without overwriting existing files.

Torrent downloads use a patched `aria2-next` engine. Follow the [torrent
runtime build instructions](torrent-runtime/README.md) and install the binary
in Shelter’s PATH.

Pause closes the current stream when the worker can stop reading and frees
a slot in the queue. When Shelter reopens, waiting jobs without custom headers
can start automatically. Previously active downloads appear paused. Use
**Resume** to continue from the last saved bytes when the server returns a
matching range and validator. Shelter uses a strong ETag when available, or
Last-Modified otherwise. Shelter can start over if it cannot use that
range. Re-enter custom headers when prompted after a restart.

Download preferences control the active download limit, whether new jobs start
automatically, and whether completed entries are kept. Select several rows and
use the bar below the list to pause, resume, cancel, retry or remove them.
The playback button's dropdown offers **Pausar todas** and **Reanudar todas**.
The header's completed button and **Limpiar todas las fallidas** in the
**Fallidas** view remove entries while keeping their files.

Shelter keeps incomplete transfers in hidden partial files in the selected
folder. **Keep Both** gives the new file a numbered name if the destination
already exists. **Move Selected Files to Trash…** requires confirmation and
only handles files Shelter can identify. **Download again** uses the original
source in new history records and creates a separate transfer.

The header has download and torrent upload rates, Add, Pause/Resume, Clear
Completed, and traffic profiles. Balanced sets 25 MiB/s and Quiet sets 5 MiB/s.
Unlimited removes the cap, and Custom accepts a limit in KiB/s. Shelter divides
the active cap between the HTTP budget and running external engines. yt-dlp
restarts with its saved fragments when its share changes.

Balanced caps each download at 5 MiB/s and Quiet caps it at 1 MiB/s.
Balanced caps torrent uploads at 5 MiB/s total and 1 MiB/s per torrent.
Quiet uses 512 KiB/s total and 256 KiB/s per torrent. A lower upload limit
set in Network preferences still applies.

**Preferencias → Red** sets the HTTP proxy, torrent upload policy, upload cap,
incoming port, network interface, IP blocklist, and import folder. The proxy
accepts an HTTP or SOCKS5 endpoint without credentials. SOCKS5 host names are
resolved locally for direct HTTP requests. Torrent peer traffic is configured
through the engine's BitTorrent proxy. HTTP, media extraction, a local magnet
peer, an HTTP tracker and a web seed have been tested through SOCKS5 on macOS.
The tracker and web seed hostnames were sent to the proxy; a direct HTTP request
sent an already-resolved address. HTTP and peer connections were also tested
against proxy failure. DNS traffic, UDP trackers and Linux routing still need
end-to-end verification. The blocklist accepts IPv4 and
IPv6 addresses and CIDRs, one per line. A new `.torrent` in the import folder
opens its contents for review. The upload switch defaults to on for new installations.
It enables file uploads during transfers and lets each new torrent opt into
seeding at a specific ratio.

For torrent routing through an existing VPN, enter the operating system's VPN
interface in **Preferencias → Red**, such as `wg0` or `tun0`. Shelter
binds the engine to the specified interface and stops the transfer if the
addresses change or the interface disappears. Host DNS follows the operating
system's configuration.

On Linux with NetworkManager, use **VPN para torrents…** to select, import,
connect, or disconnect a VPN profile. Import accepts WireGuard `.conf` and
OpenVPN `.ovpn` profiles supported by NetworkManager. Install `nmcli` and
the NetworkManager OpenVPN plugin if using OpenVPN. NetworkManager handles
connection credentials and permissions. Enter the corresponding tunnel
interface in **Red**. A selected profile must be active and the interface
available before Shelter starts torrent transfers or fetches remote
metadata. Changing the profile or the connection settings pauses affected
transfers. Resume them once the connection is ready.

The history, unfinished transfer records and saved request headers use
private file permissions. The history can retain source URLs
for downloading again, or omit them from new entries through **Preferencias → Red**. Unfinished jobs keep their sources for recovery. The app
suppresses raw engine diagnostics, which can contain URLs and tracker data.

The table shows the name, status, transfer progress, source, speed, and creation
date when space permits. The compact table keeps the name, status, progress, and
row menu. The other fields are available in the download details.

The sidebar stays visible at every window size. Use the magnifying glass in
its header to show or hide the search field, or press Esc to close it. The
other header button opens the main menu with preferences, keyboard shortcuts
and information about Shelter.
Use the sidebar to switch between download states. The **Etiquetas** menu in
the header filters both current and historical downloads alongside text search
and the selected state.
Select a download to open its details on the right. Copy the original link
or edit tags from the panel. Activity shows the creation, first recorded start,
and completion times when available. In narrow windows, details temporarily use
the whole download area. Select several downloads and use **Detalles de la selección**
in the selection bar's menu to inspect them as a group. Right-click a row or
press **Shift+F10** for its actions. Use **Editar etiquetas…** in the selection
bar's menu to update tags in a batch, or **Gestionar etiquetas…** in
**Preferencias → Descargas** to rename or remove a tag throughout the list.

Use **Ctrl/Cmd+N** to add a download, **Ctrl/Cmd+F** for search, and
**Alt+Enter** for details on the current selection.

## Import links and connect browsers

Use **Importar enlaces…** or **Ctrl/Cmd+Shift+N** to paste several HTTP(S)
links or magnets, or to import a UTF-8 text file. Separate links with line
breaks or whitespace. Lines beginning with `#` are skipped and duplicate
links are imported once per batch. A batch uses the folder you choose.

The Linux desktop entry opens `.torrent` files and magnets. It also handles
`shelter://add?url=...` with a percent-encoded HTTP(S) or magnet URL. These
links open an import dialog for review before queueing.

Run `make browser` to create unpacked extensions under `target/browser`.
`make install` places the same extensions under
`PREFIX/share/shelter/browser`. In Firefox, load the Firefox manifest as a
temporary add-on from **about:debugging → This Firefox**. In Chromium or
Chrome, enable **Developer mode** under **Extensions** and load the Chromium
directory unpacked. Register the connection from **Preferencias → Navegadores**
or run `shelter-browser --install firefox`, `--install chromium` or
`--install chrome` with the installed host executable. The extension adds
**Download with Shelter** to the link context menu and can send the current
tab from its toolbar button. It also hands off HTTP(S) downloads started in
the browser to Shelter, preserving the referring page when the browser
provides it. If Shelter cannot accept a download, the browser continues it.

For browser downloads, the extension passes the referring page and matching
cookies to Shelter over the browser's local native-messaging connection so
session-protected files can be fetched. Shelter stores the headers beside the
queue record with owner-only file permissions so interrupted downloads can be
resumed after restarting the app; removing the queue entry removes those
headers. They are not encrypted at rest. The extension itself does not store
them. Installing it grants access to HTTP(S) cookies so it can hand off
downloads from signed-in sites. Downloads requiring unsupported browser-only
session behavior should be kept in the browser.

When a download returns an HTML page, the row menu can open the source in
the system browser to continue signing in.

Native messaging references for [Firefox](https://developer.mozilla.org/en-US/docs/Mozilla/Add-ons/WebExtensions/Native_messaging)
and [Chromium](https://developer.chrome.com/docs/extensions/develop/concepts/native-messaging).

## Command line and agents

With Shelter open, run `shelter-cli --help` to see the available commands.
For example, `shelter-cli add URL --paused` returns an ID that you can pass
to `inspect`, `resume`, or `wait`. Responses are JSON. Use the same UUID in
`--request-id` when replaying an add with the same arguments after a timeout.
If an interrupted add returns `outcome_unknown`, inspect the list before
submitting another request; Shelter will not replay that uncertain request.
Use `--headers-file` for HTTP request headers.
Run `shelter-cli media-preview URL` to list available media format IDs. Pass an
ID with `shelter-cli add URL --kind media --format ID`; Shelter checks the
format again and adds audio when that video stream requires it.
Use `shelter-cli import-links FILE --paused` to queue a text list, or pass
`-` to read from standard input. The JSON result lists accepted items,
failed additions and invalid line numbers. Partial success returns exit
code 1. The `wait` command returns exit code 4 when the source requires
browser interaction.

The CLI connects over a Unix socket restricted to the same account as
Shelter. Install the optional Codex skill with `make install-agent`; set
`AGENT_SKILLS_DIR` to use a different skills directory.

Install Rust, Cargo, pkgconf, GTK 4, libadwaita 1.4 or newer, and the GLib
development tools (including `glib-compile-resources`). Run
`cargo run --locked` from this directory. Install `yt-dlp`, `ffmpeg` and
`ffprobe` for the optional media features. On Linux, `make install` installs
the binary, desktop entry and selected icon. Set `PREFIX` and `DESTDIR` to
choose the installation layout. The GNOME desktop flow still needs validation
on Fedora.

## Smoke test

Run `cargo build --locked` and then `python3 smoke.py` from this directory in a
desktop session. The test starts Shelter with temporary data and exercises
local downloads and CLI commands.
