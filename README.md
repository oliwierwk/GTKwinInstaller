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
| `APP_VERSION` | `1.0.0` | App version; decides update / reinstall / downgrade (semver, pre-release suffixes allowed) |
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

## Updates

When `setup.exe` finds an existing install, it offers Uninstall and one of:

- **Update**: this installer's version is newer (or the installed version is unknown)
- **Reinstall**: same version
- **Downgrade**: older version, after a confirmation

Updating replaces the files in the existing install folder and keeps the user's
shortcuts. Versions compare like semver: `1.3.0-beta.2` < `1.3.0-rc.1` < `1.3.0`.
The installed uninstaller only offers Uninstall.

## Silent and non-interactive modes

`setup.exe /silent` installs without any window: to the default location
(`%LOCALAPPDATA%\<APP_NAME>`) with both shortcuts, or, if the app is already installed,
updates it in place (also to an older version). If the same version is already
installed, it does nothing and exits with 0; add `/reinstall` to reinstall it anyway
(`setup.exe /silent /reinstall`), for example to repair a damaged install.

`uninstaller.exe /silent` uninstalls without any window. This command is also registered
as `QuietUninstallString`, which tools such as winget use. The uninstaller's own files
are still in use while it runs, so they and the install folder are removed right after
it exits.

`/noninteractive` does the same as `/silent`, but in the normal window: it skips the
wizard pages, installs with the defaults (or updates, downgrades, or uninstalls as the
uninstaller) with the progress bar showing, and stops on the final page. `/reinstall`
works with it too. Problems such as the app running show the usual dialog.

To also skip the final page, add `/close` (close the window) or `/launch` (start the app,
then close). They apply only on success; errors stay on screen. If the same version is
already installed, they close right away, and `/launch` starts the installed app.

`/force` stops the processes that keep the installed files in use (usually the app
itself) instead of refusing to update or uninstall. Explorer, critical system processes
and services are never stopped. It works with `/silent`, `/noninteractive` and normal
runs; each stopped process is printed to stdout.

With `/silent`, errors are written to stderr; the exit code says what happened:

| Code | Meaning |
|------|---------|
| 0 | Installed, updated or uninstalled; or the same version was already installed |
| 1 | Failed (see stderr) |
| 2 | Uninstall: the app is not installed |
| 3 | The app is running (with `/force`: still in use after stopping what could be stopped) |
| 4 | Install: the default install folder is not empty |

## Translations

Built-in translations are in `po/`. `make update-pot` regenerates the template.
Put `<lang>.po` files in your `PO_DIR` to override a built-in language or add a
new one. To translate `APP_DESCRIPTION`, add its text as a `msgid`.
