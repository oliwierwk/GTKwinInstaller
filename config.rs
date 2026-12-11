#![allow(dead_code)] // items are only used inside #[cfg(windows)] blocks

// Values come from defaults.env + installer.env, resolved by build.rs.
// Do not edit here — set keys in installer.env instead.

pub const APP_NAME: &str = env!("GTKWIN_APP_NAME");
pub const APP_DESCRIPTION: &str = env!("GTKWIN_APP_DESCRIPTION");
pub const PUBLISHER: &str = env!("GTKWIN_PUBLISHER");
pub const APP_ID: &str = env!("GTKWIN_APP_ID");
pub const APP_EXE: &str = env!("GTKWIN_APP_EXE");
pub const BUNDLED_UNINSTALLER: bool = cfg!(bundled_uninstaller);

/// License file inside the installer's assets/ dir; the Makefile copies LICENSE there.
pub const LICENSE_PATH: &str = "assets/license.txt";

/// Registry uninstall key — derived from APP_NAME so renames propagate.
pub fn reg_key() -> String {
    format!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{APP_NAME}")
}
