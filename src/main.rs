#![cfg_attr(windows, windows_subsystem = "windows")]

#[path = "../config.rs"]
mod config;

fn main() {
    #[cfg(windows)]
    windows::run();
}

#[cfg(windows)]
mod windows {
    use super::config::{APP_DESCRIPTION, APP_EXE, APP_ID, APP_NAME, APP_VERSION, BUNDLED_UNINSTALLER, LICENSE_PATH, PUBLISHER, compare_versions, reg_key};
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};
    use winreg::enums::*;
    use winreg::RegKey;
    use gtk4::prelude::*;
    use gtk4::{
        ApplicationWindow, Box as GtkBox, Button, CheckButton, Entry, FileDialog,
        HeaderBar, Image, Label, Orientation, ProgressBar, ScrolledWindow, Separator, Stack,
        StackTransitionType, AlertDialog, TextView, WrapMode, gio, glib,
    };
    use libadwaita as adw;
    use gettextrs::gettext;


    const CREATE_NO_WINDOW: u32 = 0x08000000;

    fn init_gettext(exe_dir: &Path) {
        use gettextrs::{bind_textdomain_codeset, bindtextdomain, setlocale, textdomain, LocaleCategory};
        setlocale(LocaleCategory::LcAll, "");
        let _ = bindtextdomain("gtkwininstaller", exe_dir.join("share/locale"));
        let _ = bind_textdomain_codeset("gtkwininstaller", "UTF-8");
        let _ = textdomain("gtkwininstaller");
    }

    /// The uninstaller always runs from %TEMP% as uninstaller.exe: copied there by
    /// run() (non-bundled) or extracted and renamed by setup.exe (bundled).
    fn is_uninstaller() -> bool {
        std::env::current_exe()
            .ok()
            .and_then(|p| p.file_name().map(|n| n == std::ffi::OsStr::new("uninstaller.exe")))
            .unwrap_or(false)
    }

    fn setup_env(exe_dir: &Path) {
        unsafe {
            std::env::set_var(
                "GDK_PIXBUF_MODULEDIR",
                exe_dir.join("lib/gdk-pixbuf-2.0/2.10.0/loaders"),
            );
        }
    }

    fn default_install_path() -> PathBuf {
        dirs::data_local_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(APP_NAME)
    }

    /// Progress of the running install (bytes copied or packed into uninstall.dat)
    /// or uninstall (files deleted), read by the UI for the progress bar.
    static PROGRESS_DONE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    static PROGRESS_TOTAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    fn copy_file(from: &Path, to: &Path) -> std::io::Result<()> {
        let n = std::fs::copy(from, to)?;
        PROGRESS_DONE.fetch_add(n, std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }

    /// Total size of the files under `dir`: what an install copies or packs.
    fn dir_size(dir: &Path) -> u64 {
        let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
        entries.flatten().map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => dir_size(&e.path()),
            _ => e.metadata().map(|m| m.len()).unwrap_or(0),
        }).sum()
    }

    fn copy_dir(src: &Path, dst: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(dst)?;
        for entry in std::fs::read_dir(src)? {
            let entry = entry?;
            let dst_path = dst.join(entry.file_name());
            if entry.file_type()?.is_dir() {
                copy_dir(&entry.path(), &dst_path)?;
            } else {
                copy_file(&entry.path(), &dst_path)?;
            }
        }
        Ok(())
    }

    /// Setup stub (setup.exe built without a payload) shipped in bundled archives.
    const UNINSTALL_STUB: &str = "uninstaller-stub.exe";

    /// Zip `src` (the extracted installer) without app/ and the stub: what the
    /// uninstaller stub extracts to %TEMP% to run the GTK uninstall wizard.
    fn write_uninstall_payload(src: &Path, out: &Path) -> std::io::Result<()> {
        use zip::write::SimpleFileOptions;
        fn add(
            zip: &mut zip::ZipWriter<std::io::BufWriter<std::fs::File>>,
            opts: SimpleFileOptions,
            root: &Path,
            dir: &Path,
        ) -> std::io::Result<()> {
            for entry in std::fs::read_dir(dir)? {
                let path = entry?.path();
                let rel = path.strip_prefix(root).map_err(std::io::Error::other)?;
                if dir == root && (rel == Path::new("app") || rel == Path::new(UNINSTALL_STUB)) {
                    continue;
                }
                if path.is_dir() {
                    add(zip, opts, root, &path)?;
                } else {
                    let name = rel.to_string_lossy().replace('\\', "/");
                    zip.start_file(name, opts).map_err(std::io::Error::other)?;
                    let n = std::io::copy(&mut std::fs::File::open(&path)?, zip)?;
                    PROGRESS_DONE.fetch_add(n, std::sync::atomic::Ordering::Relaxed);
                }
            }
            Ok(())
        }
        let file = std::io::BufWriter::new(std::fs::File::create(out)?);
        let mut zip = zip::ZipWriter::new(file);
        let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        add(&mut zip, opts, src, src)?;
        zip.finish().map_err(std::io::Error::other)?;
        Ok(())
    }

