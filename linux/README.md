# Shelter for Linux (early prototype)

This is a separate Rust, GTK 4 and libadwaita prototype. It currently downloads
HTTP(S) URLs to a folder chosen by the user and displays progress. It does
stores completed and cancelled download history, but does not yet restore active
downloads after restart or support torrents, media downloads or packaging.
It does not overwrite existing files. Failed downloads can leave partial files.

On Fedora, install Rust, Cargo, pkgconf, GTK 4 and libadwaita development
packages, then run `cargo run` from this directory. GTK 4 and libadwaita 1.4
or newer are required. This prototype has not yet been validated on Linux.
