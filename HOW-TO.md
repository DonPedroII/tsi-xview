# TSI-Xview — How to Install, Create Shortcut & Run

**TSI-Xview** is a native digital radiography, DICOM, and PACS workstation written in Rust.

---

## 1. Prerequisites (Building from Source)

- **Windows 10 / 11 (x64)** *(Linux & macOS compile instructions are in [README.md](README.md#building-from-source))*
- **Rust toolchain** (`rustc` + `cargo`) + Visual Studio Build Tools (C++ workload)
- *(Optional)* **Windows TWAIN DSM** (`TWAINDSM.dll` or `C:\Windows\twain_32.dll`) if scanning from physical TWAIN intraoral/DR sensors.

---

## 2. Build / Install

### Release Build (Recommended for daily & clinic use)
Creates an optimized binary at `target\release\tsi-xview.exe`:

```powershell
cd tsi-xview
cargo build --release --offline --bin tsi-xview
```

### Debug Build (Fast iteration)
Creates `target\debug\tsi-xview.exe`:

```powershell
cd tsi-xview
cargo build --offline --bin tsi-xview
```

### Windows Installer Package (Recommended for clinic PCs)
Build or copy `dist\TSI-Xview-Windows-x64.zip`:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\package-windows.ps1
```

On the target Windows PC:
1. Extract `TSI-Xview-Windows-x64.zip`.
2. Double-click **`Install-TSI-Xview.bat`**.
   - Installs per-user to `%LOCALAPPDATA%\Programs\TSI-Xview` (no admin rights needed).
   - Creates **Desktop** and **Start Menu** shortcuts with the custom X-ray icon.
   - Adds an uninstall entry in Windows **Apps & Features**.

### Portable Install to Another Windows PC
Copy `target\release\tsi-xview.exe` (single self-contained executable — SQLite is bundled) and optionally `assets\tsi-xview.ico`.

### Linux / macOS (Build from Source)
See [README.md](README.md#building-from-source) for Ubuntu/Debian and macOS compile commands. Note that TWAIN sensor scanning and `odbc32.dll` SQL Server access are Windows-only.

---

## 3. Create / Refresh the Icon Shortcut

Run the shortcut script to create **`TSI-Xview.lnk`** with the custom X-ray icon (`assets\tsi-xview.ico`) in the project folder and on your **Desktop**:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\create-shortcut.ps1
```

---

## 4. Run TSI-Xview

- Double-click the **TSI-Xview** Desktop shortcut (or `TSI-Xview.lnk` in the repo root), **or**
- Launch directly:
  ```powershell
  .\target\release\tsi-xview.exe
  ```
- Or run from Cargo:
  ```powershell
  cd tsi-xview
  cargo run --release --offline --bin tsi-xview
  ```

### Local Data Directory
All local patients, studies, measurements, server settings, and archived radiographs are stored in:
```text
%LOCALAPPDATA%\TSI-Xview\
├── tsi_xview.db
└── images\
```

---

## 5. Connecting to Your Local Network Server

1. Open **TSI-Xview** and click **Settings** in the top toolbar.
2. Under **Local Network Server (Data Source)**, choose your **Connection Mode**:
   - **External SQL Server + UNC Share**:
     - **Server Name**: e.g. `SERVER\SQLINSTANCE`
     - **Database Name**: e.g. `DentalImaging`
     - **Authentication**: `SQL Server Authentication` (User Name + Password) or `Windows Authentication`
     - **Images Folder**: e.g. `\\SERVER\ImagingShare` (or click **Browse...**)
   - **LAN Network Share (UNC / Folder)**:
     - Set **UNC / Folder Path** (e.g. `\\192.168.1.50\ImagingShare` or a mapped drive like `Z:\ImagingShare`) or click **Browse...**.
     - Optionally set **Shared Images Folder** if radiographs live in a separate subfolder.
   - **LAN HTTP Server (IP:Port)**:
     - Enter **Server IP / Host** (e.g. `192.168.1.50`) and **Port** (e.g. `8080`).
     - Expects `GET /api/patients` returning JSON patient records.
   - **LAN DICOM / PACS Server**:
     - Enter **PACS IP / Hostname**, **Port** (e.g. `104` or `11112`), and **Remote AE Title**.
     - Make sure **Local DICOM AE Title** matches what your PACS/server allows.
3. Click **Test Connection** to verify reachability before pulling data.
4. Click **Pull Data Now** (or **Save Settings** and use the **Sync Server** button in the top toolbar anytime).
   - Enable **Auto-pull from local server on startup** if you want TSI-Xview to sync automatically when launched.

---

## 6. Dental Templates, Landing View & Ruler

- **Landing View (Last X-Rays)**: Selecting a patient opens their most recent exam (`Template / Last X-Rays`) arranged in the saved dental template. Drag a slot onto another slot to swap/arrange positions, click `-> #N` next to an image to place it in the active slot, or double-click a slot to open it in **Single View**.
- **Standard Templates**: `Single PA`, `4 Bitewings (4-BWX)`, `4 Bitewings + 2 PAs`, `Full Mouth Series (FMX-18)`, `Panoramic (Pano)`, `Cephalometric (Ceph)`, `Regular Photos (6-Photo Clinical)`, `Orthodontic Photos (8-Photo Series)`, and `Orthodontic Photos (9-Photo w/ Profile Smile)`.
- **Custom Templates**: Click **Templates...** in the top bar to create blank layouts or clone any standard template, drag/resize slots visually, set tooth numbers, and save to SQLite.
- **Millimeter Ruler**: Measurements read in **mm** (`cm` when ≥ 10 mm), using DICOM `PixelSpacing` / `ImagerPixelSpacing`, per-image **Calibrate**, or your **Default Sensor Pitch (mm/px)** in **Settings** (`0.030 mm/px` default).
- **Viewer Controls**: Right-drag for Window/Level, mouse wheel to zoom, middle-drag (or left-drag in `Pan / Zoom`) to pan, drag & drop `.dcm`/`.tig`/`.png`/`.tif`/`.jpg`/`.bmp` files onto the window to import.

---

## 7. Run Unit Tests

```powershell
cd tsi-xview
cargo test --offline
```