fn create_shortcut(target: &Path, lnk: &Path) {
        let t = target.to_string_lossy().replace('\'', "''");
        let l = lnk.to_string_lossy().replace('\'', "''");
        let script = format!(
            "$s=(New-Object -ComObject WScript.Shell).CreateShortcut('{l}');$s.TargetPath='{t}';$s.Save()"
        );
        let _ = std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    }

    fn desktop_shortcut() -> Option<PathBuf> {
        dirs::desktop_dir().map(|d| d.join(format!("{APP_NAME}.lnk")))
    }

    fn startmenu_shortcut() -> Option<PathBuf> {
        dirs::data_dir().map(|d| d.join(format!("Microsoft\\Windows\\Start Menu\\Programs\\{APP_NAME}.lnk")))
    }

    /// Version recorded by the existing install; None for installs made before
    /// versions were recorded.
    fn installed_version() -> Option<String> {
        let key = RegKey::predef(HKEY_CURRENT_USER).open_subkey(reg_key()).ok()?;
        key.get_value::<String, _>("DisplayVersion").ok().filter(|v| !v.trim().is_empty())
    }

    fn existing_install() -> Option<PathBuf> {
        let key = RegKey::predef(HKEY_CURRENT_USER).open_subkey(reg_key()).ok()?;
        let loc: String = key.get_value("InstallLocation").ok()?;
        Some(PathBuf::from(loc))
    }

    fn write_registry(dest: &Path) {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        if let Ok((key, _)) = hkcu.create_subkey(reg_key()) {
            let _ = key.set_value("DisplayName", &APP_NAME);
            let _ = key.set_value("Publisher", &PUBLISHER);
            let _ = key.set_value("DisplayVersion", &APP_VERSION);
            let _ = key.set_value("InstallLocation", &dest.to_string_lossy().as_ref());
            let uninstall_exe = dest.join("uninstaller.exe");
            let _ = key.set_value("DisplayIcon",     &uninstall_exe.to_string_lossy().as_ref());
            let _ = key.set_value("UninstallString", &uninstall_exe.to_string_lossy().as_ref());
            let quiet = format!("\"{}\" /silent", uninstall_exe.to_string_lossy());
            let _ = key.set_value("QuietUninstallString", &quiet);
            let _ = key.set_value("NoModify", &1u32);
            let _ = key.set_value("NoRepair", &1u32);
        }
    }

    fn tracked_paths(install_dir: &Path) -> Vec<PathBuf> {
        let mut paths = Vec::new();
        fn scan_dir(dir: &Path, out: &mut Vec<PathBuf>) {
            let Ok(entries) = std::fs::read_dir(dir) else { return };
            for e in entries.flatten() {
                let p = e.path();
                if p.is_dir() { scan_dir(&p, out); }
                else { out.push(p); }
            }
        }
        if install_dir.exists() { scan_dir(install_dir, &mut paths); }

        for p in [desktop_shortcut(), startmenu_shortcut()].into_iter().flatten() {
            if p.exists() { paths.push(p); }
        }
        paths
    }

    /// Set by the bundled uninstaller stub for a silent uninstall: its process id.
    /// The stub runs from the install dir and waits for us, so it holds
    /// uninstaller.exe; it is not "the app running", and we delete after it exits.
    const WAIT_PID_ENV: &str = "GTKWININSTALLER_WAIT_PID";

    /// This process, plus the waiting stub if any.
    fn own_pids() -> Vec<u32> {
        let parent = std::env::var(WAIT_PID_ENV).ok().and_then(|v| v.parse().ok());
        std::iter::once(std::process::id()).chain(parent).collect()
    }

    /// `paths` from tracked_paths(): the uninstaller reuses the same scan for progress.
    fn locked_by_other_process(paths: &[PathBuf]) -> bool {
        !processes_holding(paths).is_empty()
    }

    /// Processes (other than ours, see own_pids) that Restart Manager reports as
    /// using any of `paths`. Empty if the query fails.
    fn processes_holding(paths: &[PathBuf]) -> Vec<windows::Win32::System::RestartManager::RM_PROCESS_INFO> {
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::System::RestartManager::*;
        use windows::core::{PCWSTR, PWSTR};

        let all_files: Vec<Vec<u16>> = paths
            .iter()
            .map(|p| {
                let mut w: Vec<u16> = p.as_os_str().encode_wide().collect();
                w.push(0);
                w
            })
            .collect();
        if all_files.is_empty() { return Vec::new(); }

        let own_pids = own_pids();

        (|| -> windows::core::Result<Vec<RM_PROCESS_INFO>> {
            let mut session = 0u32;
            let mut key = [0u16; 33];
            unsafe { RmStartSession(&mut session, Some(0), PWSTR(key.as_mut_ptr())).ok()? };

            struct RmSession(u32);
            impl Drop for RmSession {
                fn drop(&mut self) { unsafe { let _ = RmEndSession(self.0); } }
            }
            let _guard = RmSession(session);

            let ptrs: Vec<PCWSTR> = all_files.iter().map(|f| PCWSTR(f.as_ptr())).collect();
            unsafe { RmRegisterResources(session, Some(&ptrs), None, None).ok()? };

            let mut needed = 0u32;
            let mut actual = 0u32;
            let mut reboot = 0u32;
            let _ = unsafe { RmGetList(session, &mut needed, &mut actual, None, &mut reboot) };
            if needed == 0 { return Ok(Vec::new()); }

            let mut infos = vec![RM_PROCESS_INFO::default(); needed as usize];
            actual = needed;
            unsafe { RmGetList(session, &mut needed, &mut actual, Some(infos.as_mut_ptr()), &mut reboot).ok()? };

            infos.truncate(actual as usize);
            infos.retain(|p| !own_pids.contains(&p.Process.dwProcessId));
            Ok(infos)
        })().unwrap_or_default()
    }

    /// /force: terminate the processes using `paths`, except Explorer, critical
    /// system processes and services (stopping those would break the session), and
    /// wait briefly for each to exit so its files are released.
    fn stop_processes_holding(paths: &[PathBuf]) {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::RestartManager::{RmCritical, RmExplorer, RmService};
        use windows::Win32::System::Threading::{
            OpenProcess, TerminateProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
        };
        for info in processes_holding(paths) {
            if [RmExplorer, RmCritical, RmService].contains(&info.ApplicationType) { continue; }
            let pid = info.Process.dwProcessId;
            let name = &info.strAppName;
            let name = String::from_utf16_lossy(&name[..name.iter().position(|&c| c == 0).unwrap_or(name.len())]);
            println!("Stopping {name} (process {pid})...");
            unsafe {
                let Ok(handle) = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, false, pid) else { continue };
                if TerminateProcess(handle, 1).is_ok() {
                    let _ = WaitForSingleObject(handle, 5000);
                }
                let _ = CloseHandle(handle);
            }
        }
    }

    /// Whether the installed app (or anything else) still uses `paths`. With /force,
    /// stops those processes first and checks again.
    fn app_still_running(paths: &[PathBuf]) -> bool {
        if !locked_by_other_process(paths) { return false; }
        if !has_flag("/force") { return true; }
        stop_processes_holding(paths);
        locked_by_other_process(paths)
    }

    /// List of the installer's own runtime files (relative paths), written by the
    /// Makefile before the app is merged in (non-bundled mode only).
    const RUNTIME_LIST: &str = ".gtkwininstaller-files";

    /// Copy what the uninstaller needs to run from %TEMP%: the files in RUNTIME_LIST
    /// plus this exe, instead of the whole install dir with the app in it. Installs
    /// made before the list existed fall back to copying everything.
    fn copy_uninstaller_runtime(install_dir: &Path, self_exe: &Path, tmp: &Path) -> std::io::Result<()> {
        use std::path::Component;
        let Ok(list) = std::fs::read_to_string(install_dir.join(RUNTIME_LIST)) else {
            return copy_dir(install_dir, tmp);
        };
        for rel in list.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let rel = Path::new(rel);
            // installer.exe is installed as uninstaller.exe (= self_exe, copied below).
            if rel == Path::new("installer.exe") { continue; }
            if !rel.components().all(|c| matches!(c, Component::Normal(_))) { continue; }
            let from = install_dir.join(rel);
            if !from.is_file() { continue; }
            let to = tmp.join(rel);
            if let Some(parent) = to.parent() { std::fs::create_dir_all(parent)?; }
            std::fs::copy(&from, &to)?;
        }
        std::fs::create_dir_all(tmp)?;
        std::fs::copy(self_exe, tmp.join(self_exe.file_name().unwrap_or_default()))?;
        Ok(())
    }

    fn temp_installer_dir() -> PathBuf {
        std::env::temp_dir().join(APP_NAME)
    }

    /// When running from the %TEMP% copy (setup.exe extraction or the uninstaller's
    /// relaunch), delete that copy once this process exits — on any exit, not only
    /// after uninstalling. Only ever targets temp_installer_dir(); paths are compared
    /// canonicalized because %TEMP% may be reported as an 8.3 short path.
    fn schedule_temp_cleanup() {
        let Ok(exe) = std::env::current_exe() else { return };
        let Some(dir) = exe.parent() else { return };
        let (Ok(a), Ok(b)) = (std::fs::canonicalize(dir), std::fs::canonicalize(temp_installer_dir())) else { return };
        if a != b { return; }
        delete_after_exit(&[std::process::id()], dir);
    }

    /// Delete `dir` once all `pids` have exited, from a hidden PowerShell: for files
    /// that the exiting processes themselves keep in use.
    fn delete_after_exit(pids: &[u32], dir: &Path) {
        let ids = pids.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
        let t = dir.to_string_lossy().replace('\'', "''");
        let script = format!(
            "Wait-Process -Id {ids} -ErrorAction SilentlyContinue; \
             Remove-Item -Recurse -Force '{t}'"
        );
        let _ = std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }

    /// Silent uninstall, run in place (non-bundled: from the install dir; bundled:
    /// from %TEMP% while the stub waits in the install dir). Files this process or
    /// the stub keep in use (the uninstaller, its loaded DLLs) can't be deleted yet;
    /// they and the folder are removed right after both exit.
    fn run_silent_uninstall() -> i32 {
        let Some(dir) = existing_install() else {
            eprintln!("{APP_NAME} is not installed.");
            return 2;
        };
        let files = tracked_paths(&dir);
        if app_still_running(&files) {
            eprintln!("{APP_NAME} is running. Close it and try again.");
            return 3;
        }
        match do_uninstall(&dir, &files) {
            Ok(()) => 0,
            // No other process holds these files (checked above): the rest is ours.
            Err(_) if dir.exists() => {
                delete_after_exit(&own_pids(), &dir);
                0
            }
            Err(e) => {
                eprintln!("{e}");
                1
            }
        }
    }

    fn show_native_error(msg: &str) {
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
        use windows::core::PCWSTR;
        let title: Vec<u16> = OsStr::new(APP_NAME).encode_wide().chain(std::iter::once(0)).collect();
        let text: Vec<u16> = OsStr::new(msg).encode_wide().chain(std::iter::once(0)).collect();
        unsafe { let _ = MessageBoxW(None, PCWSTR(text.as_ptr()), PCWSTR(title.as_ptr()), MB_OK | MB_ICONERROR); }
    }

    /// `files` is tracked_paths(install_dir), deleted one by one for progress. Files
    /// that fail (e.g. read-only) are skipped here; the final remove_dir_all removes
    /// them and the empty folders, and reports any real error.
    fn do_uninstall(install_dir: &Path, files: &[PathBuf]) -> std::io::Result<()> {
        for p in [desktop_shortcut(), startmenu_shortcut()].into_iter().flatten() {
            let _ = std::fs::remove_file(p);
        }
        let _ = RegKey::predef(HKEY_CURRENT_USER).delete_subkey_all(reg_key());
        let _ = std::env::set_current_dir(std::env::temp_dir());
        for file in files {
            let _ = std::fs::remove_file(file);
            PROGRESS_DONE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        std::fs::remove_dir_all(install_dir)
    }

    /// Written into every install dir; marks a folder as this app's install so a
    /// failed or interrupted install can be retried into the same non-empty folder.
    const INSTALL_MARKER: &str = ".gtkwininstaller";

    enum DestCheck { Ok, NotAbsolute, NotEmpty }

    /// Uninstall removes the whole install dir, so only install into a folder that
    /// is missing, empty, or a previous install of this app.
    fn check_dest(dest: &Path) -> DestCheck {
        if !dest.is_absolute() { return DestCheck::NotAbsolute; }
        let Ok(mut entries) = std::fs::read_dir(dest) else { return DestCheck::Ok };
        if entries.next().is_none() { return DestCheck::Ok; }
        let ours = std::fs::read_to_string(dest.join(INSTALL_MARKER))
            .is_ok_and(|id| id.trim() == APP_ID);
        if ours { DestCheck::Ok } else { DestCheck::NotEmpty }
    }

    fn do_install(src: &Path, dest: &Path, desktop: bool, startmenu: bool) -> std::io::Result<()> {
        // Bundled mode: the uninstaller is the signed setup stub plus uninstall.dat,
        // a zip of this installer's runtime (everything here except app/ and the stub).
        let stub = src.join(UNINSTALL_STUB);
        if BUNDLED_UNINSTALLER && !stub.exists() {
            return Err(std::io::Error::other(format!("{UNINSTALL_STUB} is missing from the installer package.")));
        }
        PROGRESS_DONE.store(0, std::sync::atomic::Ordering::Relaxed);
        PROGRESS_TOTAL.store(dir_size(src).max(1), std::sync::atomic::Ordering::Relaxed);
        // Marker first, so a partial install still counts as ours on retry.
        std::fs::create_dir_all(dest)?;
        std::fs::write(dest.join(INSTALL_MARKER), APP_ID)?;
        if BUNDLED_UNINSTALLER {
            copy_dir(&src.join("app"), dest)?;
            copy_file(&stub, &dest.join("uninstaller.exe"))?;
            write_uninstall_payload(src, &dest.join("uninstall.dat"))?;
        } else {
            // Non-bundled: the Makefile merges the app payload into the archive root
            // alongside the installer's GTK runtime (cp -rT), so there is only one set
            // of DLLs. Copy everything flat; installer.exe becomes uninstaller.exe.
            for entry in std::fs::read_dir(src)? {
                let entry = entry?;
                let fname = entry.file_name();
                let dst = dest.join(&fname);
                if entry.file_type()?.is_dir() {
                    copy_dir(&entry.path(), &dst)?;
                } else {
                    if fname == std::ffi::OsStr::new("installer.exe") { continue; }
                    copy_file(&entry.path(), &dst)?;
                }
            }
            copy_file(&src.join("installer.exe"), &dest.join("uninstaller.exe"))?;
        }
        write_registry(dest);
        if !APP_EXE.is_empty() {
            let exe = dest.join(APP_EXE);
            let wanted = [(desktop, desktop_shortcut()), (startmenu, startmenu_shortcut())];
            for (_, lnk) in wanted.iter().filter(|(on, _)| *on) {
                if let Some(lnk) = lnk {
                    if let Some(dir) = lnk.parent() { let _ = std::fs::create_dir_all(dir); }
                    create_shortcut(&exe, lnk);
                }
            }
        }
        Ok(())
    }

    /// Update, reinstall or downgrade in place: remove the installed files (`files`
    /// is tracked_paths(dest)) and install this version into the same folder, with
    /// the same shortcuts as before. The registry entry is rewritten by do_install.
    fn do_update(src: &Path, dest: &Path, files: &[PathBuf]) -> std::io::Result<()> {
        let had = |lnk: Option<PathBuf>| lnk.is_some_and(|p| p.exists());
        let (desktop, startmenu) = (had(desktop_shortcut()), had(startmenu_shortcut()));
        for file in files {
            let _ = std::fs::remove_file(file);
        }
        if dest.exists() {
            std::fs::remove_dir_all(dest)?;
        }
        do_install(src, dest, desktop, startmenu)
    }

    /// The packaged license, if any (shown on the license page).
    fn license_text(src: &Path) -> Option<String> {
        std::fs::read_to_string(src.join(LICENSE_PATH)).ok().filter(|s| !s.is_empty())
    }

    /// /silent and /noninteractive skip the license page: print the license to
    /// stdout instead, so a log records what was accepted.
    fn print_license(src: &Path) {
        if let Some(text) = license_text(src) {
            println!("Accepting license...");
            println!("{}", text.trim_end());
        }
    }

    /// Start the installed app (APP_EXE) from `dir`, if there is one.
    fn launch_app(dir: &Path) {
        if APP_EXE.is_empty() { return; }
        let _ = std::process::Command::new(dir.join(APP_EXE)).current_dir(dir).spawn();
    }

    /// With /noninteractive, how to finish once done: Some(true) for /launch (start
    /// the app, then close), Some(false) for /close; None stops on the final page.
    fn auto_finish() -> Option<bool> {
        if !has_flag("/noninteractive") { return None; }
        if has_flag("/launch") { Some(true) } else if has_flag("/close") { Some(false) } else { None }
    }

    /// Command-line flag such as "/silent", case-insensitive.
    fn has_flag(flag: &str) -> bool {
        std::env::args().skip(1).any(|a| a.eq_ignore_ascii_case(flag))
    }

    /// `/silent`: no window. Installs to the default location with both shortcuts,
    /// or updates the existing install in place (also to an older version). The
    /// same version is left alone unless `/reinstall` is given. As the uninstaller,
    /// uninstalls. Errors go to stderr. Exit codes: 0 done (or nothing to do),
    /// 1 failed, 2 not installed, 3 app is running, 4 default location not empty.
    fn run_silent(src: &Path) -> i32 {
        if is_uninstaller() {
            return run_silent_uninstall();
        }
        let same_version = installed_version()
            .is_some_and(|v| compare_versions(APP_VERSION, &v) == std::cmp::Ordering::Equal);
        if existing_install().is_some() && same_version && !has_flag("/reinstall") {
            println!("{APP_NAME} {APP_VERSION} is already installed.");
            return 0;
        }
        let result = if let Some(dir) = existing_install() {
            let files = tracked_paths(&dir);
            if app_still_running(&files) {
                eprintln!("{APP_NAME} is running. Close it and try again.");
                return 3;
            }
            print_license(src);
            do_update(src, &dir, &files)
        } else {
            let dest = default_install_path();
            if !matches!(check_dest(&dest), DestCheck::Ok) {
                eprintln!("{} is not empty.", dest.display());
                return 4;
            }
            print_license(src);
            do_install(src, &dest, true, true)
        };
        match result {
            Ok(()) => 0,
            Err(e) => { eprintln!("{e}"); 1 }
        }
    }

    fn asset_path(assets: &std::path::Path, stem: &str, dark: bool) -> std::path::PathBuf {
        let candidates: &[&str] = if dark { &["-dark.svg", "-dark.png", ".svg", ".png"] }
                                  else     { &[".svg", ".png"] };
        candidates.iter()
            .map(|s| assets.join(format!("{stem}{s}")))
            .find(|p| p.exists())
            .unwrap_or_else(|| assets.join(format!("{stem}.svg")))
    }

    #[cfg(all(feature = "svg", has_svg_assets))]
    fn svg_to_texture(path: &std::path::Path, size: i32) -> Option<gtk4::gdk::Texture> {
        use gtk4::gdk;
        let data = std::fs::read(path).ok()?;
        let tree = resvg::usvg::Tree::from_data(&data, &resvg::usvg::Options::default()).ok()?;
        let size = size.max(1) as u32;
        let mut pixmap = resvg::tiny_skia::Pixmap::new(size, size)?;
        let ts = tree.size();
        let sx = size as f32 / ts.width();
        let sy = size as f32 / ts.height();
        resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(sx, sy), &mut pixmap.as_mut());
        let bytes = glib::Bytes::from(pixmap.data());
        Some(gdk::MemoryTexture::new(size as i32, size as i32, gdk::MemoryFormat::R8g8b8a8Premultiplied, &bytes, (size * 4) as usize).upcast())
    }

    fn set_asset_image(image: &Image, assets: &std::path::Path, stem: &str, dark: bool, scale: i32) {
        let path = asset_path(assets, stem, dark);
        // Only SVGs are rendered at the display scale; PNGs are loaded as-is.
        #[cfg(all(feature = "svg", has_svg_assets))]
        if path.extension().and_then(|e| e.to_str()) == Some("svg") {
            if let Some(tex) = svg_to_texture(&path, 96 * scale.max(1)) {
                image.set_paintable(Some(&tex));
                return;
            }
        }
        #[cfg(not(all(feature = "svg", has_svg_assets)))]
        let _ = scale;
        image.set_from_file(Some(&path));
    }

    fn load_asset_image(assets: &std::path::Path, stem: &str, dark: bool) -> Image {
        let image = Image::new();
        set_asset_image(&image, assets, stem, dark, 1);
        image
    }

    fn show_still_running(win: &ApplicationWindow) {
        AlertDialog::builder()
            .message(gettext("%s is still running").replacen("%s", APP_NAME, 1))
            .detail(gettext("Please close %s and try again.").replacen("%s", APP_NAME, 1))
            .build()
            .show(Some(win));
    }

    /// Percentage label above a progress bar; starts hidden (see show_progress).
    fn progress_area() -> (GtkBox, Label, ProgressBar) {
        let area = GtkBox::new(Orientation::Vertical, 6);
        area.set_margin_top(8);
        let label = Label::new(Some("0%"));
        let bar = ProgressBar::new();
        area.append(&label);
        area.append(&bar);
        show_progress(&area, false);
        (area, label, bar)
    }

    /// `content` with the progress area laid over its bottom edge, just above the
    /// page's buttons. As an overlay it takes no layout space, so the content stays
    /// centered on the page whether or not progress is shown.
    fn with_progress_overlay(content: &GtkBox, progress_box: &GtkBox) -> gtk4::Overlay {
        let overlay = gtk4::Overlay::new();
        overlay.set_vexpand(true);
        overlay.set_child(Some(content));
        progress_box.set_valign(gtk4::Align::End);
        overlay.add_overlay(progress_box);
        overlay
    }

    /// Reset the shared counters before starting an install or uninstall.
    fn reset_progress(label: &Label, bar: &ProgressBar, total: u64) {
        use std::sync::atomic::Ordering::Relaxed;
        PROGRESS_DONE.store(0, Relaxed);
        PROGRESS_TOTAL.store(total, Relaxed);
        bar.set_fraction(0.0);
        label.set_text("0%");
    }

    fn update_progress(label: &Label, bar: &ProgressBar) {
        use std::sync::atomic::Ordering::Relaxed;
        let total = PROGRESS_TOTAL.load(Relaxed);
        if total == 0 { return; }
        let fraction = (PROGRESS_DONE.load(Relaxed) as f64 / total as f64).min(1.0);
        bar.set_fraction(fraction);
        label.set_text(&format!("{:.0}%", fraction * 100.0));
    }

    /// Show or hide a progress area. Hidden by opacity, not visibility,
    /// so its space stays reserved and the page never shifts; also hidden from
    /// screen readers while transparent.
    fn show_progress(progress_box: &GtkBox, shown: bool) {
        progress_box.set_opacity(if shown { 1.0 } else { 0.0 });
        progress_box.update_state(&[gtk4::accessible::State::Hidden(!shown)]);
    }

    fn build_ui(app: &adw::Application) {
        let src = std::env::current_exe().unwrap().parent().unwrap().to_path_buf();
        let assets = src.join("assets");
        let style_manager = adw::StyleManager::default();

        let license_text = license_text(&src);
        let has_license = license_text.is_some();

        let existing = existing_install();
        let uninstaller = is_uninstaller();

        let title = if uninstaller {
            gettext("%s Uninstaller")
        } else {
            gettext("%s Installer")
        }
        .replacen("%s", APP_NAME, 1);
        let window = ApplicationWindow::builder()
            .application(app)
            .title(&title)
            .default_width(520)
            .default_height(400)
            .resizable(false)
            .build();

        let header = HeaderBar::new();
        window.set_titlebar(Some(&header));

        let stack = Stack::new();
        stack.set_transition_duration(250);

        // ── Welcome ──────────────────────────────────────────────────────────
        let welcome = GtkBox::new(Orientation::Vertical, 0);
        welcome.set_margin_top(30);
        welcome.set_margin_bottom(20);
        welcome.set_margin_start(30);
        welcome.set_margin_end(30);

        let wc = GtkBox::new(Orientation::Vertical, 12);
        wc.set_vexpand(true);
        wc.set_valign(gtk4::Align::Center);
        wc.set_halign(gtk4::Align::Center);

        let app_icon = load_asset_image(&assets, "app-icon", style_manager.is_dark());
        app_icon.set_pixel_size(96);
        wc.append(&app_icon);

        let title = Label::new(Some(APP_NAME));
        title.add_css_class("title-1");
        wc.append(&title);

        let subtitle_str = if APP_DESCRIPTION.is_empty() {
            gettext("A GTK-based Windows installer")
        } else {
            gettext(APP_DESCRIPTION)
        };
        let subtitle = Label::new(Some(&subtitle_str));
        subtitle.add_css_class("dim-label");
        wc.append(&subtitle);

        welcome.append(&wc);

        let wb = GtkBox::new(Orientation::Horizontal, 0);
        let next_btn = Button::builder()
            .label(gettext("Next"))
            .css_classes(["suggested-action"])
            .halign(gtk4::Align::End)
            .hexpand(true)
            .build();
        wb.append(&next_btn);
        welcome.append(&wb);

        stack.add_named(&welcome, Some("welcome"));

        // ── License ──────────────────────────────────────────────────────────
        if let Some(ref text) = license_text {
            let license_page = GtkBox::new(Orientation::Vertical, 12);
            license_page.set_margin_top(20);
            license_page.set_margin_bottom(20);
            license_page.set_margin_start(30);
            license_page.set_margin_end(30);

            let license_title = Label::builder()
                .label(gettext("License Agreement"))
                .halign(gtk4::Align::Start)
                .build();
            license_title.add_css_class("title-4");
            license_page.append(&license_title);

            let tv = TextView::builder()
                .editable(false)
                .wrap_mode(WrapMode::Word)
                .vexpand(true)
                .left_margin(8)
                .right_margin(8)
                .top_margin(8)
                .bottom_margin(8)
                .build();
            tv.buffer().set_text(text);

            let sw = ScrolledWindow::builder()
                .child(&tv)
                .vexpand(true)
                .build();
            license_page.append(&sw);

            let accept_cb = CheckButton::builder()
                .label(gettext("I have read and accept the license agreement"))
                .build();
            license_page.append(&accept_cb);

            let lb = GtkBox::new(Orientation::Horizontal, 8);
            lb.set_margin_top(4);
            let lic_prev_btn = Button::with_label(&gettext("Previous"));
            let lic_spacer = Label::new(None);
            lic_spacer.set_hexpand(true);
            let lic_next_btn = Button::builder()
                .label(gettext("Next"))
                .css_classes(["suggested-action"])
                .sensitive(false)
                .build();
            lb.append(&lic_prev_btn);
            lb.append(&lic_spacer);
            lb.append(&lic_next_btn);
            license_page.append(&lb);

            stack.add_named(&license_page, Some("license"));

            // Accept checkbox gates the Next button
            {
                let lic_next_btn = lic_next_btn.clone();
                accept_cb.connect_toggled(move |cb| {
                    lic_next_btn.set_sensitive(cb.is_active());
                });
            }
            // License Previous → welcome
            {
                let stack = stack.clone();
                lic_prev_btn.connect_clicked(move |_| {
                    stack.set_transition_type(StackTransitionType::SlideRight);
                    stack.set_visible_child_name("welcome");
                });
            }
            // License Next → options
            {
                let stack = stack.clone();
                lic_next_btn.connect_clicked(move |_| {
                    stack.set_transition_type(StackTransitionType::SlideLeft);
                    stack.set_visible_child_name("options");
                });
            }
        }

        // ── Options ──────────────────────────────────────────────────────────
        let options = GtkBox::new(Orientation::Vertical, 0);
        options.set_margin_top(20);
        options.set_margin_bottom(20);
        options.set_margin_start(30);
        options.set_margin_end(30);

        let oc = GtkBox::new(Orientation::Vertical, 12);
        oc.set_vexpand(true);
        oc.set_valign(gtk4::Align::Center);

        let path_label = Label::builder()
            .label(gettext("Install location:"))
            .halign(gtk4::Align::Start)
            .build();
        oc.append(&path_label);

        let path_row = GtkBox::new(Orientation::Horizontal, 8);
        let entry = Entry::builder()
            .text(default_install_path().to_string_lossy().as_ref())
            .hexpand(true)
            .build();
        let browse_btn = Button::with_label(&gettext("Browse..."));
        path_row.append(&entry);
        path_row.append(&browse_btn);
        oc.append(&path_row);

        oc.append(&Separator::new(Orientation::Horizontal));

        let desktop_cb = CheckButton::builder()
            .label(gettext("Create desktop shortcut"))
            .active(true)
            .build();
        let startmenu_cb = CheckButton::builder()
            .label(gettext("Create Start Menu shortcut"))
            .active(true)
            .build();
        oc.append(&desktop_cb);
        oc.append(&startmenu_cb);

        // Install progress, shown above the buttons while installing.
        let (progress_box, progress_label, progress) = progress_area();
        options.append(&with_progress_overlay(&oc, &progress_box));

        let ob = GtkBox::new(Orientation::Horizontal, 8);
        ob.set_margin_top(8);
        let prev_btn = Button::with_label(&gettext("Previous"));
        let spacer = Label::new(None);
        spacer.set_hexpand(true);
        let install_btn = Button::builder()
            .label(gettext("Install"))
            .css_classes(["suggested-action"])
            .build();
        ob.append(&prev_btn);
        ob.append(&spacer);
        ob.append(&install_btn);
        options.append(&ob);

        stack.add_named(&options, Some("options"));

        // ── Complete ─────────────────────────────────────────────────────────
        let complete = GtkBox::new(Orientation::Vertical, 0);
        complete.set_margin_top(30);
        complete.set_margin_bottom(30);
        complete.set_margin_start(30);
        complete.set_margin_end(30);

        let cc = GtkBox::new(Orientation::Vertical, 16);
        cc.set_vexpand(true);
        cc.set_valign(gtk4::Align::Center);
        cc.set_halign(gtk4::Align::Center);

        let check_icon = load_asset_image(&assets, "install-success", style_manager.is_dark());
        check_icon.set_pixel_size(96);
        cc.append(&check_icon);

        let done_label = Label::new(Some(&gettext("Installation complete!")));
        done_label.add_css_class("title-1");
        cc.append(&done_label);

        complete.append(&cc);

        // Close, plus Launch when there is an app to start: the user chooses.
        let cb = GtkBox::new(Orientation::Horizontal, 12);
        let cs1 = Label::new(None);
        cs1.set_hexpand(true);
        let close_btn = Button::builder()
            .label(gettext("Close"))
            .css_classes(["pill"])
            .width_request(120)
            .build();
        let launch_btn = (!APP_EXE.is_empty()).then(|| {
            Button::builder()
                .label(gettext("Launch"))
                .css_classes(["suggested-action", "pill"])
                .width_request(120)
                .build()
        });
        let cs2 = Label::new(None);
        cs2.set_hexpand(true);
        cb.append(&cs1);
        cb.append(&close_btn);
        if let Some(b) = &launch_btn { cb.append(b); }
        cb.append(&cs2);
        complete.append(&cb);

        stack.add_named(&complete, Some("complete"));

        // ── Failed ───────────────────────────────────────────────────────────
        let failed_page = GtkBox::new(Orientation::Vertical, 0);
        failed_page.set_margin_top(30);
        failed_page.set_margin_bottom(30);
        failed_page.set_margin_start(30);
        failed_page.set_margin_end(30);

        let efc = GtkBox::new(Orientation::Vertical, 16);
        efc.set_vexpand(true);
        efc.set_valign(gtk4::Align::Center);
        efc.set_halign(gtk4::Align::Center);

        let error_icon = load_asset_image(&assets, "install-error", style_manager.is_dark());
        error_icon.set_pixel_size(96);
        efc.append(&error_icon);

        let failed_title = Label::new(Some(&gettext("Installation failed")));
        failed_title.add_css_class("title-1");
        efc.append(&failed_title);

        let failed_detail = Label::new(None);
        failed_detail.add_css_class("dim-label");
        failed_detail.set_wrap(true);
        efc.append(&failed_detail);

        failed_page.append(&efc);

        let efb = GtkBox::new(Orientation::Horizontal, 0);
        efb.set_margin_top(8);
        let retry_btn = Button::builder()
            .label(gettext("Try again"))
            .css_classes(["suggested-action"])
            .halign(gtk4::Align::End)
            .hexpand(true)
            .build();
        efb.append(&retry_btn);
        failed_page.append(&efb);

        stack.add_named(&failed_page, Some("failed"));

        // Update images when the system theme changes.
        // Reload images at the correct scale whenever theme or monitor scale changes.
        {
            let assets = assets.clone();
            let app_icon = app_icon.clone();
            let check_icon = check_icon.clone();
            let error_icon = error_icon.clone();
            let sm = style_manager.clone();
            let reload = move |scale: i32| {
                let dark = sm.is_dark();
                set_asset_image(&app_icon,    &assets, "app-icon",        dark, scale);
                set_asset_image(&check_icon,  &assets, "install-success", dark, scale);
                set_asset_image(&error_icon,  &assets, "install-error",   dark, scale);
            };
            let reload = std::rc::Rc::new(reload);
            let window_weak = window.downgrade();

            let r = reload.clone();
            let w = window_weak.clone();
            style_manager.connect_notify_local(Some("dark"), move |_, _| {
                r(w.upgrade().map(|w| w.scale_factor()).unwrap_or(1));
            });

            let r = reload.clone();
            window.connect_realize(move |win| r(win.scale_factor()));

            let r = reload.clone();
            window.connect_notify_local(Some("scale-factor"), move |win, _| r(win.scale_factor()));
        }

        // ── Uninstall ────────────────────────────────────────────────────────
        let uninstall_page = GtkBox::new(Orientation::Vertical, 0);
        uninstall_page.set_margin_top(30);
        uninstall_page.set_margin_bottom(30);
        uninstall_page.set_margin_start(30);
        uninstall_page.set_margin_end(30);

        let uc = GtkBox::new(Orientation::Vertical, 12);
        uc.set_vexpand(true);
        uc.set_valign(gtk4::Align::Center);
        uc.set_halign(gtk4::Align::Center);

        // Update / Reinstall / Downgrade next to Uninstall, unless opened as the
        // uninstaller. Unknown installed version (older installs) counts as update.
        let installed = installed_version();
        let same_version = installed
            .as_deref()
            .is_some_and(|v| compare_versions(APP_VERSION, v) == std::cmp::Ordering::Equal);
        let has_existing = existing.is_some();
        let existing_dir = existing.clone();
        let action: Option<(String, bool)> = (!uninstaller).then(|| {
            use std::cmp::Ordering::*;
            match installed.as_deref().map(|v| compare_versions(APP_VERSION, v)) {
                None | Some(Greater) => (gettext("Update"), false),
                Some(Equal) => (gettext("Reinstall"), false),
                Some(Less) => (gettext("Downgrade"), true),
            }
        });

        // /noninteractive goes ahead by itself: state what happens instead of asking.
        let auto = has_flag("/noninteractive");
        let title = match &action {
            _ if auto => match &action {
                None => gettext("Uninstalling %s").replacen("%s", APP_NAME, 1),
                Some(_) if same_version && !has_flag("/reinstall") => {
                    gettext("%s is already installed").replacen("%s", APP_NAME, 1)
                }
                Some(_) if same_version => gettext("Reinstalling %s").replacen("%s", APP_NAME, 1),
                Some((_, true)) => gettext("Downgrading %s to version %s")
                    .replacen("%s", APP_NAME, 1)
                    .replacen("%s", APP_VERSION, 1),
                Some((_, false)) => gettext("Updating %s to version %s")
                    .replacen("%s", APP_NAME, 1)
                    .replacen("%s", APP_VERSION, 1),
            },
            None => gettext("Uninstall %s?").replacen("%s", APP_NAME, 1),
            Some(_) if same_version => gettext("%s is already installed").replacen("%s", APP_NAME, 1),
            Some((_, true)) => gettext("Downgrade %s to version %s?")
                .replacen("%s", APP_NAME, 1)
                .replacen("%s", APP_VERSION, 1),
            Some((_, false)) => gettext("Update %s to version %s?")
                .replacen("%s", APP_NAME, 1)
                .replacen("%s", APP_VERSION, 1),
        };
        let already_label = Label::new(Some(&title));
        already_label.add_css_class("title-2");
        uc.append(&already_label);

        // Install folder, followed by the installed version when known.
        let install_path_text = existing.as_deref().map(|p| {
            let path = p.to_string_lossy();
            match &installed {
                Some(v) => format!("{path} {}", gettext("(version %s)").replacen("%s", v, 1)),
                None => path.into_owned(),
            }
        });
        let install_path_label = Label::new(install_path_text.as_deref());
        install_path_label.add_css_class("dim-label");
        uc.append(&install_path_label);

        // Uninstall progress, shown above the buttons while uninstalling.
        let (uprogress_box, uprogress_label, uprogress) = progress_area();
        uninstall_page.append(&with_progress_overlay(&uc, &uprogress_box));

        let ub = GtkBox::new(Orientation::Horizontal, 12);
        ub.set_margin_top(8);
        let us1 = Label::new(None);
        us1.set_hexpand(true);
        let uninstall_btn = Button::builder()
            .label(gettext("Uninstall"))
            .css_classes(["destructive-action", "pill"])
            .width_request(120)
            .build();
        let us2 = Label::new(None);
        us2.set_hexpand(true);
        let update_btn = action.as_ref().map(|(label, _)| {
            Button::builder()
                .label(label.as_str())
                .css_classes(["suggested-action", "pill"])
                .width_request(120)
                .build()
        });
        ub.append(&us1);
        ub.append(&uninstall_btn);
        if let Some(b) = &update_btn { ub.append(b); }
        ub.append(&us2);
        uninstall_page.append(&ub);

        stack.add_named(&uninstall_page, Some("uninstall"));

        window.set_child(Some(&stack));

        if existing.is_some() {
            stack.set_visible_child_name("uninstall");
        }

        // Next: welcome → license (if present) or options
        {
            let stack = stack.clone();
            next_btn.connect_clicked(move |_| {
                stack.set_transition_type(StackTransitionType::SlideLeft);
                stack.set_visible_child_name(if has_license { "license" } else { "options" });
            });
        }

        // Previous: options → license (if present) or welcome
        {
            let stack = stack.clone();
            prev_btn.connect_clicked(move |_| {
                stack.set_transition_type(StackTransitionType::SlideRight);
                stack.set_visible_child_name(if has_license { "license" } else { "welcome" });
            });
        }

        // Browse
        {
            let entry = entry.clone();
            let window_weak = window.downgrade();
            browse_btn.connect_clicked(move |_| {
                let Some(win) = window_weak.upgrade() else { return };
                let dialog = FileDialog::builder()
                    .title(gettext("Choose install folder"))
                    .build();
                let entry = entry.clone();
                dialog.select_folder(Some(&win), None::<&gio::Cancellable>, move |result| {
                    if let Ok(file) = result {
                        if let Some(path) = file.path() {
                            entry.set_text(&path.to_string_lossy());
                        }
                    }
                });
            });
        }

        // Install
        {
            let stack = stack.clone();
            let entry = entry.clone();
            let desktop_cb = desktop_cb.clone();
            let startmenu_cb = startmenu_cb.clone();
            let prev_btn = prev_btn.clone();
            let src = src.clone();
            let window_weak = window.downgrade();
            let progress = progress.clone();
            let progress_box = progress_box.clone();
            let progress_label = progress_label.clone();
            let oc = oc.clone();
            let failed_detail = failed_detail.clone();

            install_btn.connect_clicked(move |btn| {
                let dest = PathBuf::from(entry.text().trim());

                match check_dest(&dest) {
                    DestCheck::Ok => {}
                    DestCheck::NotAbsolute => {
                        if let Some(win) = window_weak.upgrade() {
                            AlertDialog::builder()
                                .message(gettext("Choose an install folder"))
                                .detail(gettext("Enter a full folder path."))
                                .build()
                                .show(Some(&win));
                        }
                        return;
                    }
                    DestCheck::NotEmpty => {
                        if let Some(win) = window_weak.upgrade() {
                            AlertDialog::builder()
                                .message(gettext("The folder is not empty"))
                                .detail(gettext("Choose an empty or new folder."))
                                .build()
                                .show(Some(&win));
                        }
                        return;
                    }
                }

                let desktop = desktop_cb.is_active();
                let startmenu = startmenu_cb.is_active();

                btn.set_label(&gettext("Installing..."));
                btn.set_sensitive(false);
                prev_btn.set_sensitive(false);
                oc.set_sensitive(false);
                // Total is set by the install thread once it has measured src.
                reset_progress(&progress_label, &progress, 0);
                show_progress(&progress_box, true);

                let result: std::sync::Arc<std::sync::Mutex<Option<std::io::Result<()>>>> =
                    std::sync::Arc::new(std::sync::Mutex::new(None));
                let result_thread = std::sync::Arc::clone(&result);
                let src = src.clone();

                std::thread::spawn(move || {
                    *result_thread.lock().unwrap() = Some(do_install(&src, &dest, desktop, startmenu));
                });

                let stack = stack.clone();
                let btn = btn.clone();
                let prev_btn = prev_btn.clone();
                let failed_detail = failed_detail.clone();
                let progress = progress.clone();
                let progress_box = progress_box.clone();
                let progress_label = progress_label.clone();
                let oc = oc.clone();

                glib::timeout_add_local(std::time::Duration::from_millis(50), move || {
                    update_progress(&progress_label, &progress);
                    if let Some(res) = result.lock().unwrap().take() {
                        show_progress(&progress_box, false);
                        oc.set_sensitive(true);
                        match res {
                            Ok(()) => {
                                stack.set_transition_type(StackTransitionType::SlideLeft);
                                stack.set_visible_child_name("complete");
                            }
                            Err(e) => {
                                failed_detail.set_text(&e.to_string());
                                stack.set_transition_type(StackTransitionType::SlideLeft);
                                stack.set_visible_child_name("failed");
                                btn.set_label(&gettext("Install"));
                                btn.set_sensitive(true);
                                prev_btn.set_sensitive(true);
                            }
                        }
                        return glib::ControlFlow::Break;
                    }
                    glib::ControlFlow::Continue
                });
            });
        }

        // Retry: failed → options
        {
            let stack = stack.clone();
            retry_btn.connect_clicked(move |_| {
                stack.set_transition_type(StackTransitionType::SlideRight);
                stack.set_visible_child_name("options");
            });
        }

        // Update / Reinstall / Downgrade
        let mut auto_update: Option<std::rc::Rc<dyn Fn()>> = None;
        if let (Some(update_btn), Some(install_path), Some((action_label, downgrade))) =
            (update_btn.clone(), existing.clone(), action)
        {
            // Button label while running, and completion title, for this kind of
            // update (fresh installs keep "Installation complete!").
            let (busy_text, done_text) = if same_version {
                (gettext("Reinstalling..."), gettext("Reinstallation complete!"))
            } else if downgrade {
                (gettext("Downgrading..."), gettext("Downgrade complete!"))
            } else {
                (gettext("Updating..."), gettext("Update complete!"))
            };
            let start_update = {
                let stack = stack.clone();
                let failed_detail = failed_detail.clone();
                let done_label = done_label.clone();
                let entry = entry.clone();
                let src = src.clone();
                let uninstall_btn = uninstall_btn.clone();
                let update_btn = update_btn.clone();
                let (pbox, plabel, pbar) = (uprogress_box.clone(), uprogress_label.clone(), uprogress.clone());
                let window_weak = window.downgrade();
                std::rc::Rc::new(move || {
                    let files = tracked_paths(&install_path);
                    if app_still_running(&files) {
                        if let Some(win) = window_weak.upgrade() { show_still_running(&win); }
                        return;
                    }
                    update_btn.set_label(&busy_text);
                    update_btn.set_sensitive(false);
                    uninstall_btn.set_sensitive(false);
                    // "Try again" (failed page → options) and Launch use the entry's path.
                    entry.set_text(&install_path.to_string_lossy());
                    reset_progress(&plabel, &pbar, 0);
                    show_progress(&pbox, true);

                    let result: std::sync::Arc<std::sync::Mutex<Option<std::io::Result<()>>>> =
                        std::sync::Arc::new(std::sync::Mutex::new(None));
                    let result_thread = std::sync::Arc::clone(&result);
                    let (src, dest) = (src.clone(), install_path.clone());
                    std::thread::spawn(move || {
                        *result_thread.lock().unwrap() = Some(do_update(&src, &dest, &files));
                    });

                    let (stack, failed_detail) = (stack.clone(), failed_detail.clone());
                    let (pbox, plabel, pbar) = (pbox.clone(), plabel.clone(), pbar.clone());
                    let (update_btn, uninstall_btn) = (update_btn.clone(), uninstall_btn.clone());
                    let action_label = action_label.clone();
                    let (done_label, done_text) = (done_label.clone(), done_text.clone());
                    glib::timeout_add_local(std::time::Duration::from_millis(50), move || {
                        update_progress(&plabel, &pbar);
                        let Some(res) = result.lock().unwrap().take() else {
                            return glib::ControlFlow::Continue;
                        };
                        show_progress(&pbox, false);
                        update_btn.set_label(&action_label);
                        update_btn.set_sensitive(true);
                        uninstall_btn.set_sensitive(true);
                        stack.set_transition_type(StackTransitionType::SlideLeft);
                        match res {
                            Ok(()) => {
                                done_label.set_text(&done_text);
                                stack.set_visible_child_name("complete");
                            }
                            Err(e) => {
                                failed_detail.set_text(&e.to_string());
                                stack.set_visible_child_name("failed");
                            }
                        }
                        glib::ControlFlow::Break
                    });
                })
            };

            auto_update = Some(start_update.clone());

            let window_weak = window.downgrade();
            update_btn.connect_clicked(move |_| {
                if !downgrade {
                    start_update();
                    return;
                }
                let Some(win) = window_weak.upgrade() else { return };
                let start_update = start_update.clone();
                AlertDialog::builder()
                    .message(gettext("Downgrade %s?").replacen("%s", APP_NAME, 1))
                    .detail(
                        gettext("The installed version %s is newer than this installer's version %s.")
                            .replacen("%s", installed.as_deref().unwrap_or(""), 1)
                            .replacen("%s", APP_VERSION, 1),
                    )
                    .buttons(vec![gettext("Cancel"), gettext("Downgrade")])
                    .cancel_button(0)
                    .default_button(0)
                    .build()
                    .choose(Some(&win), None::<&gio::Cancellable>, move |res| {
                        if matches!(res, Ok(1)) { start_update(); }
                    });
            });
        }

        // Uninstall
        if let Some(install_path) = existing {
            let window_weak = window.downgrade();
            let update_btn = update_btn.clone();
            uninstall_btn.connect_clicked(move |btn| {
                let files = tracked_paths(&install_path);
                if app_still_running(&files) {
                    if let Some(win) = window_weak.upgrade() { show_still_running(&win); }
                    return;
                }
                btn.set_label(&gettext("Uninstalling..."));
                btn.set_sensitive(false);
                if let Some(b) = &update_btn { b.set_sensitive(false); }
                reset_progress(&uprogress_label, &uprogress, files.len().max(1) as u64);
                show_progress(&uprogress_box, true);

                let result: std::sync::Arc<std::sync::Mutex<Option<std::io::Result<()>>>> =
                    std::sync::Arc::new(std::sync::Mutex::new(None));
                let result_thread = std::sync::Arc::clone(&result);
                let path = install_path.clone();
                std::thread::spawn(move || {
                    *result_thread.lock().unwrap() = Some(do_uninstall(&path, &files));
                });

                let btn = btn.clone();
                let update_btn = update_btn.clone();
                let window_weak = window_weak.clone();
                let uprogress_box = uprogress_box.clone();
                let uprogress_label = uprogress_label.clone();
                let uprogress = uprogress.clone();
                glib::timeout_add_local(std::time::Duration::from_millis(50), move || {
                    update_progress(&uprogress_label, &uprogress);
                    let mut guard = result.lock().unwrap();
                    if let Some(res) = guard.take() {
                        drop(guard);
                        match res {
                            Ok(()) => {
                                // %TEMP% copy is removed on exit by schedule_temp_cleanup.
                                if let Some(win) = window_weak.upgrade() {
                                    // /noninteractive /close or /launch: no final dialog.
                                    if auto_finish().is_some() {
                                        win.close();
                                        return glib::ControlFlow::Break;
                                    }
                                    let win_weak = win.downgrade();
                                    AlertDialog::builder()
                                        .message(gettext("%s has been uninstalled.").replacen("%s", APP_NAME, 1))
                                        .build()
                                        .choose(Some(&win), None::<&gio::Cancellable>, move |_| {
                                            if let Some(w) = win_weak.upgrade() { w.close(); }
                                        });
                                }
                            }
                            Err(e) => {
                                show_progress(&uprogress_box, false);
                                btn.set_label(&gettext("Uninstall"));
                                btn.set_sensitive(true);
                                if let Some(b) = &update_btn { b.set_sensitive(true); }
                                if let Some(win) = window_weak.upgrade() {
                                    AlertDialog::builder()
                                        .message(gettext("Uninstallation failed"))
                                        .detail(e.to_string())
                                        .build()
                                        .show(Some(&win));
                                }
                            }
                        }
                        return glib::ControlFlow::Break;
                    }
                    glib::ControlFlow::Continue
                });
            });
        }

        // Close / Launch
        {
            let window_weak = window.downgrade();
            close_btn.connect_clicked(move |_| {
                if let Some(win) = window_weak.upgrade() { win.close(); }
            });
        }
        if let Some(launch_btn) = &launch_btn {
            let window_weak = window.downgrade();
            launch_btn.connect_clicked(move |_| {
                launch_app(&PathBuf::from(entry.text().as_str()));
                if let Some(win) = window_weak.upgrade() { win.close(); }
            });
        }

        // /noninteractive: take the defaults, as /silent would, but in the window:
        // install to the default folder with both shortcuts (license accepted), update
        // or downgrade without asking, uninstall as the uninstaller. The same version
        // is left alone unless /reinstall is given. /close or /launch also takes the
        // last step on success; failures stay on screen.
        if has_flag("/noninteractive") {
            if let Some(launch) = auto_finish() {
                let close_btn = close_btn.clone();
                let launch_btn = launch_btn.clone();
                stack.connect_visible_child_name_notify(move |stack| {
                    if stack.visible_child_name().as_deref() != Some("complete") { return; }
                    match (&launch_btn, launch) {
                        (Some(launch_btn), true) => launch_btn.emit_clicked(),
                        _ => close_btn.emit_clicked(),
                    }
                });
            }
            let stack = stack.clone();
            let install_btn = install_btn.clone();
            let uninstall_btn = uninstall_btn.clone();
            let src = src.clone();
            let window_weak = window.downgrade();
            glib::idle_add_local_once(move || {
                if uninstaller {
                    uninstall_btn.emit_clicked();
                } else if !has_existing {
                    print_license(&src);
                    stack.set_visible_child_name("options");
                    install_btn.emit_clicked();
                } else if !same_version || has_flag("/reinstall") {
                    if let Some(start_update) = auto_update {
                        print_license(&src);
                        start_update();
                    }
                } else if let Some(launch) = auto_finish() {
                    // Same version, nothing to do: still take the requested last step.
                    if launch {
                        if let Some(dir) = &existing_dir { launch_app(dir); }
                    }
                    if let Some(win) = window_weak.upgrade() { win.close(); }
                }
            });
        }

        window.present();
    }

    pub fn run() {
        let self_exe = std::env::current_exe().unwrap_or_default();
        let exe_dir = self_exe.parent().map(|p| p.to_path_buf()).unwrap_or_default();
        init_gettext(&exe_dir);

        if has_flag("/silent") {
            std::process::exit(run_silent(&exe_dir));
        }

        let in_temp = self_exe.starts_with(std::env::temp_dir());

        if !in_temp {
            if let Some(install_dir) = existing_install() {
                if self_exe.starts_with(&install_dir) {
                    let tmp = temp_installer_dir();
                    let tmp_exe = tmp.join(self_exe.file_name().unwrap_or_default());
                    if tmp.exists() {
                        if locked_by_other_process(&tracked_paths(&tmp)) {
                            let name = gettext("%s Uninstaller").replacen("%s", APP_NAME, 1);
                            show_native_error(
                                &gettext("%s is already running.").replacen("%s", &name, 1),
                            );
                            return;
                        }
                        let _ = std::fs::remove_dir_all(&tmp);
                    }
                    if copy_uninstaller_runtime(&install_dir, &self_exe, &tmp).is_ok() {
                        let _ = std::process::Command::new(&tmp_exe)
                            .args(std::env::args_os().skip(1)) // e.g. /noninteractive
                            .env("GTKWININSTALLER_INSTALL_DIR", &install_dir)
                            .creation_flags(CREATE_NO_WINDOW)
                            .spawn();
                    }
                    return;
                }
            }
        }

        setup_env(&exe_dir);
        glib::set_application_name(APP_NAME);
        let app = adw::Application::builder().application_id(APP_ID).build();
        app.connect_activate(build_ui);
        app.connect_shutdown(|_| schedule_temp_cleanup());
        // Arguments are ours (/silent), not GApplication's: don't let it parse them.
        app.run_with_args(&std::env::args().take(1).collect::<Vec<_>>());
    }
}
