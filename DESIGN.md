# TSI-Xview Architecture & Feature Specification

Clean-room Rust dental radiography and DICOM workstation built with `eframe`/`egui` and bundled SQLite.

## Capabilities

1. **Dental-First Workflow & Templates**
   - Standard presets: `Single PA`, `4 Bitewings (4-BWX)`, `4 Bitewings + 2 PAs`, `Full Mouth Series (FMX-18)`, `Panoramic (Pano)`, `Cephalometric (Ceph)`, `Regular Photos (6-Photo Clinical)`, and Orthodontic photo series (8- and 9-photo with facial profile/smiling/resting).
   - Custom SQLite **Template Builder** with drag-and-drop slot positioning and tooth labels.
   - Multi-vertical domain model support (Dental, Human Medical, Chiropractic, Podiatry, Veterinary, EOD, NDT).
2. **Patient, Study & Image Management**
   - Patient demographics (`PatientID`, `LastName`, `FirstName`, `MiddleName`, `DOB`, `Gender`, `Phone`, `Email`, `Address`, `Custom1..3`, `PMSID`).
   - Studies (`StudyUID`, `StudyDescription`, `StudyDate`, `AccessionNumber`, `ReferringPhysician`, `Modality`).
   - Images (`SOPInstanceUID`, `SequenceNumber`, `BodyPartExamined`, `AnatomicalRegion`, `Laterality`, `ViewPosition`, `ToothNumber`, `ExposureIndex`, `XrayTechnician`, `SourceDistance`, `Magnification`, `Rejected` status + reason + timestamp).
   - Dental & multi-image **Mounts** (`MountTemplate`, `MountHole` slots, `AutoMount`).
3. **Diagnostic X-Ray Viewer & Image Processing**
   - Native decoding for **DICOM** (`.dcm`, `.dicom`, UID-named files), **`.tig`** (Palette TIFF, 12/16-bit TIFF, 24-bit RGB TIFF, JPEG), PNG, JPEG, TIFF, and BMP with true-color photo preservation.
   - Non-destructive LUT pipeline: Window Center / Window Width (`WindowLevel`), Brightness, Contrast, Gamma, Invert, Histogram min/max, and detail enhancement / sharpening.
   - Orientation & Viewport: Zoom (fit / 1:1 / free), Pan, Rotate 90/180/270, Flip LR/TB, Fullscreen.
   - Measurements & Annotations: Calibration (mm/px), Millimeter Ruler, 3-point Angle, 4-point Cobb Angle, Text annotations, `L`/`R` Laterality stamps, Rectangle masks, Undo, Show/Hide overlays, and burn-in export.
4. **DICOM, PACS & Live SQL Server Integration**
   - DICOM Tag Inspector (Tag, VR, Description, Value).
   - DICOM Import & Export (`.dcm` with 8/16-bit monochrome pixel data + patient/study/image tags).
   - PACS AE Title / Host / Port configuration, `C-ECHO`, and `C-STORE`.
   - Read-only external **SQL Server + UNC Share** mode (background ODBC worker, instant in-memory filtering, `O(1)` direct file probing, automatic date/mount grouping).
5. **Acquisition & Hardware**
   - Windows TWAIN (`TWAINDSM.dll` / `twain_32.dll`) device discovery.
   - Built-in synthetic X-ray simulator for end-to-end testing without physical hardware.

## Rust Workspace Layout

- `crates/tv-core`: Domain types, non-destructive 16-bit/8-bit/RGB image & LUT engine, `.tig`/TIFF/JPEG decoder, histogram, filters, calibration, geometry/measurement math, mount templates.
- `crates/tv-db`: SQLite persistence (`rusqlite` bundled) for patients, studies, images, overlays, mounts, audit history, and PACS/practice settings.
- `crates/tv-dicom`: DICOM file reader/writer (`dicom-object`, `dicom-pixeldata`, `dicom-dictionary-std`) and DICOM network SCU (`dicom-ul`) for `C-ECHO` and `C-STORE`.
- `crates/tv-acquire`: Acquisition manager, image file importer, Windows TWAIN FFI bridge, and Virtual X-Ray simulator.
- `crates/tv-app`: `eframe`/`egui` native desktop UI, ODBC background worker, and UNC share resolver.
