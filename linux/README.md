# Shelter for Linux (early prototype)

Shelter downloads HTTP and HTTPS URLs to a folder you choose. The Add Download
dialog accepts optional request headers and can use two connections for large
files on servers that provide byte ranges and a strong ETag. Public MediaFire
file and view links resolve to the download, and public folder links open a
file picker that includes entries from subfolders.

**Descargar video o audio…** in the sidebar menu uses `yt-dlp` to look up a
single item's title and formats before adding it to the queue. You can keep the
best available video, choose a specific resolution or audio stream, or extract
audio as MP3. Install `yt-dlp` and `ffmpeg` in the application’s PATH. FFmpeg
merges separate video and audio streams and converts audio when requested.
Shelter resumes media fragments when the source and yt-dlp support it.
Media files are published from a private staging directory using the same
destination conflict handling as direct downloads.

**Añadir torrent o magnet…** previews the contents of a local `.torrent`,
a torrent URL, or a magnet. Choose files, sequential mode, and which trackers
to use before queuing. The active torrent's row menu shows trackers and can
reannounce. The desktop entry advertises torrent files and magnet links.
Shelter runs one torrent at a time alongside HTTP and media downloads. Pause
and cancel preserve private engine state for a later retry. After completion,
Shelter publishes the selected files without overwriting existing files.

Torrent downloads use the patched `aria2-next` engine documented in
`Vendor/TorrentRuntime/README.md`. Install a build for the host platform
in Shelter’s PATH. The macOS binaries already in the repository can be used
for local development. Linux installations require a separate Linux build.

Pause closes the current stream when the worker can stop reading and frees
a slot in the queue. When Shelter reopens, waiting jobs without custom headers
can start automatically. Previously active downloads appear paused. Use
**Resume** to continue from the last saved bytes when the server returns a
matching range and validator. Shelter can start over if it cannot use that
range. Re-enter custom headers when prompted after a restart.

Download preferences control the active download limit, whether new jobs start
automatically, and whether completed entries are kept. Select several rows and
use the actions menu to pause, resume, cancel, retry or remove them. **Pause All**
and **Resume All** apply across the queue. **Clear Completed** and **Clear Failed**
remove records while keeping their files.

Shelter keeps incomplete transfers in hidden partial files in the selected
folder. **Keep Both** gives the new file a numbered name if the destination
already exists. **Move Selected Files to Trash…** requires confirmation and
only handles files Shelter can identify. **Download again** uses the original
source in new history records and creates a separate transfer.

The header has transfer rates, Add, Pause/Resume, Clear Completed, and traffic
profiles. Download speed reflects data received
by Shelter. Direct file downloads do not send file payloads, so upload is zero.
Balanced caps aggregate downloads at 25 MiB/s and Quiet at 5 MiB/s. Unlimited
removes the cap, and Custom accepts a limit in KiB/s.

The table shows the name, status, transfer progress, source, speed, and creation
date when space permits. The compact table keeps the name, status, progress, and
row menu. The other fields are available in the download details.

The sidebar stays visible at every window size. Use the magnifying glass in
its header to show or hide the search field, or press Esc to close it. The
other header button opens the menu with download actions and preferences.
Use the sidebar to switch between download states.
Select a download to open its details on the right. Copy the original link
or edit tags from the panel. Activity shows the creation, first recorded start,
and completion times when available. In narrow windows, details temporarily use
the whole download area. Select several downloads and use **Detalles de la selección**
in the menu to inspect them as a group. Right-click a row or press
**Shift+F10** for its actions. In the download actions menu, **Edit Selected
Tags** adds or removes tags in a batch. **Gestionar etiquetas** renames or removes
tags throughout the list.

Use **Ctrl/Cmd+N** to add a download, **Ctrl/Cmd+F** for search, and
**Alt+Enter** for details on the current selection.

Install Rust, Cargo, pkgconf, GTK 4, libadwaita 1.4 or newer, and the GLib
development tools (including `glib-compile-resources`). Run
`cargo run --locked` from this directory. On Linux, `make install` installs
the binary, desktop entry and selected icon. Set `PREFIX` and `DESTDIR` to
choose the installation layout. The GNOME desktop flow still needs validation
on Fedora.
