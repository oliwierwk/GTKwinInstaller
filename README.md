# GTKwinInstaller

A Windows installer skeleton in Rust with GTK4 / libadwaita. Builds a self-extracting
`setup.exe` that runs an install wizard, writes the registry uninstall entry, and
leaves an `uninstaller.exe` in the install directory.

## Install modes

| Mode | Use when | Installed | Uninstaller |
|------|----------|-----------|-------------|
| **Non-bundled** (default) | App is a GTK app built with the same MSYS2 runtime | App merged with the GTK runtime (one set of DLLs) | `installer.exe` |
| **Bundled** (`BUNDLED_UNINSTALLER=1`) | App has no GTK runtime | App only | setup stub + `uninstall.dat` (compressed GTK runtime, ~23 MB) |

Either way, the uninstaller is installed as `uninstaller.exe`.

## Build

Requires MSYS2 UCRT64. `make check-ucrt64` installs missing packages.

**Standalone:** put your app's files in `app/`, set your keys in `installer.env`
(see Configuration), run `make package-windows`.
Output: `dist/gtkwininstaller-setup.exe` and `dist/gtkwininstaller-windows.zip`.

**As a submodule** (no files inside the submodule are edited):

```bash
git submodule add https://github.com/oliwierwk/GTKwinInstaller installer
echo 'APP_NAME=My App' > installer.env   # add any other keys
make -C installer package-windows INSTALLER_ENV=../installer.env
```

## Configuration

All configuration lives in one place: `installer.env`, plain `KEY=value` lines.
Every key and its default is listed and documented in
[`defaults.env`](defaults.env); `installer.env` only needs the keys you change.
Both the Makefile and `build.rs` read these files, so `make` and plain `cargo build`
see the same values. Relative paths are relative to the installer repo root.

| Key | Default | Description |
|-----|---------|-------------|
| `APP_NAME` | `MyApp` | Name shown in the wizard and registry |
| `APP_DESCRIPTION` | _(built-in text)_ | Welcome-page subtitle; translatable via `PO_DIR` |
| `PUBLISHER` | `GTKwinInstaller` | Registry publisher |
| `APP_ID` | `com.gtkwininstaller.GTKwinInstaller` | Reverse-DNS application ID |
| `APP_EXE` | `MyApp.cmd` | App executable in the install dir, used for shortcuts and launch-after-install. Empty disables both. |
| `BUNDLED_UNINSTALLER` | `0` | `1` selects bundled mode |
| `APP_ICON_DARK` | `1` | Embed the dark icon variant (`app-icon-dark.svg/png`) as the `.exe` icon |
| `APP_DIR` | `app` | App payload directory |
| `ASSETS_DIR` | `assets` | Images: `app-icon`, `install-success`, `install-error` (SVG or PNG) |
| `LICENSE` | `app/LICENSE` | License shown during install. Empty hides the page. |
| `PO_DIR` | — | Extra `.po` files; override or add languages |
| `APP_BUILD` | — | Shell command run before staging, e.g. `cargo build --release` |

## Translations

Built-in translations are in `po/`. `make update-pot` regenerates the template.
Put `<lang>.po` files in your `PO_DIR` to override a built-in language or add a
new one. To translate `APP_DESCRIPTION`, add its text as a `msgid`.
