# Shelter for Linux (early prototype)

Shelter downloads HTTP and HTTPS URLs to a folder you choose. The Add Download
dialog accepts optional request headers and can use two connections for large
files on servers that provide byte ranges and a strong ETag. Public MediaFire
file and view links resolve to the download, and public folder links open a
file picker that includes entries from subfolders.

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

On Fedora, install Rust, Cargo, pkgconf, GTK 4 and libadwaita development
packages, then run `cargo run` from this directory. GTK 4 and libadwaita 1.4
or newer are required. This prototype has not yet been validated on Linux.
