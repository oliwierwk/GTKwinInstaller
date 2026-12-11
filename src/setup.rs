#![cfg_attr(windows, windows_subsystem = "windows")]

#[path = "../config.rs"]
mod config;

fn main() {
    #[cfg(windows)]
    std::process::exit(windows::run());
}

#[cfg(windows)]
mod windows {
    use super::config::APP_NAME;
    use std::path::PathBuf;

    #[cfg(bundled)]
    static BUNDLE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/bundle.zip"));

    // po/*.po compiled in by build.rs: setup.exe ships no gettext runtime.
    include!(concat!(env!("OUT_DIR"), "/setup_translations.rs"));

    /// User's language, picked like libintl: LANGUAGE, LC_ALL, LC_MESSAGES, LANG,
    /// then the Windows UI language (e.g. "pl-PL").
    fn ui_language() -> Option<String> {
        for var in ["LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG"] {
            if let Ok(v) = std::env::var(var) {
                let first = v.split(':').next().unwrap_or("").trim();
                if !first.is_empty() { return Some(first.to_string()); }
            }
        }
        use windows::Win32::Globalization::{GetUserDefaultUILanguage, LCIDToLocaleName};
        let mut buf = [0u16; 85];
        let n = unsafe { LCIDToLocaleName(GetUserDefaultUILanguage() as u32, Some(&mut buf), 0) };
        (n > 1).then(|| String::from_utf16_lossy(&buf[..n as usize - 1]))
    }

    /// Translate `msgid` via TRANSLATIONS: exact language ("pt_BR"), then the base
    /// language ("pl" for "pl-PL" or "pl_PL.UTF-8"); falls back to `msgid`.
    fn tr(msgid: &'static str) -> &'static str {
        static TABLE: std::sync::OnceLock<Option<&'static [(&'static str, &'static str)]>> =
            std::sync::OnceLock::new();
        let table = TABLE.get_or_init(|| {
            let lang = ui_language()?;
            let lang = lang.split('.').next().unwrap_or("").replace('-', "_");
            let base = lang.split('_').next().unwrap_or("");
            TRANSLATIONS.iter()
                .find(|(l, _)| *l == lang)
                .or_else(|| TRANSLATIONS.iter().find(|(l, _)| *l == base))
                .map(|(_, entries)| *entries)
        });
        table
            .and_then(|t| t.iter().find(|(id, _)| *id == msgid))
            .map_or(msgid, |(_, s)| *s)
    }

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

    /// Returns the exit code: the installer's, or 1 if setup itself failed.
    pub fn run() -> i32 {
        // Installed as uninstaller.exe (bundled mode); see below.
        let as_uninstaller = std::env::current_exe()
            .ok()
            .and_then(|p| p.file_name().map(|n| n.eq_ignore_ascii_case("uninstaller.exe")))
            .unwrap_or(false);

        // /silent: no dialogs; errors go to stderr and the exit code.
        let silent = std::env::args().skip(1).any(|a| a.eq_ignore_ascii_case("/silent"));
        let report = |msg: &str| if silent { eprintln!("{msg}") } else { show_error(msg) };

        let tmp = tmp_dir();
        if tmp.exists() {
            if is_locked(&tmp) {
                // Same msgids as the GTK installer, so existing translations apply.
                let title = if as_uninstaller { tr("%s Uninstaller") } else { tr("%s Installer") };
                let name = title.replacen("%s", APP_NAME, 1);
                report(&tr("%s is already running.").replacen("%s", &name, 1));
                return 1;
            }
            let _ = std::fs::remove_dir_all(&tmp);
        }

        // Payload is dropped before the uninstaller starts, so uninstall.dat is not held open.
        if let Err(e) = payload().and_then(|data| extract(&data, &tmp)) {
            report(&tr("Could not unpack %s: %s").replacen("%s", APP_NAME, 1).replacen("%s", &e, 1));
            return 1;
        }

        let installer = tmp.join("installer.exe");

        // As uninstaller: run the extracted installer under the same name, so
        // is_uninstaller() works as in non-bundled mode.
        if as_uninstaller {
            let uninstaller = tmp.join("uninstaller.exe");
            let mut cmd = std::process::Command::new(&uninstaller);
            cmd.current_dir(&tmp);
            if std::fs::rename(&installer, &uninstaller).is_ok() {
                if silent {
                    // Wait, to return the result. This exe stays in use inside the
                    // install dir meanwhile; the uninstaller is told our id so it
                    // isn't taken for the app running, and removes the folder once
                    // we exit.
                    let status = cmd
                        .args(std::env::args_os().skip(1))
                        .env("GTKWININSTALLER_WAIT_PID", std::process::id().to_string())
                        .status();
                    let _ = std::fs::remove_dir_all(&tmp);
                    return status.map_or(1, |s| s.code().unwrap_or(1));
                }
                // Interactive: don't wait, so this exe is no longer in use when the
                // uninstall runs. The uninstaller deletes `tmp` itself on exit.
                if cmd.args(std::env::args_os().skip(1)).spawn().is_ok() {
                    return 0;
                }
            }
            report(&tr("Could not start the %s uninstaller.").replacen("%s", APP_NAME, 1));
            return 1;
        }

        // Arguments (e.g. /silent) are passed through; stdio is inherited, so the
        // installer's stderr reaches a redirecting caller.
        let code = std::process::Command::new(&installer)
            .current_dir(&tmp)
            .args(std::env::args_os().skip(1))
            .status()
            .map_or(1, |s| s.code().unwrap_or(1));
        let _ = std::fs::remove_dir_all(&tmp);
        code
    }
}
