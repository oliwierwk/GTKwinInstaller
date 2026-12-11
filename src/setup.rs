#![cfg_attr(windows, windows_subsystem = "windows")]

#[path = "../config.rs"]
mod config;

fn main() {
    #[cfg(windows)]
    windows::run();
}

#[cfg(windows)]
mod windows {
    use super::config::APP_NAME;
    use std::path::PathBuf;

    #[cfg(bundled)]
    static BUNDLE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/bundle.zip"));

    fn tmp_dir() -> PathBuf {
        std::env::temp_dir().join(APP_NAME)
    }

    fn show_error(msg: &str) {
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
        use windows::core::PCWSTR;
        let title: Vec<u16> = OsStr::new(APP_NAME).encode_wide().chain(std::iter::once(0)).collect();
        let text: Vec<u16> = OsStr::new(msg).encode_wide().chain(std::iter::once(0)).collect();
        unsafe { let _ = MessageBoxW(None, PCWSTR(text.as_ptr()), PCWSTR(title.as_ptr()), MB_OK | MB_ICONERROR); }
    }

    /// The temp dir is in use while either the installer or the uninstaller runs from it.
    fn is_locked(dir: &std::path::Path) -> bool {
        ["installer.exe", "uninstaller.exe"].iter().any(|name| {
            let exe = dir.join(name);
            exe.exists() && std::fs::OpenOptions::new().write(true).open(&exe).is_err()
        })
    }

    /// The zip to extract: embedded in the full setup.exe, or — for the uninstaller
    /// stub (setup built without BUNDLE_ZIP) — uninstall.dat next to this exe.
    fn payload() -> Result<std::borrow::Cow<'static, [u8]>, String> {
        #[cfg(bundled)]
        { Ok(std::borrow::Cow::Borrowed(BUNDLE)) }
        #[cfg(not(bundled))]
        {
            let dat = std::env::current_exe()
                .map_err(|e| e.to_string())?
                .with_file_name("uninstall.dat");
            std::fs::read(&dat)
                .map(std::borrow::Cow::Owned)
                .map_err(|e| format!("Cannot read {}: {e}", dat.display()))
        }
    }

    fn extract(data: &[u8], tmp: &std::path::Path) -> Result<(), String> {
        std::fs::create_dir_all(tmp).map_err(|e| e.to_string())?;
        zip::ZipArchive::new(std::io::Cursor::new(data))
            .and_then(|mut a| a.extract(tmp))
            .map_err(|e| e.to_string())
    }

    pub fn run() {
        let tmp = tmp_dir();
        if tmp.exists() {
            if is_locked(&tmp) {
                show_error(&format!("{APP_NAME} Installer is already running."));
                return;
            }
            let _ = std::fs::remove_dir_all(&tmp);
        }

        // Payload is dropped before the uninstaller starts, so uninstall.dat is not held open.
        if let Err(e) = payload().and_then(|data| extract(&data, &tmp)) {
            show_error(&format!("Could not unpack {APP_NAME}: {e}"));
            return;
        }

        let installer = tmp.join("installer.exe");

        // Installed as uninstaller.exe (bundled mode). Run the extracted installer
        // under that same name, so is_uninstaller() works as in non-bundled mode.
        // Don't wait: staying alive would keep this exe locked inside the install
        // dir and block its removal. The uninstaller deletes `tmp` itself on exit.
        let as_uninstaller = std::env::current_exe()
            .ok()
            .and_then(|p| p.file_name().map(|n| n.eq_ignore_ascii_case("uninstaller.exe")))
            .unwrap_or(false);
        if as_uninstaller {
            let uninstaller = tmp.join("uninstaller.exe");
            let started = std::fs::rename(&installer, &uninstaller).is_ok()
                && std::process::Command::new(&uninstaller).current_dir(&tmp).spawn().is_ok();
            if !started {
                show_error(&format!("Could not start the {APP_NAME} uninstaller."));
            }
            return;
        }

        let _ = std::process::Command::new(&installer).current_dir(&tmp).status();
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
