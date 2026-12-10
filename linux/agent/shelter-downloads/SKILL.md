---
name: shelter-downloads
description: Queue and inspect downloads in a running Shelter desktop app with shelter-cli. Use when asked to add, track, pause, resume, cancel, or tag Shelter downloads, including selecting files in a torrent.
---

# Shelter downloads

Use `shelter-cli --help` for the installed commands. The CLI shares the desktop
queue and history. Replies contain `status` and either `result` or `error`.

- Use `shelter-cli list` to find a download ID, then operate on that exact ID.
- When an add may be retried, generate one UUID and reuse it with the same
  arguments in `add --request-id UUID`. A replay returns the existing ID.
- Use `torrent-preview SOURCE` to obtain file indexes before adding with
  `--files`. Pause an existing torrent before using `torrent-files ID --select`.
- Use `wait ID --timeout SECONDS` when the user needs a terminal result.
  Exit code 0 means completed, 2 means failed or cancelled, and 3 means
  timed out. An accepted add only means the transfer was queued.
- Pass user-provided HTTP headers through `--headers-file`, or use
  `--headers-file -` for stdin. Keep header values out of response text.

If Shelter is closed, report that condition. For a destination conflict,
use `retry ID --keep-both` when keeping both files matches the user's request.
