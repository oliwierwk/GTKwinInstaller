use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::Path;

/// Parse a plain KEY=value file (the subset of Make syntax shared with the Makefile).
fn read_env_file(path: &str, into: &mut HashMap<String, String>) {
    println!("cargo:rerun-if-changed={path}");
    let Ok(text) = fs::read_to_string(path) else { return };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') { continue; }
        let Some((key, value)) = line.split_once('=') else { continue };
        let key = key.trim().trim_end_matches([':', '?']).trim();
        into.insert(key.to_string(), value.trim().to_string());
    }
}

/// Resolve configuration: defaults.env < installer.env < GTKWIN_* env vars.
/// The Makefile exports GTKWIN_* from the same files, so make and plain cargo agree.
fn load_config() -> HashMap<String, String> {
    if !Path::new("defaults.env").exists() {
        panic!("defaults.env not found");
    }
    let mut cfg = HashMap::new();
    read_env_file("defaults.env", &mut cfg);
    println!("cargo:rerun-if-env-changed=INSTALLER_ENV");
    let user = env::var("INSTALLER_ENV").unwrap_or_else(|_| "installer.env".into());
    read_env_file(&user, &mut cfg);
    for (key, value) in cfg.iter_mut() {
        let var = format!("GTKWIN_{key}");
        println!("cargo:rerun-if-env-changed={var}");
        if let Ok(v) = env::var(&var) { *value = v; }
    }
    cfg
}

/// Translated entries of a .po file (non-fuzzy, non-empty, no plurals).
fn parse_po(text: &str) -> Vec<(String, String)> {
    fn unquote(s: &str) -> String {
        let s = s.trim();
        let s = s.strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or("");
        let mut out = String::new();
        let mut chars = s.chars();
        while let Some(c) = chars.next() {
            if c != '\\' { out.push(c); continue; }
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(other) => out.push(other),
                None => {}
            }
        }
        out
    }
    let mut entries = Vec::new();
    let (mut id, mut st, mut fuzzy, mut plural) = (String::new(), String::new(), false, false);
    let mut field: Option<&str> = None;
    let mut flush = |id: &mut String, st: &mut String, fuzzy: &mut bool, plural: &mut bool| {
        if !id.is_empty() && !st.is_empty() && !*fuzzy && !*plural {
            entries.push((std::mem::take(id), std::mem::take(st)));
        }
        id.clear(); st.clear(); *fuzzy = false; *plural = false;
    };
    for line in text.lines().chain(std::iter::once("")) {
        let line = line.trim();
        if line.is_empty() {
            flush(&mut id, &mut st, &mut fuzzy, &mut plural);
            field = None;
        } else if line.starts_with("#,") {
            fuzzy |= line.contains("fuzzy");
        } else if line.starts_with('#') {
        } else if let Some(rest) = line.strip_prefix("msgid_plural ") {
            plural = true; let _ = rest; field = None;
        } else if let Some(rest) = line.strip_prefix("msgid ") {
            id = unquote(rest); field = Some("id");
        } else if let Some(rest) = line.strip_prefix("msgstr ") {
            st = unquote(rest); field = Some("str");
        } else if line.starts_with('"') {
            match field {
                Some("id") => id.push_str(&unquote(line)),
                Some("str") => st.push_str(&unquote(line)),
                _ => {}
            }
        }
    }
    entries
}

/// Compile po/*.po (overridden per language by PO_DIR/*.po, as in the Makefile)
/// into a Rust table for setup.exe, which runs before any gettext runtime exists.
fn write_setup_translations(po_dir: &str, out: &Path) {
    let mut files: std::collections::BTreeMap<String, std::path::PathBuf> = Default::default();
    for dir in ["po", po_dir] {
        if dir.is_empty() { continue; }
        println!("cargo:rerun-if-changed={dir}");
        let Ok(entries) = fs::read_dir(dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("po") { continue; }
            let lang = path.file_stem().unwrap().to_string_lossy().into_owned();
            println!("cargo:rerun-if-changed={}", path.display());
            files.insert(lang, path);
        }
    }
    let mut src = String::from("pub static TRANSLATIONS: &[(&str, &[(&str, &str)])] = &[\n");
    for (lang, path) in &files {
        let entries = parse_po(&fs::read_to_string(path).unwrap_or_default());
        src.push_str(&format!("    ({lang:?}, &[\n"));
        for (id, st) in entries {
            src.push_str(&format!("        ({id:?}, {st:?}),\n"));
        }
        src.push_str("    ]),\n");
    }
    src.push_str("];\n");
    fs::write(out.join("setup_translations.rs"), src).unwrap();
}

