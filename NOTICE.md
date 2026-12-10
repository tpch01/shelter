# Attribution and third-party material

Shelter is an independent project derived from [Harbor](https://github.com/thsnkhn/harbor), created by thsnkhn and contributors. The imported Harbor source and its original notices are retained in this repository. The original project is distributed under GPL version 3; see [LICENSE](LICENSE). The original Harbor README is preserved at [docs/README-upstream-harbor.md](docs/README-upstream-harbor.md).

This repository was imported without the original Git history. The upstream repository remains the source for the original history and contributor attribution. The exact upstream revision of the imported snapshot has not been established.

## Shelter changes

On 2026-12-08, an initial Linux prototype was added under `linux/` using Rust, GTK 4 and libadwaita. Project-facing documentation was updated to identify Shelter as a separate, modified project. The prototype is not a complete port of Harbor.

## Third-party components

Shelter on Linux invokes separate executables for optional media and torrent
downloads. The `make install` target installs Shelter and its desktop files.

- yt-dlp's source uses the [Unlicense](https://github.com/yt-dlp/yt-dlp/blob/master/LICENSE).
  Bundled distributions can include dependencies covered by other licenses.
- FFmpeg has an [LGPL-2.1-or-later base license](https://www.ffmpeg.org/legal.html).
  Builds with GPL components use GPL terms. The exact license depends on the
  configuration and components of the chosen build.
- The patched aria2-next executable uses GPL-2.0-or-later, as reported by
  `aria2-next --version`. Its source revision, patches and build instructions
  are in [the torrent runtime documentation](Vendor/TorrentRuntime/README.md).
  The engine also includes third-party libraries with their own notices.

The repository includes third-party code and binaries, including Harbor's media, torrent and VPN runtimes in `Vendor/`, and dependencies referenced by the Linux prototype. These components have their own copyright holders and may have their own licensing and source-distribution requirements. Existing notices must be retained; see the README files and licenses within `Vendor/` and `Tools/VPNRuntime/`.

This notice is not a complete third-party license inventory. In particular, the upstream media runtime README records that a license manifest is still needed. Before distributing binaries or packages, identify the exact bundled dependencies and their licenses, include the required notices and license texts, and provide corresponding source and build instructions where required. The Linux prototype's Rust dependencies must also be reviewed when a dependency lockfile and release build are available.
