//! Windows WinUSB driver status detection and one-click elevated setup for the
//! Fujifilm Frontier SP500 (USB VID 04CB / PID 6121).
//!
//! On macOS and Linux, no USB driver installation is required (macOS uses IOKit
//! directly and Linux uses usbfs), so `probe_status()` returns `None`.

use serde::{Deserialize, Serialize};
#[cfg(target_os = "windows")]
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WindowsDriverStatusDto {
    /// `"ready"` | `"needs_driver"` | `"wrong_driver"` | `"installing"` | `"error"`
    pub state: String,
    pub device_present: bool,
    pub bound_service: Option<String>,
    pub inf_installed: bool,
    pub installer_available: bool,
    pub message: String,
    pub detail: Option<String>,
}

/// Pure classifier shared by live Windows probing and cross-platform unit tests.
pub fn classify_status(
    device_present: bool,
    bound_service: Option<String>,
    inf_installed: bool,
    installer_available: bool,
) -> WindowsDriverStatusDto {
    let svc_clean = bound_service
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let is_winusb = svc_clean
        .as_deref()
        .map(|s| s.eq_ignore_ascii_case("winusb"))
        .unwrap_or(false);

    if device_present && is_winusb {
        return WindowsDriverStatusDto {
            state: "ready".into(),
            device_present,
            bound_service: svc_clean,
            inf_installed: true,
            installer_available,
            message: "SP500 detected and WinUSB driver is ready.".into(),
            detail: None,
        };
    }

    if device_present {
        if let Some(other) = svc_clean.clone() {
            return WindowsDriverStatusDto {
                state: "wrong_driver".into(),
                device_present,
                bound_service: Some(other.clone()),
                inf_installed,
                installer_available,
                message: format!(
                    "SP500 detected, but Windows bound it to “{other}” instead of WinUSB."
                ),
                detail: Some(
                    "Click “Install SP500 USB Driver” to switch it automatically to Microsoft WinUSB (no Zadig required)."
                        .into(),
                ),
            };
        }
        return WindowsDriverStatusDto {
            state: "needs_driver".into(),
            device_present,
            bound_service: None,
            inf_installed,
            installer_available,
            message: "SP500 detected on USB, waiting for WinUSB driver setup.".into(),
            detail: Some(
                "Click “Install SP500 USB Driver” for automatic one-time Windows setup (no Zadig required)."
                    .into(),
            ),
        };
    }

    if inf_installed {
        return WindowsDriverStatusDto {
            state: "ready".into(),
            device_present: false,
            bound_service: svc_clean,
            inf_installed: true,
            installer_available,
            message: "SP500 WinUSB driver is installed — plug in and power on the scanner to connect."
                .into(),
            detail: None,
        };
    }

    WindowsDriverStatusDto {
        state: "needs_driver".into(),
        device_present: false,
        bound_service: svc_clean,
        inf_installed: false,
        installer_available,
        message: "SP500 WinUSB driver has not been installed on this Windows PC yet.".into(),
        detail: Some(
            "Click “Install SP500 USB Driver” to pre-install Microsoft WinUSB for 04CB:6121 (works even before plugging in the scanner)."
                .into(),
        ),
    }
}

/// Probe current Windows WinUSB driver state (read-only, no admin required).
/// Returns `None` on non-Windows platforms.
#[cfg(not(target_os = "windows"))]
pub fn probe_status() -> Option<WindowsDriverStatusDto> {
    None
}

#[cfg(target_os = "windows")]
pub fn probe_status() -> Option<WindowsDriverStatusDto> {
    let installer_available = find_installer_script().is_some();
    let device_present = sp500_core::usb::list()
        .map(|devs| devs.into_iter().any(|d| d.is_sp500))
        .unwrap_or(false);
    let bound_service = query_sp500_bound_service();
    let inf_installed = has_winusb_oem_inf()
        || bound_service
            .as_deref()
            .map(|s| s.eq_ignore_ascii_case("winusb"))
            .unwrap_or(false);

    Some(classify_status(
        device_present,
        bound_service,
        inf_installed,
        installer_available,
    ))
}

