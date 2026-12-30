use anyhow::{Context, Result};
use libloading::Library;
use serde::{Deserialize, Serialize};
use std::ffi::CStr;
use std::io::{BufRead, BufReader};
use std::os::raw::{c_char, c_void};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// TWAIN 2.x / 1.x Data Source information.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TwainSourceInfo {
    pub id: u32,
    pub product_name: String,
    pub manufacturer: String,
    pub product_family: String,
}

/// Combined probe result from the 32-bit Windows sensor helper (`tsi-sensor-helper.exe`)
/// covering both Schick 33 / CDR Elite COM and 32-bit TWAIN drivers.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SensorProbeResult {
    pub ok: bool,
    pub schick_installed: bool,
    pub schick_driver_loaded: bool,
    pub schick_menu: String,
    pub schick_modality: String,
    pub schick_device: String,
    pub schick_sensor_id: String,
    pub schick_sensor_size: String,
    pub schick_sensor_type: String,
    pub schick_error: String,
    pub twain_sources: Vec<TwainSourceInfo>,
    pub twain_ds_files: Vec<String>,
    pub twain_error: String,
}

/// Result returned after acquiring a single exposure from a Schick 33 / CDR Elite sensor.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SchickAcquireResult {
    pub ok: bool,
    #[serde(default)]
    pub cancelled: bool,
    #[serde(default)]
    pub file: String,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub depth: u32,
    #[serde(default)]
    pub microns_per_px: u32,
    #[serde(default)]
    pub sensor_number: String,
    #[serde(default)]
    pub sensor_type: String,
    #[serde(default)]
    pub error: String,
}

/// Locates `tsi-sensor-helper.exe` next to the running binary or in build/script paths.
pub fn find_sensor_helper() -> Option<PathBuf> {
    if !cfg!(target_os = "windows") {
        return None;
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let beside = dir.join("tsi-sensor-helper.exe");
            if beside.is_file() {
                return Some(beside);
            }
        }
    }
    for rel in [
        "target/release/tsi-sensor-helper.exe",
        "target/debug/tsi-sensor-helper.exe",
        "tsi-sensor-helper.exe",
    ] {
        let p = PathBuf::from(rel);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

fn run_helper(args: &[&str]) -> Result<String> {
    let helper = find_sensor_helper().context(
        "tsi-sensor-helper.exe not found next to tsi-xview.exe (32-bit bridge for Schick 33 & TWAIN)",
    )?;
    let mut cmd = Command::new(&helper);
    cmd.args(args);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let out = cmd
        .output()
        .with_context(|| format!("failed to run {}", helper.display()))?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if stdout.is_empty() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        anyhow::bail!(
            "sensor helper exited with {} {}",
            out.status,
            if stderr.is_empty() {
                "(no output)".to_string()
            } else {
                stderr
            }
        );
    }
    Ok(stdout)
}

/// Lists `.ds` driver files present in `C:\Windows\twain_32` and `C:\Windows\twain_64`.
pub fn list_installed_ds_files() -> (Vec<String>, Vec<String>) {
    let mut ds32 = Vec::new();
    let mut ds64 = Vec::new();
    #[cfg(target_os = "windows")]
    {
        fn walk(dir: &Path, depth: u8, out: &mut Vec<String>) {
            if depth > 3 {
                return;
            }
            let Ok(rd) = std::fs::read_dir(dir) else {
                return;
            };
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, depth + 1, out);
                } else if p
                    .extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|s| s.eq_ignore_ascii_case("ds"))
                {
                    if let Some(nm) = p.file_name().and_then(|n| n.to_str()) {
                        out.push(nm.to_string());
                    }
                }
            }
        }
        walk(Path::new(r"C:\Windows\twain_32"), 0, &mut ds32);
        walk(Path::new(r"C:\Windows\twain_64"), 0, &mut ds64);
    }
    (ds32, ds64)
}

/// Probes both 32-bit Schick 33 / CDR Elite COM and TWAIN drivers.
pub fn probe_sensors() -> Result<SensorProbeResult> {
    if find_sensor_helper().is_some() {
        let json = run_helper(&["probe"])?;
        let parsed: SensorProbeResult =
            serde_json::from_str(&json).with_context(|| format!("bad helper JSON: {json}"))?;
        return Ok(parsed);
    }
    let (ds32, ds64) = list_installed_ds_files();
    let mut res = SensorProbeResult {
        ok: true,
        twain_ds_files: ds32.clone(),
        ..Default::default()
    };
    match list_twain_sources_native_64() {
        Ok(list) => res.twain_sources = list,
        Err(e) => {
            res.twain_error = if !ds32.is_empty() && ds64.is_empty() {
                format!(
                    "Only 32-bit TWAIN drivers found ({}) and tsi-sensor-helper.exe is missing. ({e})",
                    ds32.join(", ")
                )
            } else {
                e.to_string()
            };
        }
    }
    Ok(res)
}

/// Live streaming event emitted during Schick 33 capture.
#[derive(Debug, Clone)]
pub enum SchickEvent {
    Status(String),
    Done(Result<SchickAcquireResult, String>),
}

