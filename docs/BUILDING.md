# Building & Packaging from Source

**SP500 Native** is built with **Rust** and **Tauri 2** using a zero-bundler HTML/CSS/ES-module frontend — **no Node.js or frontend build toolchain is required**.

See also [`desktop/README.md`](../desktop/README.md) for desktop app architecture, mock-mode development flags, and UI details.

---

## Prerequisites

- **Rust (stable)** via [rustup](https://rustup.rs/)
- **macOS:** Xcode Command Line Tools (`xcode-select --install`). Targets macOS 11.0 (Big Sur) and newer on both Apple Silicon (`aarch64-apple-darwin`) and Intel 64-bit (`x86_64-apple-darwin`).
- **Windows:** Visual Studio C++ Build Tools (MSVC) and WebView2 Runtime (pre-installed on Windows 11 and modern Windows 10). Optional `tauri-cli` (`cargo install tauri-cli --version "^2"`) for building the NSIS Setup Wizard.

---

## macOS (Apple Silicon & Intel 64-bit, macOS 11+ Big Sur & Newer)

### Run Tests
```bash
# Core unit, controller, and protocol tests
cargo test --manifest-path desktop/src-tauri/Cargo.toml -p sp500-core --lib --test controller --test protocol

# Desktop bridge and imaging tests
cargo test --manifest-path desktop/src-tauri/Cargo.toml
```

### Build & Package `.app`, `.dmg`, and `.tar.gz`
```bash
# Native host architecture (arm64 or x64)
./scripts/build-macos.sh

# Specific architecture (cross-compile between arm64 and x86_64)
rustup target add x86_64-apple-darwin
./scripts/build-macos.sh --target x86_64-apple-darwin
./scripts/build-macos.sh --target aarch64-apple-darwin

# Universal fat binary (arm64 + x86_64 merged with lipo)
./scripts/build-macos.sh --universal
```

Outputs in `dist/`:
- App bundle: `dist/SP500 Native.app` (ad-hoc signed; pass `--sign-identity "Developer ID Application: ..."` for Developer ID signing)
- Disk image: `dist/SP500-Native-v<version>-macos-<arch>.dmg`
- Portable archive: `dist/SP500-Native-v<version>-macos-<arch>.tar.gz` (includes `sp500-probe` CLI)
- Checksums: `dist/SHA256SUMS-macos-<arch>.txt`

---

## Windows 10 / 11 (x64)

### Run Tests
```powershell
# Core unit, controller, and protocol tests
cargo test --features "usb export" --lib --test controller --test protocol

# Desktop bridge and imaging tests
cd desktop\src-tauri
cargo test
```

### Build Release Binaries & Setup Wizard
You can use the helper script `scripts\build-windows.ps1`, or run the steps manually:

```powershell
# 1. Generate Windows WinUSB driver catalog (drivers\windows\sp500_winusb.cat)
.\scripts\build-winusb-cat.ps1

# 2. Build sp500-probe CLI
cargo build --release --features "usb export" --bin sp500-probe

# 3. Build desktop app
cd desktop\src-tauri
cargo build --release

# 4. Optional: build the NSIS Setup Wizard (auto-installs SP500 WinUSB driver)
cargo tauri build
```

Release outputs:
- Windows Setup Wizard: `desktop\src-tauri\target\release\bundle\nsis\SP500 Native_<version>_x64-setup.exe`
- Desktop binary: `desktop\src-tauri\target\release\sp500-desktop.exe` (+ `WebView2Loader.dll` + `drivers\windows\`)
- CLI tool: `target\release\sp500-probe.exe`

---

## CI / Release Workflow

A reference GitHub Actions workflow template for building Windows and macOS release artifacts is available in [`docs/github-release-workflow.yml`](github-release-workflow.yml).
