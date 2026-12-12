# Attribution and third-party material

Shelter is an independent project derived from [Harbor](https://github.com/thsnkhn/harbor), created by thsnkhn and contributors. The original project is distributed under GPL version 3. Its upstream repository records the original history and contributor attribution. The exact revision of the imported source snapshot has not been established.

On 2026-12-08 an initial Linux prototype was added using Rust, GTK 4 and libadwaita. See [LICENSE](LICENSE) for the project license.

## Third-party components

Shelter invokes separate executables for optional media and torrent downloads. The `make install` target installs Shelter and its desktop files.

- yt-dlp's source uses the [Unlicense](https://github.com/yt-dlp/yt-dlp/blob/master/LICENSE). Bundled distributions can include dependencies covered by other licenses.
- FFmpeg has an [LGPL-2.1-or-later base license](https://www.ffmpeg.org/legal.html). Builds with GPL components use GPL terms. The exact license depends on the build configuration.
- The patched aria2-next runtime is licensed under GPL-2.0-or-later. Its source revision, patches, and build instructions are in the [torrent runtime documentation](linux/torrent-runtime/README.md). The engine includes third-party libraries with their own notices.

Package distributions should include the notices and license texts applicable to their exact build and provide corresponding source and build instructions where required.
