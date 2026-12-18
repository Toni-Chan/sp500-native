fn main() {
    #[cfg(target_os = "windows")]
    ensure_windows_winusb_catalog();

    tauri_build::build();
}

#[cfg(target_os = "windows")]
fn ensure_windows_winusb_catalog() {
    use std::path::Path;
    use std::process::Command;

    let driver_dir = Path::new("../../drivers/windows");
    let inf_path = driver_dir.join("sp500_winusb.inf");
    let cdf_path = driver_dir.join("sp500_winusb.cdf");
    let cat_path = driver_dir.join("sp500_winusb.cat");
    let script_path = Path::new("../../scripts/build-winusb-cat.ps1");

    println!("cargo:rerun-if-changed={}", inf_path.display());
    println!("cargo:rerun-if-changed={}", cdf_path.display());
    println!("cargo:rerun-if-changed={}", script_path.display());

    let needs_gen = match (
        std::fs::metadata(&inf_path).and_then(|m| m.modified()),
        std::fs::metadata(&cat_path).and_then(|m| m.modified()),
    ) {
        (Ok(inf_t), Ok(cat_t)) => inf_t > cat_t,
        _ => true,
    };

    if needs_gen && script_path.exists() {
        let status = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
            ])
            .arg(script_path)
            .status();
        match status {
            Ok(s) if s.success() => {}
            Ok(s) => println!(
                "cargo:warning=scripts/build-winusb-cat.ps1 exited with {s}; run it manually with Windows SDK installed before packaging the NSIS installer"
            ),
            Err(e) => println!(
                "cargo:warning=could not invoke powershell.exe for sp500_winusb.cat generation: {e}"
            ),
        }
    }
}
