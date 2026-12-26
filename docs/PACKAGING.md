# Cross-Platform Build & Packaging Guide (Zalux Rush — GPUI)

Zalux (`zalux-r`) uses **GPUI** (`gpui-pre` + `gpui-component`) with pure Rust native GPU rendering across **Linux** (Wayland/X11 + Vulkan), **Windows** (Win32 + DirectX), and **macOS** (AppKit + Metal), sharing `crates/zalo-core`, `crates/zalo-app`, and `crates/zalo-media` with zero WebView or GTK dependencies.

## Platform Architecture Summary

| Subsystem | Linux | Windows | macOS |
| :--- | :--- | :--- | :--- |
| UI Engine | GPUI (Wayland / X11 + Vulkan) | GPUI (Win32 + DirectX, `windows_subsystem = "windows"`) | GPUI (AppKit + Metal) |
| System Tray | `ksni` (pure DBus StatusNotifierItem + 32px pixel badge) | Pure Win32 `Shell_NotifyIconW` (`windows-sys` + 32px DIB pixel badge) | App window lifecycle (`NSStatusItem` optional) |
| Autostart | `~/.config/autostart/zalux-r.desktop` | `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` | `~/Library/LaunchAgents/io.zalux.ZaluxR.plist` |
| Keyring | `sync-secret-service` (D-Bus) | `windows-native` (Credential Manager) | `apple-native` (Keychain) |
| Data Dir | `$XDG_DATA_HOME/me.zalo.lite.unofficial` | `%APPDATA%\me.zalo.lite.unofficial` | `~/Library/Application Support/me.zalo.lite.unofficial` |
| Camera Capture | `ffmpeg -f v4l2` (auto IR filter via sysfs/v4l2) | `ffmpeg -f dshow` (auto IR filter + UVC resolution scaling) | `ffmpeg -f avfoundation` |
| Screen Share | `xdg-desktop-portal` ScreenCast (PipeWire/GStreamer) + `x11grab` fallback | `ffmpeg -f gdigrab -i desktop` | `ffmpeg -f avfoundation` (`Capture screen 0`) |
| Sound Playback | `gst-play-1.0` / `pw-play` / `paplay` / `aplay` | `ffplay` (`CREATE_NO_WINDOW`) | `afplay` |
| Auto-Updater | Atomic `rename()` on `.AppImage` / portable binary | Atomic `.old` swap + `.zip` extraction (`CREATE_NO_WINDOW`) | `.app.tar.gz` bundle swap + `open -n` |

---

## Local Builds

### Linux (`.rpm`, `.deb`, `.AppImage`)

#### Fedora / RHEL (`.rpm`)
```bash
sudo dnf install -y vulkan-loader-devel wayland-devel libxkbcommon-devel \
  libxkbcommon-x11-devel libxcb-devel fontconfig-devel alsa-lib-devel opus-devel rpm-build
./scripts/package-linux.sh rpm
```
Note: `build.rs` automatically resolves `/usr/lib64/libxkbcommon-x11.so.0` into `OUT_DIR` if `libxkbcommon-x11-devel` is not installed.

#### Debian / Ubuntu (`.deb`)
```bash
sudo apt install -y libvulkan-dev libwayland-dev libxkbcommon-dev libxkbcommon-x11-dev \
  libxcb1-dev libfontconfig1-dev libasound2-dev libopus-dev pkg-config dpkg-dev
./scripts/package-linux.sh deb
```

#### Universal Linux (`.AppImage`)
```bash
./scripts/package-linux.sh appimage
```

