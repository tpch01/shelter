# Shelter for Linux (early prototype)

Shelter downloads HTTP and HTTPS URLs to a folder you choose. The Add Download
dialog accepts optional request headers and can use two connections for large
files on servers that provide byte ranges and a strong ETag. Public MediaFire
file and view links resolve to the download, and public folder links open a
file picker that includes entries from subfolders.

Pause closes the current stream when the worker can stop reading. After
reopening Shelter, interrupted transfers appear in the list. Use **Retry** to
resume from the last saved bytes when the server returns a matching range and
validator. If that range is unavailable, Shelter can start over. Request
headers are kept out of the recovery records, so re-enter them when prompted.

Shelter keeps incomplete transfers in hidden partial files in the selected
folder. If a file with the same name exists, **Keep Both** saves the download
with a numbered name. Cancelling stops the worker and leaves any partial data
available for a retry. Finished downloads appear in the history.

On Fedora, install Rust, Cargo, pkgconf, GTK 4 and libadwaita development
packages, then run `cargo run` from this directory. GTK 4 and libadwaita 1.4
or newer are required. This prototype has not yet been validated on Linux.
