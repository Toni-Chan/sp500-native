# Installation, File Locations & Troubleshooting Guide

Detailed setup notes for **SP500 Native** across **Windows** and **macOS**, including portable packages, file paths, and USB troubleshooting.

---

## Windows (Windows 10 / 11, 64-bit)

### Recommended: Setup Wizard
1. Download **`SP500-Native-v1.6.1-win64-setup.exe`** from the [GitHub Releases page](https://github.com/Toni-Chan/sp500-native/releases/latest).
2. Run the installer and accept the Windows Administrator prompt.
3. The Setup Wizard installs **SP500 Native** and automatically configures Microsoft's built-in **WinUSB** driver for the Fujifilm Frontier SP500 (`USB\VID_04CB&PID_6121`), whether the scanner is plugged in now or connected later.

### Portable ZIP & Driver Repair
If you prefer the portable archive (`SP500-Native-v1.6.1-win64-portable.zip`) or need to repair a driver conflict:
1. Extract the entire ZIP archive, keeping `sp500-desktop.exe`, `WebView2Loader.dll`, and the `driver\` folder together.
2. Launch `sp500-desktop.exe` and click the built-in **Install SP500 USB Driver** button on the start screen (also available anytime inside the **Safety** popover), **or** double-click `driver\Install-SP500-Driver.cmd` as Administrator.

### How Automatic Windows Driver Setup Works
- The bundled clean-room `drivers\windows\sp500_winusb.inf` binds only Microsoft's signed inbox `winusb.sys` driver (zero third-party kernel `.sys` files).
- During installation, `Install-SP500Driver.ps1` generates a per-machine ephemeral signing certificate whose private key is destroyed immediately after signing the driver catalog (the same local security model used by Zadig/`libwdi`).
- **Uninstall / revert anytime:** Run `driver\Uninstall-SP500Driver.ps1` as Administrator.
- **Locked-down corporate PCs:** If Group Policy blocks local certificates, you can fall back to **[Zadig](https://zadig.akeo.ie/)**: connect the SP500, select `04CB 6121` (enable *Options → List All Devices* if hidden), and install **WinUSB**.

### Windows File Locations
- **Logs:** `%LOCALAPPDATA%\SP500Native\logs\` (installed) or `sp500-logs\` beside the `.exe` (Portable ZIP)
- **Saved preferences:** `%LOCALAPPDATA%\SP500Native\settings.json`
- **Default scan output:** `%USERPROFILE%\Pictures\SP500\`

---

## macOS (macOS 11.0 Big Sur & Newer — Apple Silicon & Intel 64-bit)

### Choosing the Right Download
Check *Apple menu → About This Mac* to pick your installer from the [GitHub Releases page](https://github.com/Toni-Chan/sp500-native/releases/latest):
- **Apple Silicon (M1 / M2 / M3 / M4):** `SP500-Native-v1.6.0-macos-arm64.dmg` (or `SP500-Native-v1.6.0-macos-arm64.tar.gz`) *(latest available macOS build)*
- **Intel 64-bit Mac (macOS 11.0 Big Sur & newer):** `SP500-Native-v1.6.0-macos-x64.dmg` (or `SP500-Native-v1.6.0-macos-x64.tar.gz`) *(latest available macOS build)*

### Installing & Clearing Gatekeeper Quarantine
1. Open the `.dmg` file and drag **`SP500 Native.app`** into **`Applications`**.
2. Because open-source release builds are ad-hoc signed rather than notarized with a paid Apple Developer certificate, macOS may block first launch or say the app is damaged. Run this one-time command in **Terminal**:
   ```bash
   xattr -dr com.apple.quarantine "/Applications/SP500 Native.app"
   ```
3. Launch **SP500 Native** from **Applications**.

### USB Connection on macOS (No Drivers Needed)
Because the Frontier SP500 exposes a vendor-specific USB interface (`04CB:6121`, class `0xFF`), macOS requires **no Zadig, kexts, or third-party USB drivers** — SP500 Native communicates directly through macOS **IOKit**:
1. Connect the SP500 directly to a Mac USB-C or USB-A port using a short USB 2.0/3.x cable (avoid unpowered hubs; USB 2.0 High-Speed 480 Mbps is required).
2. Power on the SP500 with **no film** inside the carrier on cold boot.
3. On Apple Silicon Macs, if macOS displays **"Allow accessory to connect?"**, click **Allow** (or review *System Settings → Privacy & Security → Allow accessories to connect*).
4. When finished scanning, press **`⌘Q`** or click **Exit** to cleanly power off the SP500 sensor and LED lamp before unplugging.

### macOS File Locations
- **Logs:** `~/Library/Logs/SP500Native/`
- **Saved preferences:** `~/Library/Application Support/SP500Native/settings.json`
- **Default scan output:** `~/Pictures/SP500/`

---

## Trying Without a Scanner (Mock Simulator Mode)

To explore the darkroom workspace without connecting a physical Frontier SP500:
1. Launch **SP500 Native**.
2. Toggle **Debug Mode** in the bottom-right corner.
3. Switch the backend selector in the top bar from **USB** to **Mock** and click **Connect & Start SP500**.

---

## Common Troubleshooting

- **Scanner not detected:** Verify the SP500 is powered on and connected directly to a USB 2.0/3.x port (not through an unpowered hub or damaged adapter). On Windows, open the **Safety** popover (or Stage 1 driver card) to verify USB driver status. On Apple Silicon Macs, confirm USB accessories are allowed in *System Settings → Privacy & Security*.
- **Cold-boot calibration skipped or carrier error:** Make sure no film strip is left inside the 135 carrier before turning on the scanner. If the carrier was removed or film jammed, follow the on-screen **Carrier Recovery** guidance and click **Re-identify & Calibrate Carrier** once reseated.
- **Need detailed diagnostics?** Enable **Debug Mode** (bottom-right) to inspect live USB packet logs and export capture logs from the logs folder listed above.