/// Path to the latest Schick 33 helper diagnostic log file.
pub fn schick_log_path() -> PathBuf {
    std::env::temp_dir().join("tsi_schick_last.log")
}

/// Launches the 32-bit Schick 33 / CDR Elite acquisition window and writes the captured file to `out_path`.
#[allow(dead_code)]
pub fn acquire_schick33(out_path: &Path) -> Result<SchickAcquireResult> {
    let out_str = out_path.to_string_lossy();
    let json = run_helper(&["schick-acquire", "--out", out_str.as_ref()])?;
    let parsed: SchickAcquireResult =
        serde_json::from_str(&json).with_context(|| format!("bad helper JSON: {json}"))?;
    Ok(parsed)
}

/// Streams live status lines while acquiring from Schick 33, supporting clean cancellation via `cancel`.
pub fn acquire_schick33_streaming(
    out_path: &Path,
    cancel: Arc<AtomicBool>,
    on_event: impl Fn(SchickEvent) + Send + 'static,
) {
    let helper = match find_sensor_helper() {
        Some(h) => h,
        None => {
            on_event(SchickEvent::Done(Err(
                "Sensor bridge (tsi-sensor-helper.exe) not found next to tsi-xview.exe.".into(),
            )));
            return;
        }
    };

    let mut cmd = Command::new(&helper);
    cmd.args(["schick-acquire", "--out"])
        .arg(out_path)
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            on_event(SchickEvent::Done(Err(format!(
                "Could not launch sensor bridge: {e}"
            ))));
            return;
        }
    };

    let stdout = child.stdout.take();
    let done_flag = Arc::new(AtomicBool::new(false));
    let done_watch = done_flag.clone();
    let cancel_watch = cancel.clone();
    let child_arc = Arc::new(std::sync::Mutex::new(Some(child)));
    let child_kill = child_arc.clone();

    std::thread::spawn(move || {
        while !done_watch.load(Ordering::Relaxed) {
            if cancel_watch.load(Ordering::Relaxed) {
                if let Ok(mut g) = child_kill.lock() {
                    if let Some(ref mut c) = *g {
                        let _ = c.kill();
                    }
                }
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    });

    let mut last_json = String::new();
    if let Some(out) = stdout {
        let reader = BufReader::new(out);
        for line in reader.lines().map_while(Result::ok) {
            let trimmed = line.trim();
            if let Some(msg) = trimmed.strip_prefix("STATUS|") {
                on_event(SchickEvent::Status(msg.to_string()));
            } else if trimmed.starts_with('{') {
                last_json = trimmed.to_string();
            }
        }
    }

    let exit_status = child_arc
        .lock()
        .ok()
        .and_then(|mut g| g.take())
        .and_then(|mut c| c.wait().ok());
    done_flag.store(true, Ordering::Relaxed);

    if cancel.load(Ordering::Relaxed) {
        on_event(SchickEvent::Done(Ok(SchickAcquireResult {
            ok: false,
            cancelled: true,
            file: String::new(),
            width: 0,
            height: 0,
            depth: 0,
            microns_per_px: 0,
            sensor_number: String::new(),
            sensor_type: String::new(),
            error: "Capture cancelled.".into(),
        })));
        return;
    }

    if last_json.is_empty() {
        on_event(SchickEvent::Done(Err(format!(
            "Sensor bridge exited unexpectedly ({:?}).",
            exit_status
        ))));
        return;
    }

    match serde_json::from_str::<SchickAcquireResult>(&last_json) {
        Ok(parsed) => on_event(SchickEvent::Done(Ok(parsed))),
        Err(e) => on_event(SchickEvent::Done(Err(format!(
            "Unexpected sensor response ({e}): {last_json}"
        )))),
    }
}

/// Opens Schick's native sensor properties/settings dialog.
pub fn open_schick_properties() -> Result<()> {
    let _ = run_helper(&["schick-props"])?;
    Ok(())
}

/// Opens Schick's native hardware diagnostics dialog.
pub fn open_schick_hardware_info() -> Result<()> {
    let _ = run_helper(&["schick-info"])?;
    Ok(())
}

#[repr(C)]
#[derive(Clone, Copy)]
struct TwVersion {
    major_num: u16,
    minor_num: u16,
    language: u16,
    country: u16,
    info: [c_char; 34],
}

impl Default for TwVersion {
    fn default() -> Self {
        Self {
            major_num: 0,
            minor_num: 0,
            language: 0,
            country: 0,
            info: [0; 34],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct TwIdentity {
    id: u32,
    version: TwVersion,
    protocol_major: u16,
    protocol_minor: u16,
    supported_groups: u32,
    manufacturer: [c_char; 34],
    product_family: [c_char; 34],
    product_name: [c_char; 34],
}

impl Default for TwIdentity {
    fn default() -> Self {
        Self {
            id: 0,
            version: TwVersion::default(),
            protocol_major: 2,
            protocol_minor: 4,
            supported_groups: 0x0003, // DG_CONTROL | DG_IMAGE
            manufacturer: [0; 34],
            product_family: [0; 34],
            product_name: [0; 34],
        }
    }
}

type DsmEntryProc = unsafe extern "system" fn(
    origin: *mut TwIdentity,
    dest: *mut TwIdentity,
    dg: u32,
    dat: u16,
    msg: u16,
    data: *mut c_void,
) -> u16;

const DG_CONTROL: u32 = 0x0001;
const DAT_PARENT: u16 = 0x0004;
const DAT_IDENTITY: u16 = 0x0003;
const MSG_OPENDSM: u16 = 0x0301;
const MSG_CLOSEDSM: u16 = 0x0302;
const MSG_GETFIRST: u16 = 0x0004;
const MSG_GETNEXT: u16 = 0x0005;
const TWRC_SUCCESS: u16 = 0;

fn copy_str(dst: &mut [c_char; 34], s: &str) {
    for (i, b) in s.bytes().take(33).enumerate() {
        dst[i] = b as c_char;
    }
}

fn read_str(src: &[c_char; 34]) -> String {
    unsafe {
        CStr::from_ptr(src.as_ptr())
            .to_string_lossy()
            .trim()
            .to_string()
    }
}

fn load_twain_dsm_64() -> Result<Library> {
    let mut errs = Vec::new();
    for path in [
        r"C:\Windows\System32\TWAINDSM.dll",
        "TWAINDSM.dll",
        r"C:\Windows\TWAINDSM.dll",
        r"C:\Windows\twain_32.dll",
    ] {
        match unsafe { Library::new(path) } {
            Ok(lib) => return Ok(lib),
            Err(e) => errs.push(format!("{path}: {e}")),
        }
    }
    let has_wow64_dsm = Path::new(r"C:\Windows\SysWOW64\TWAINDSM.dll").is_file();
    if has_wow64_dsm {
        anyhow::bail!(
            "64-bit TWAINDSM.dll not found; only 32-bit SysWOW64\\TWAINDSM.dll is installed (place tsi-sensor-helper.exe beside tsi-xview.exe to use 32-bit drivers)."
        );
    }
    anyhow::bail!("No compatible 64-bit TWAIN DSM loaded ({})", errs.join(" | "))
}

/// Enumerates installed TWAIN scanners/intraoral sensors (prefers the 32-bit helper on Windows).
#[allow(dead_code)]
pub fn list_twain_sources() -> Result<Vec<TwainSourceInfo>> {
    if find_sensor_helper().is_some() {
        let probe = probe_sensors()?;
        if !probe.twain_error.is_empty() && probe.twain_sources.is_empty() {
            anyhow::bail!("{}", probe.twain_error);
        }
        return Ok(probe.twain_sources);
    }
    list_twain_sources_native_64()
}

fn list_twain_sources_native_64() -> Result<Vec<TwainSourceInfo>> {
    let lib = load_twain_dsm_64()?;
    let dsm_entry: libloading::Symbol<DsmEntryProc> = unsafe {
        lib.get(b"DSM_Entry\0")
            .context("DSM_Entry symbol not found in TWAIN DSM")?
    };

    let mut app_id = TwIdentity::default();
    app_id.version.major_num = 1;
    copy_str(&mut app_id.manufacturer, "TSI");
    copy_str(&mut app_id.product_family, "Dental/Medical Imaging");
    copy_str(&mut app_id.product_name, "TSI-Xview");

    let mut hwnd_dummy: usize = 0;
    let rc = unsafe {
        dsm_entry(
            &mut app_id,
            std::ptr::null_mut(),
            DG_CONTROL,
            DAT_PARENT,
            MSG_OPENDSM,
            (&mut hwnd_dummy as *mut usize).cast::<c_void>(),
        )
    };
    if rc != TWRC_SUCCESS {
        anyhow::bail!("TWAIN MSG_OPENDSM returned TWRC {}", rc);
    }

    let mut sources = Vec::new();
    let mut ds_id = TwIdentity::default();
    let mut rc_iter = unsafe {
        dsm_entry(
            &mut app_id,
            std::ptr::null_mut(),
            DG_CONTROL,
            DAT_IDENTITY,
            MSG_GETFIRST,
            (&mut ds_id as *mut TwIdentity).cast::<c_void>(),
        )
    };

    while rc_iter == TWRC_SUCCESS {
        sources.push(TwainSourceInfo {
            id: ds_id.id,
            product_name: read_str(&ds_id.product_name),
            manufacturer: read_str(&ds_id.manufacturer),
            product_family: read_str(&ds_id.product_family),
        });
        ds_id = TwIdentity::default();
        rc_iter = unsafe {
            dsm_entry(
                &mut app_id,
                std::ptr::null_mut(),
                DG_CONTROL,
                DAT_IDENTITY,
                MSG_GETNEXT,
                (&mut ds_id as *mut TwIdentity).cast::<c_void>(),
            )
        };
    }

    unsafe {
        let _ = dsm_entry(
            &mut app_id,
            std::ptr::null_mut(),
            DG_CONTROL,
            DAT_PARENT,
            MSG_CLOSEDSM,
            (&mut hwnd_dummy as *mut usize).cast::<c_void>(),
        );
    }

    Ok(sources)
}