#[cfg(target_os = "windows")]
pub fn find_installer_script() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("driver").join("Install-SP500Driver.ps1"));
            candidates.push(dir.join("Install-SP500Driver.ps1"));
            // Dev tree fallback (`desktop/src-tauri/target/{debug,release}` -> repo root)
            if let Some(p) = dir
                .parent()
                .and_then(|d| d.parent())
                .and_then(|d| d.parent())
                .and_then(|d| d.parent())
            {
                candidates.push(
                    p.join("drivers")
                        .join("windows")
                        .join("Install-SP500Driver.ps1"),
                );
            }
        }
    }
    candidates.push(PathBuf::from("driver").join("Install-SP500Driver.ps1"));
    candidates.push(
        PathBuf::from("drivers")
            .join("windows")
            .join("Install-SP500Driver.ps1"),
    );

    candidates.into_iter().find(|p| p.is_file())
}

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Read-only scan of `%WINDIR%\INF\oem*.inf` to check whether a WinUSB INF for
/// `VID_04CB&PID_6121` (our `sp500_winusb.inf` or a Zadig/libwdi WinUSB package) is registered.
#[cfg(target_os = "windows")]
fn has_winusb_oem_inf() -> bool {
    let windir = std::env::var_os("WINDIR")
        .or_else(|| std::env::var_os("SystemRoot"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let inf_dir = windir.join("INF");
    let Ok(entries) = std::fs::read_dir(inf_dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(s) = name.to_str() else { continue };
        let lower = s.to_ascii_lowercase();
        if !lower.starts_with("oem") || !lower.ends_with(".inf") {
            continue;
        }
        let Ok(bytes) = std::fs::read(entry.path()) else {
            continue;
        };
        if bytes.len() > 256 * 1024 {
            continue;
        }
        let text = decode_inf_lossy(&bytes);
        let upper = text.to_ascii_uppercase();
        if upper.contains("VID_04CB&PID_6121") && upper.contains("WINUSB") {
            return true;
        }
    }
    false
}

/// Decodes UTF-8 or UTF-16LE Windows `.inf` files cleanly without external crates.
#[cfg(any(target_os = "windows", test))]
fn decode_inf_lossy(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFF, 0xFE]) && bytes.len() >= 4 {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

/// Read-only registry lookup of the service currently bound to `USB\VID_04CB&PID_6121`.
#[cfg(target_os = "windows")]
fn query_sp500_bound_service() -> Option<String> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    let out = Command::new("reg.exe")
        .args([
            "query",
            r"HKLM\SYSTEM\CurrentControlSet\Enum\USB\VID_04CB&PID_6121",
            "/s",
            "/v",
            "Service",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    parse_reg_service_output(&text)
}

#[cfg(any(target_os = "windows", test))]
fn parse_reg_service_output(text: &str) -> Option<String> {
    let mut found: Option<String> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if !trimmed.to_ascii_lowercase().starts_with("service") {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let _name = parts.next();
        let _ty = parts.next();
        if let Some(val) = parts.next() {
            if val.eq_ignore_ascii_case("winusb") {
                return Some(val.to_string());
            }
            if found.is_none() {
                found = Some(val.to_string());
            }
        }
    }
    found
}

/// Run the bundled `Install-SP500Driver.ps1` with UAC elevation and wait for completion.
#[cfg(not(target_os = "windows"))]
pub fn run_elevated_install(_force: bool) -> Result<WindowsDriverStatusDto, String> {
    Err("WinUSB driver installation is only required on Windows.".into())
}

#[cfg(target_os = "windows")]
pub fn run_elevated_install(force: bool) -> Result<WindowsDriverStatusDto, String> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    let script = find_installer_script().ok_or_else(|| {
        "Bundled driver\\Install-SP500Driver.ps1 was not found next to sp500-desktop.exe. Please re-run the SP500 Native Windows Setup installer."
            .to_string()
    })?;

    let log_path = std::env::temp_dir().join("sp500-driver-install.log");
    let _ = std::fs::remove_file(&log_path);

    let windir = std::env::var_os("WINDIR")
        .or_else(|| std::env::var_os("SystemRoot"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let sysnative_ps = windir
        .join("Sysnative")
        .join("WindowsPowerShell")
        .join("v1.0")
        .join("powershell.exe");
    let ps_exe = if sysnative_ps.exists() {
        sysnative_ps
    } else {
        windir
            .join("System32")
            .join("WindowsPowerShell")
            .join("v1.0")
            .join("powershell.exe")
    };

    let ps_escape = |p: &std::path::Path| p.display().to_string().replace('\'', "''");
    let force_flag = if force { " -Force" } else { "" };
    let inner_args = format!(
        "-NoProfile -NonInteractive -ExecutionPolicy Bypass -File \"{}\" -Quiet -NoElevate{} -LogPath \"{}\"",
        script.display(),
        force_flag,
        log_path.display()
    );
    let inner_args_escaped = inner_args.replace('\'', "''");
    let launcher_cmd = format!(
        "try {{ $p = Start-Process -FilePath '{}' -ArgumentList '{}' -Verb RunAs -WindowStyle Hidden -Wait -PassThru; exit $p.ExitCode }} catch {{ exit 1223 }}",
        ps_escape(&ps_exe),
        inner_args_escaped
    );

    let out = Command::new(&ps_exe)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-Command",
            &launcher_cmd,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("Failed to launch Windows driver installer: {e}"))?;

    let code = out.status.code().unwrap_or(-1);
    if code == 1223 {
        return Err(
            "Windows Administrator prompt (UAC) was cancelled — the SP500 USB driver was not installed."
                .into(),
        );
    }
    if code != 0 {
        let log_tail = std::fs::read_to_string(&log_path)
            .ok()
            .map(|s| {
                let lines: Vec<&str> = s.lines().collect();
                let start = lines.len().saturating_sub(6);
                lines[start..].join(" | ")
            })
            .unwrap_or_default();
        if log_tail.is_empty() {
            return Err(format!(
                "SP500 USB driver installer exited with code {code}. Check %ProgramData%\\SP500Native\\driver-install.log."
            ));
        }
        return Err(format!("SP500 USB driver installer failed (code {code}): {log_tail}"));
    }

    probe_status().ok_or_else(|| "Driver installed, but could not refresh Windows status.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_windows_driver_states_accurately() {
        let ready_attached = classify_status(true, Some("WinUSB".into()), true, true);
        assert_eq!(ready_attached.state, "ready");
        assert!(ready_attached.device_present);

        let ready_prestaged = classify_status(false, None, true, true);
        assert_eq!(ready_prestaged.state, "ready");
        assert!(ready_prestaged.inf_installed);

        let missing_attached = classify_status(true, None, false, true);
        assert_eq!(missing_attached.state, "needs_driver");

        let wrong_attached = classify_status(true, Some("libusbK".into()), false, true);
        assert_eq!(wrong_attached.state, "wrong_driver");
        assert!(wrong_attached.message.contains("libusbK"));

        let fresh_pc = classify_status(false, None, false, true);
        assert_eq!(fresh_pc.state, "needs_driver");
    }

    #[test]
    fn parse_reg_service_prefers_winusb_and_decodes_utf16le_inf() {
        let reg_out = "\
HKEY_LOCAL_MACHINE\\SYSTEM\\CurrentControlSet\\Enum\\USB\\VID_04CB&PID_6121\\5&1234&0&1
    Service    REG_SZ    WinUSB
";
        assert_eq!(parse_reg_service_output(reg_out).as_deref(), Some("WinUSB"));

        let mut utf16 = vec![0xFF, 0xFE];
        for u in "USB\\VID_04CB&PID_6121 WINUSB".encode_utf16() {
            utf16.extend_from_slice(&u.to_le_bytes());
        }
        let decoded = decode_inf_lossy(&utf16);
        assert!(decoded.contains("VID_04CB&PID_6121"));
        assert!(decoded.contains("WINUSB"));
    }
}