### Windows (`x86_64-pc-windows-msvc`)
1. Install **Visual Studio Build Tools** (Desktop development with C++), **CMake** (for `opus-sys`), **Strawberry Perl** + **NASM** (for `bundled-sqlcipher-vendored-openssl`), and **Inno Setup 6** (for `Zalux-Setup-x64.exe`).
2. Install `ffmpeg` (`winget install Gyan.FFmpeg`) at runtime if using video calls / screen sharing.
3. Build (`build.rs` embeds `assets/zalux.ico` into `zalux-r.exe` automatically via `embed-resource`):
   ```powershell
   cargo build --release --bin zalux-r
   & "C:\Program Files (x86)\Inno Setup 6\ISCC.exe" "packaging\windows\zalux.iss"
   ```
   CI produces **both** `Zalux-Setup-x64.exe` (user-level install into `%LOCALAPPDATA%\Programs\Zalux` with Start Menu/Desktop shortcuts & Uninstaller — zero UAC) **and** `zalux-r-windows-x64.zip` (Portable + Auto-Updater payload).

### macOS (`aarch64-apple-darwin` / `x86_64-apple-darwin`)
1. Install Xcode Command Line Tools and `brew install opus pkg-config`.
2. Build:
   ```bash
   cargo build --release --bin zalux-r
   ```
   *(CI automatically converts `assets/zalux.png` into a Retina `Zalux.icns`, bundles `libopus.dylib` into `Zalux.app/Contents/Frameworks/`, ad-hoc signs the bundle, and produces both `Zalux-macos-<arch>.dmg` with an `/Applications` drag-and-drop shortcut and `Zalux-macos-<arch>.app.tar.gz` for in-app Auto-Updates).*

---

## GitHub Actions CI & Auto-Updater Signing

1. Generate your Ed25519 signing keypair once:
   ```bash
   python3 scripts/gen-updater-keys.py
   ```
2. Add `UPDATER_SIGNING_KEY` and `UPDATER_PUBLIC_KEY` under **GitHub → Settings → Secrets and variables → Actions**.
3. Use **Actions → Cross-Platform Release → Run workflow** on `main`. Select at least one target. Linux DEB/AppImage and Windows are selected by default.

### Choose a release path

| Trigger | Build | Result |
| --- | --- | --- |
| Manual, `mode=hotfix` on `main` | Selected platforms, release optimization with LTO disabled, binary regression tests | Artifacts or a signed draft |
| Manual, `mode=full` | Selected platforms with ThinLTO | Artifacts on any ref, signed drafts only on `main` |
| Push a new `v*` tag matching the Cargo version | All five jobs with ThinLTO | Published release |

Leave `draft_release_tag` empty to test packages and populate the cache without creating a release. For example, to build only the Apple Silicon hotfix on your fork:

```sh
gh workflow run release.yml -R minhkhang1008/zalux-mod --ref main \
  -f mode=hotfix -f build_linux_deb_appimage=false -f build_windows=false \
  -f build_macos_arm64=true
```

To prepare a draft, update `[package].version` in the root `Cargo.toml`, lockfile and changelog on `main`. Add `-f draft_release_tag=vX.Y.Z` with the exact new Cargo version to the same command. Use an unused tag. The workflow targets the tested commit and includes `latest.json` and `SHA256SUMS.txt`. Review and publish the draft directly. If a tag event follows publication of that commit, the workflow skips the redundant build. Check existing drafts before dispatching because a read-only job may not see unpublished releases.

Versions such as `v1.5.1-rc.1` are marked as prereleases. Only selected updater packages appear in the manifest. RPM alone supports artifact builds only. Drafts missing any of the four updater targets default to prerelease so publishing a preview keeps the stable feed intact. Include Linux AppImage, Windows and both macOS architectures for a stable update.

### Reuse the build cache

Successful manual builds on `main` save Rust dependencies for the selected platform and mode. Subsequent hotfixes reuse earlier hotfix builds. Run `full` on `main` with the tag field empty to seed the cache for future full releases. Tag builds read these caches without writing tag-specific copies. No additional builds run on ordinary pushes to `main`.

The first build for each platform and mode may be slow. Changes to the toolchain or dependencies and GitHub cache eviction can require a rebuild. Compare the Rust cache restore logs and build durations on successive runs with the same inputs.
