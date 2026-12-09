<div align="center">
  <img src="linux/data/shelter-lighthouse-gnome-color.png" alt="Shelter logo" width="128" />

  <h1>Shelter</h1>
</div>

Shelter is an early-stage download manager for Linux, designed to feel at home on the GNOME desktop. It is built with Rust, GTK 4 and libadwaita, with Fedora as its first target.

## Project status

Shelter supports direct HTTP and HTTPS downloads, including public MediaFire files and folders. It keeps partial files and restores interrupted transfers so they can be resumed or retried. The current build has been tested on macOS. Fedora validation, torrents, media downloads and browser integration are still pending.

RPM, DEB and AppImage packages are planned; there are no Shelter releases available yet.

## Development

See the [Linux prototype instructions](linux/README.md). The original macOS source and its supporting files are retained in this repository as a reference. The [original Harbor README](docs/README-upstream-harbor.md) describes the upstream project, not Shelter releases.

Contributions are welcome; see [CONTRIBUTING.md](CONTRIBUTING.md).

## Origin and license

Shelter contains code and other material from [Harbor by thsnkhn and its contributors](https://github.com/thsnkhn/harbor). Shelter is a modified, independent project and is not an official Harbor release. See [NOTICE.md](NOTICE.md) for provenance and third-party licensing information.

The project is distributed under the [GNU General Public License, version 3](LICENSE). Third-party components may have their own licenses and notices.
