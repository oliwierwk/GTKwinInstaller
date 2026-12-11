BINARY  := GTKwinInstaller
RELEASE := target/release

DIST_WIN  := dist/windows
ZIP       := dist/gtkwininstaller-windows.zip
SETUP_EXE := dist/gtkwininstaller-setup.exe

# ─── Configuration ────────────────────────────────────────────────────────────
# All keys and defaults: defaults.env. Overrides: installer.env (standalone) or
#   make -C installer package-windows INSTALLER_ENV=../installer.env (submodule).
# build.rs reads the same files; the resolved values are also exported as
# GTKWIN_* so command-line overrides (make KEY=value) reach cargo too.
INSTALLER_ENV ?= installer.env
export INSTALLER_ENV
include defaults.env
-include $(INSTALLER_ENV)

CARGO_KEYS := APP_NAME APP_VERSION APP_DESCRIPTION PUBLISHER APP_ID APP_EXE \
              BUNDLED_UNINSTALLER APP_ICON_DARK ASSETS_DIR
$(foreach k,$(CARGO_KEYS),$(eval export GTKWIN_$(k) = $$($(k))))

IS_BUNDLED  := $(filter 1 true TRUE True,$(BUNDLED_UNINSTALLER))
SVG_FEATURE := $(if $(wildcard $(ASSETS_DIR)/*.svg),--features svg,)
# ─────────────────────────────────────────────────────────────────────────────

.PHONY: all package package-windows build check-rust check-ucrt64 clean update-pot

all: package

package: package-windows

# ─── Windows ──────────────────────────────────────────────────────────────────

check-rust:
	@command -v rustc >/dev/null 2>&1 \
	  || { echo "error: rustc not found — install Rust from https://rustup.rs or: pacman -S mingw-w64-ucrt-x86_64-rust"; exit 1; }
	@RUSTC_VV=$$(rustc -vV 2>/dev/null); \
	  echo "$$RUSTC_VV" | grep -q 'host:.*-gnu' \
	  || { echo "error: Rust GNU toolchain required — current host: $$(echo "$$RUSTC_VV" | grep host)"; \
	       echo "install: pacman -S mingw-w64-ucrt-x86_64-rust"; exit 1; }

check-ucrt64: check-rust
	@test -d /ucrt64 \
	  || { echo "error: /ucrt64 not found — run inside MSYS2 UCRT64 shell"; exit 1; }
	@for pkg in \
	    mingw-w64-ucrt-x86_64-gtk4 \
	    mingw-w64-ucrt-x86_64-libadwaita \
	    mingw-w64-ucrt-x86_64-librsvg \
	    mingw-w64-ucrt-x86_64-pkgconf \
	    mingw-w64-ucrt-x86_64-gcc \
	    mingw-w64-ucrt-x86_64-vulkan-loader \
	    mingw-w64-ucrt-x86_64-gettext-tools \
	    zip; do \
	  pacman -Q "$$pkg" >/dev/null 2>&1 \
	    || { echo "error: missing $$pkg — run: pacman -S $$pkg"; exit 1; }; \
	done

package-windows: | check-ucrt64
	$(if $(APP_BUILD),$(APP_BUILD))
	cargo build --release --bin $(BINARY) $(SVG_FEATURE)
	rm -rf $(DIST_WIN) && mkdir -p $(DIST_WIN)/share/glib-2.0

	# Copy installer binary (fixed name so setup.rs can find it)
	cp $(RELEASE)/$(BINARY).exe $(DIST_WIN)/installer.exe

	# Gather DLL dependencies
	ldd $(RELEASE)/$(BINARY).exe \
	  | grep -i ucrt64 \
	  | awk '{print $$3}' \
	  | xargs -I{} cp {} $(DIST_WIN)/

	# Vulkan, glib schemas, Adwaita icons
	cp /ucrt64/bin/vulkan-1.dll $(DIST_WIN)/
	cp -r /ucrt64/share/glib-2.0/schemas $(DIST_WIN)/share/glib-2.0/
	mkdir -p $(DIST_WIN)/share/icons
	cp -r /ucrt64/share/icons/Adwaita $(DIST_WIN)/share/icons/
	glib-compile-schemas $(DIST_WIN)/share/glib-2.0/schemas/

	# Installer assets (PNG/SVG only), straight from ASSETS_DIR
	mkdir -p $(DIST_WIN)/assets
	cp $(wildcard $(ASSETS_DIR)/*.png $(ASSETS_DIR)/*.svg) $(DIST_WIN)/assets/

	# gdk-pixbuf PNG + SVG loaders and their deps
	mkdir -p $(DIST_WIN)/lib/gdk-pixbuf-2.0/2.10.0/loaders
	for loader in libpixbufloader-png.dll; do \
	  cp /ucrt64/lib/gdk-pixbuf-2.0/2.10.0/loaders/$$loader \
	     $(DIST_WIN)/lib/gdk-pixbuf-2.0/2.10.0/loaders/; \
	  ldd /ucrt64/lib/gdk-pixbuf-2.0/2.10.0/loaders/$$loader \
	    | grep -i ucrt64 | awk '{print $$3}' | xargs -I{} cp -n {} $(DIST_WIN)/ 2>/dev/null || true; \
	done

	# License shown during installation (optional; empty LICENSE hides the page)
	$(if $(LICENSE),[ -f '$(LICENSE)' ] && cp '$(LICENSE)' $(DIST_WIN)/assets/license.txt || true)

	# Built-in translations; PO_DIR overrides per-language if set
	for po in po/*.po; do \
	  lang=$$(basename "$$po" .po); \
	  mkdir -p $(DIST_WIN)/share/locale/$$lang/LC_MESSAGES; \
	  msgfmt -o $(DIST_WIN)/share/locale/$$lang/LC_MESSAGES/gtkwininstaller.mo "$$po"; \
	done
	$(if $(PO_DIR),for po in $(PO_DIR)/*.po; do \
	  lang=$$(basename "$$po" .po); \
	  mkdir -p $(DIST_WIN)/share/locale/$$lang/LC_MESSAGES; \
	  msgfmt -o $(DIST_WIN)/share/locale/$$lang/LC_MESSAGES/gtkwininstaller.mo "$$po"; \
	done)

	# ── Target app payload (last: after everything the installer needs) ──────
	# Bundled: app goes in app/ subdir. The uninstaller is the setup stub (setup
	# built without a payload; sign it here if signing) plus uninstall.dat, a zip
	# of this runtime written at install time — no GTK runtime is installed.
	# Non-bundled: app merged into archive root alongside GTK runtime — one set
	# of DLLs. App files overwrite installer's on conflict (same MSYS2 build).
ifneq ($(IS_BUNDLED),)
	cp -r $(APP_DIR) $(DIST_WIN)/app
	env -u BUNDLE_ZIP cargo build --release --bin setup
	cp $(RELEASE)/setup.exe $(DIST_WIN)/uninstaller-stub.exe
else
	# List the installer's own runtime files first: the uninstaller relaunches
	# from %TEMP% with only these, not the whole merged install dir.
	cd $(DIST_WIN) && find . -type f | sed 's|^\./||' | sort > ../files.tmp \
	  && mv ../files.tmp .gtkwininstaller-files
	cp -rT $(APP_DIR) $(DIST_WIN)/
endif
	# ─────────────────────────────────────────────────────────────────────────

	# Pack portable ZIP
	rm -f $(ZIP)
	cd $(DIST_WIN) && zip -r ../../$(ZIP) .

	# Build self-extracting installer
	BUNDLE_ZIP=$(ZIP) cargo build --release --bin setup
	cp $(RELEASE)/setup.exe $(SETUP_EXE)

$(SETUP_EXE): $(ZIP)
	BUNDLE_ZIP=$(ZIP) cargo build --release --bin setup
	cp $(RELEASE)/setup.exe $(SETUP_EXE)

# ─── Shared ───────────────────────────────────────────────────────────────────

update-pot:
	xgettext --language=C --keyword=gettext --keyword=tr --from-code=UTF-8 \
	  --package-name=gtkwininstaller \
	  --package-version=$(shell grep '^version' Cargo.toml | head -1 | cut -d'"' -f2) \
	  -o po/gtkwininstaller.pot \
	  $$(cat po/POTFILES.in | grep -v '^#' | grep -v '^$$')

build:
	cargo build --release

clean:
	rm -rf dist/
