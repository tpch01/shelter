# Torrent runtime

Shelter uses `aria2-next` from [QZGao/aria2-next](https://github.com/QZGao/aria2-next).
The retained patches refresh progress when a corrupt piece is rejected and add
the `bt-enable-uploads` option for controlling uploads during a transfer.

## Build on Linux

Build the patched `aria2-next` runtime natively on Linux for Shelter. The upstream
superbuild requires CMake 3.25 or newer, Ninja, Make, Perl, Git, and a C/C++
toolchain. Run these commands from the Shelter repository root.

```sh
shelter_root="$PWD"
runtime_work="$(mktemp -d)"
git clone https://github.com/QZGao/aria2-next.git "$runtime_work/source"
cd "$runtime_work/source"
git checkout c8cfa3b6afcecd8e417ae82077045a1e69f53eeb
git apply "$shelter_root/linux/torrent-runtime/patches/hash-failure-progress.patch" \
    "$shelter_root/linux/torrent-runtime/patches/disable-torrent-uploads.patch"
cmake -S . -B build/runtime -G Ninja -DCMAKE_BUILD_TYPE=Release -DBUILD_TESTING=ON
cmake --build build/runtime
ctest --test-dir build/runtime --output-on-failure
python3 "$shelter_root/linux/torrent-runtime/tests/test-torrent-hash-recovery.py" build/runtime/aria2-next
python3 "$shelter_root/linux/torrent-runtime/tests/test-torrent-upload-policy.py" build/runtime/aria2-next
build/runtime/aria2-next --help=#all | grep -F -- --bt-enable-uploads
install -Dm755 build/runtime/aria2-next "$HOME/.local/bin/aria2-next"
```

Run Shelter with the installation directory in its PATH. The runtime
is built for the architecture of the machine executing these commands.
