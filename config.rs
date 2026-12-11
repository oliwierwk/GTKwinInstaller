#![allow(dead_code)] // items are only used inside #[cfg(windows)] blocks

// Values come from defaults.env + installer.env, resolved by build.rs.
// Do not edit here — set keys in installer.env instead.

pub const APP_NAME: &str = env!("GTKWIN_APP_NAME");
pub const APP_VERSION: &str = env!("GTKWIN_APP_VERSION");
pub const APP_DESCRIPTION: &str = env!("GTKWIN_APP_DESCRIPTION");
pub const PUBLISHER: &str = env!("GTKWIN_PUBLISHER");
pub const APP_ID: &str = env!("GTKWIN_APP_ID");
pub const APP_EXE: &str = env!("GTKWIN_APP_EXE");
pub const BUNDLED_UNINSTALLER: bool = cfg!(bundled_uninstaller);

/// License file inside the installer's assets/ dir; the Makefile copies LICENSE there.
pub const LICENSE_PATH: &str = "assets/license.txt";

/// Compare versions like semver: numeric parts (missing ones count as 0), then
/// pre-release — a release is newer than its pre-releases (1.3.0-rc.1 < 1.3.0),
/// and identifiers compare numerically if both are numbers, otherwise as text,
/// with numbers lower. A leading "v" and "+build" metadata are ignored.
pub fn compare_versions(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    fn parse(v: &str) -> (Vec<u64>, Option<Vec<&str>>) {
        let v = v.trim().trim_start_matches(['v', 'V']);
        let v = v.split('+').next().unwrap_or("");
        let (core, pre) = match v.split_once('-') {
            Some((c, p)) => (c, Some(p.split('.').collect())),
            None => (v, None),
        };
        (core.split('.').map(|p| p.trim().parse().unwrap_or(0)).collect(), pre)
    }
    let (na, pa) = parse(a);
    let (nb, pb) = parse(b);
    for i in 0..na.len().max(nb.len()) {
        let o = na.get(i).unwrap_or(&0).cmp(nb.get(i).unwrap_or(&0));
        if o != Ordering::Equal { return o; }
    }
    match (pa, pb) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(pa), Some(pb)) => {
            for (x, y) in pa.iter().zip(&pb) {
                let o = match (x.parse::<u64>(), y.parse::<u64>()) {
                    (Ok(x), Ok(y)) => x.cmp(&y),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => x.cmp(y),
                };
                if o != Ordering::Equal { return o; }
            }
            pa.len().cmp(&pb.len())
        }
    }
}

/// Registry uninstall key — derived from APP_NAME so renames propagate.
pub fn reg_key() -> String {
    format!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{APP_NAME}")
}