fn is_true(v: &str) -> bool {
    matches!(v.to_ascii_lowercase().as_str(), "1" | "true")
}

fn main() {
    let cfg = load_config();
    let get = |k: &str| cfg.get(k).cloned().unwrap_or_default();

    for key in ["APP_NAME", "APP_VERSION", "APP_DESCRIPTION", "PUBLISHER", "APP_ID", "APP_EXE"] {
        println!("cargo:rustc-env=GTKWIN_{key}={}", get(key));
    }
    println!("cargo:rustc-check-cfg=cfg(bundled_uninstaller)");
    if is_true(&get("BUNDLED_UNINSTALLER")) {
        println!("cargo:rustc-cfg=bundled_uninstaller");
    }

    write_setup_translations(&get("PO_DIR"), Path::new(&env::var("OUT_DIR").unwrap()));

    // Assets are packaged by the Makefile straight from ASSETS_DIR; here they are
    // only scanned for SVGs and watched for the embedded icon.
    let assets_dir = get("ASSETS_DIR");

    println!("cargo:rustc-check-cfg=cfg(has_svg_assets)");
    let mut has_svg = false;
    for entry in fs::read_dir(&assets_dir).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        if !matches!(ext, "png" | "svg") { continue; }
        if ext == "svg" { has_svg = true; }
        println!("cargo:rerun-if-changed={}", path.display());
    }
    if has_svg { println!("cargo:rustc-cfg=has_svg_assets"); }

    #[cfg(target_os = "windows")]
    {
        let out = env::var("OUT_DIR").unwrap();
        println!("cargo:rerun-if-env-changed=BUNDLE_ZIP");
        println!("cargo:rustc-check-cfg=cfg(bundled)");
        if let Ok(bundle_zip) = std::env::var("BUNDLE_ZIP") {
            // The path stays the same between packages; watch the contents too, or a
            // rebuilt zip (e.g. only the app changed) would not be re-embedded.
            println!("cargo:rerun-if-changed={bundle_zip}");
            println!("cargo:rustc-cfg=bundled");
            let bundle_dest = Path::new(&out).join("bundle.zip");
            let src_data = fs::read(&bundle_zip).unwrap();
            let mut src = zip::ZipArchive::new(std::io::Cursor::new(src_data)).unwrap();
            let out_file = fs::File::create(&bundle_dest).unwrap();
            let mut writer = zip::ZipWriter::new(out_file);
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated)
                .compression_level(Some(9));
            for i in 0..src.len() {
                let mut entry = src.by_index(i).unwrap();
                let name = entry.name().to_string();
                let name = name.strip_prefix("windows/").unwrap_or(&name);
                if name.is_empty() { continue; }
                if !entry.is_dir() {
                    writer.start_file(name, options).unwrap();
                    std::io::copy(&mut entry, &mut writer).unwrap();
                }
            }
            writer.finish().unwrap();
        }

        let icon_stem = if is_true(&get("APP_ICON_DARK")) { "app-icon-dark" } else { "app-icon" };

        let ico_path = Path::new(&out).join("app.ico");
        let svg_path = format!("{assets_dir}/{icon_stem}.svg");
        let png_path = format!("{assets_dir}/{icon_stem}.png");
        if Path::new(&svg_path).exists() {
            println!("cargo:rerun-if-changed={svg_path}");
            let data = fs::read(&svg_path).expect("failed to read app icon svg");
            let tree = resvg::usvg::Tree::from_data(&data, &resvg::usvg::Options::default())
                .expect("failed to parse app icon svg");
            let mut pixmap = resvg::tiny_skia::Pixmap::new(256, 256).unwrap();
            let scale_x = 256.0 / tree.size().width();
            let scale_y = 256.0 / tree.size().height();
            resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(scale_x, scale_y), &mut pixmap.as_mut());
            let rgba = image::RgbaImage::from_raw(256, 256, pixmap.take())
                .expect("failed to create image from pixmap");
            image::DynamicImage::ImageRgba8(rgba)
                .save_with_format(&ico_path, image::ImageFormat::Ico)
                .expect("failed to write ico");
        } else {
            println!("cargo:rerun-if-changed={png_path}");
            let img = image::open(&png_path).expect("assets/app-icon.svg or assets/app-icon.png required");
            img.resize(256, 256, image::imageops::FilterType::Lanczos3)
                .save_with_format(&ico_path, image::ImageFormat::Ico)
                .expect("failed to write ico");
        }

        let mut res = winresource::WindowsResource::new();
        res.set_icon(ico_path.to_str().unwrap());
        res.compile().expect("failed to compile windows resources");
    }
}
