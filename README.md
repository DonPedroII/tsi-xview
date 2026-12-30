# TSI-Xview

**TSI-Xview** is a clean-room, open-source dental radiography and DICOM workstation written in Rust (`eframe`/`egui`). It is designed as a lightweight, fast viewer and template workstation supporting standard radiographs, clinical/orthodontic photos, DICOM files, `.tig` archives, and live read-only external SQL Server + UNC share lookup.

---

## Features

- **Dental-First Workflow & Templates**
  - Standard presets: `Single PA`, `4 Bitewings (4-BWX)`, `4 Bitewings + 2 PAs`, `Full Mouth Series (FMX-18)`, `Panoramic (Pano)`, `Cephalometric (Ceph)`, `Regular Photos (6-Photo Clinical)`, and Orthodontic photo series (8- and 9-photo with facial profile/smiling/resting).
  - Visual **Template Builder** to create and save custom layouts to local SQLite.
  - Drag-and-drop slot arrangement and patient-level thumbnail grouping by exam date & template.
- **Native Medical Image Format Decoding**
  - Reads **DICOM** (`.dcm`, `.dicom`, and extensionless/SOPInstanceUID-named files via magic-byte sniffing).
  - Reads **`.tig`** files natively (including 8-bit grayscale Palette TIFF `PhotometricInterpretation=3`, 12/16-bit TIFF, 24-bit RGB TIFF, and JPEG streams).
  - Reads standard PNG, JPEG, TIFF, and BMP images while preserving true color for intraoral/orthodontic photos.
- **Live Server Integration (Read-Only)**
  - **External SQL Server + UNC Share** mode: background ODBC worker thread, instant in-memory patient filtering (`"Last, First"` prefix search), `O(1)` direct `img<OrdID>.tig` / `.mnt` share resolution, and automatic mount/date grouping without copying patient data locally unless exported.
  - Also supports LAN UNC/folder sync, LAN HTTP (`GET /api/patients`), and standalone local SQLite mode.
- **Diagnostic Viewer & Measurements**
  - Non-destructive 16-bit-safe Window/Level, brightness, contrast, gamma, invert, sharpening, rotate, flip, and histogram.
  - **Millimeter ruler** (reads DICOM `PixelSpacing` / `ImagerPixelSpacing`, per-image calibration, or configurable sensor pitch), 3-point angle, 4-point Cobb angle, text notes, L/R stamps, mask rectangles, and burn-in export.
- **DICOM / PACS Tools**
  - Tag Inspector, DICOM export, `C-ECHO`, and `C-STORE`.

---

## Platform Support

| Platform | Status | Notes |
| --- | --- | --- |
| **Windows 10 / 11 (x64)** | Full support | Pre-packaged installer zip (`Install-TSI-Xview.bat`), TWAIN sensor enumeration, and native `odbc32.dll` SQL Server integration. |
| **Linux (x64 / arm64)** | Build from source | Viewer, local SQLite, DICOM/PACS, `.tig`/TIFF/JPEG/PNG decoding, and mounted SMB/NFS shares work natively. TWAIN is Windows-only. |
| **macOS (Apple Silicon / Intel)** | Build from source | Viewer, local SQLite, DICOM/PACS, `.tig`/TIFF/JPEG/PNG decoding, and mounted SMB shares work natively. TWAIN is Windows-only. |

> **Note on Linux & macOS:** The SQL Server bridge currently loads `odbc32.dll` dynamically (Windows ODBC Driver Manager). On Linux/macOS you can compile and run all local, folder/SMB-share, HTTP, and DICOM/PACS features immediately.

---

## Installation (Windows Package)

1. Download or copy `TSI-Xview-Windows-x64.zip` (generated in `dist/`).
2. Extract the zip file to a temporary folder.
3. Double-click **`Install-TSI-Xview.bat`** (or run `install-windows.ps1` with PowerShell).
   - Installs per-user to `%LOCALAPPDATA%\Programs\TSI-Xview` (no administrator rights required).
   - Creates **Desktop** and **Start Menu** shortcuts with the TSI-Xview icon.
   - Registers an entry in Windows **Apps & Features** with `uninstall-windows.ps1`.
4. Launch **TSI-Xview** from your Desktop or Start Menu.

See [HOW-TO.md](HOW-TO.md) for clinic setup, server settings, and on-site testing instructions.

---

## Building from Source

### Windows (MSVC)

Requires [Rust](https://rustup.rs/) and Visual Studio Build Tools (C++ workload).

```powershell
cargo build --release --bin tsi-xview
```

To build the Windows installer zip package (uses the compiled release binary):

```powershell
powershell -ExecutionPolicy Bypass -File scripts\package-windows.ps1
```

### Linux (Ubuntu / Debian)

Install system dependencies for `egui`/`eframe`, file dialogs (`rfd`), and OpenSSL/SQLite:

```bash
sudo apt update
sudo apt install -y build-essential pkg-config libgtk-3-dev libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libxkbcommon-dev libssl-dev
cargo build --release --bin tsi-xview
./target/release/tsi-xview
```

### macOS

Install Xcode Command Line Tools and Rust, then build:

```bash
xcode-select --install
cargo build --release --bin tsi-xview
./target/release/tsi-xview
```

*(On Linux and macOS, when `LOCALAPPDATA` is not set, local standalone data is stored under `./tsi_xview_data/` relative to the working directory.)*

---

## Running Tests

```bash
cargo test
```

If building offline with a populated Cargo cache:

```bash
cargo test --offline
cargo build --release --offline --bin tsi-xview
```

---

## Workspace Structure

```text
tsi-xview/
├── assets/
│   └── tsi-xview.ico          # Application icon
├── crates/
│   ├── tv-core/               # Domain models, templates, ruler math, .tig/TIFF/JPEG/LUT imaging engine
│   ├── tv-db/                 # Bundled SQLite storage (patients, studies, mounts, config, audit)
│   ├── tv-dicom/              # DICOM import/export, tag inspector, C-ECHO / C-STORE
│   ├── tv-acquire/            # File import pipeline, magic-byte sniffing, TWAIN bridge, simulator
│   └── tv-app/                # eframe/egui desktop UI, SQL Server ODBC worker, UNC resolver
├── scripts/
│   ├── create-shortcut.ps1    # Create Desktop / repo .lnk shortcut
│   ├── install-windows.ps1    # Per-user Windows installer
│   ├── Install-TSI-Xview.bat  # Double-click launcher for install-windows.ps1
│   └── package-windows.ps1    # Produces dist/TSI-Xview-Windows-x64.zip
├── DESIGN.md
├── HOW-TO.md
└── LICENSE
```

---

## Releases & Automatic Update Checks

TSI-Xview checks GitHub Releases (`DonPedroII/tsi-xview`) in the background on startup (silently ignoring offline/firewalled networks) and via **Settings → Check for Updates**. When a new version is tagged (e.g. `v0.2.0`), GitHub Actions automatically builds and attaches `TSI-Xview-Windows-x64.zip` and its SHA-256 checksum.

To publish a new release:

```bash
git tag v0.2.0
git push origin v0.2.0
```

## License

[MIT](LICENSE)
