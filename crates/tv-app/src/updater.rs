use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

pub const GITHUB_REPO: &str = "DonPedroII/tsi-xview";
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const RELEASES_URL: &str = "https://github.com/DonPedroII/tsi-xview/releases/latest";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateInfo {
    pub latest_version: String,
    pub tag_name: String,
    pub html_url: String,
    pub windows_asset_url: Option<String>,
    pub sha256_asset_url: Option<String>,
    pub notes_preview: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateStatus {
    Idle,
    Checking,
    UpToDate(String),
    Available(UpdateInfo),
    Installing(String),
    ReadyToRestart(String),
    Failed(String),
}

enum UpdateReq {
    Check { manual: bool },
    Install(UpdateInfo),
}

pub struct UpdateChecker {
    tx: Sender<UpdateReq>,
    rx: Receiver<UpdateStatus>,
}

impl UpdateChecker {
    pub fn spawn() -> Self {
        let (req_tx, req_rx) = mpsc::channel::<UpdateReq>();
        let (res_tx, res_rx) = mpsc::channel::<UpdateStatus>();
        thread::spawn(move || {
            while let Ok(req) = req_rx.recv() {
                match req {
                    UpdateReq::Check { manual } => {
                        if manual {
                            let _ = res_tx.send(UpdateStatus::Checking);
                        }
                        match fetch_latest_release() {
                            Ok(Some(info)) => {
                                let _ = res_tx.send(UpdateStatus::Available(info));
                            }
                            Ok(None) => {
                                if manual {
                                    let _ = res_tx.send(UpdateStatus::UpToDate(format!(
                                        "You are up to date (v{CURRENT_VERSION})."
                                    )));
                                }
                            }
                            Err(e) => {
                                if manual {
                                    let _ = res_tx.send(UpdateStatus::Failed(e));
                                } else {
                                    let _ = res_tx.send(UpdateStatus::Idle);
                                }
                            }
                        }
                    }
                    UpdateReq::Install(info) => {
                        let _ = res_tx.send(UpdateStatus::Installing(format!(
                            "Downloading v{}...",
                            info.latest_version
                        )));
                        match download_verify_and_stage_update(&info, &res_tx) {
                            Ok(msg) => {
                                let _ = res_tx.send(UpdateStatus::ReadyToRestart(msg));
                            }
                            Err(e) => {
                                let _ = res_tx.send(UpdateStatus::Failed(e));
                            }
                        }
                    }
                }
            }
        });
        Self {
            tx: req_tx,
            rx: res_rx,
        }
    }

    pub fn check(&self, manual: bool) {
        let _ = self.tx.send(UpdateReq::Check { manual });
    }

    pub fn install(&self, info: UpdateInfo) {
        let _ = self.tx.send(UpdateReq::Install(info));
    }

    pub fn try_recv(&self) -> Option<UpdateStatus> {
        self.rx.try_recv().ok()
    }
}

fn parse_semver_tuple(v: &str) -> Option<(u64, u64, u64)> {
    let trimmed = v.trim().trim_start_matches(['v', 'V']);
    let core = trimmed.split(['-', '+']).next().unwrap_or(trimmed);
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    Some((major, minor, patch))
}

pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    match (parse_semver_tuple(current), parse_semver_tuple(candidate)) {
        (Some(cur), Some(cand)) => cand > cur,
        _ => false,
    }
}

fn parse_expected_sha256(text: &str) -> Option<String> {
    let tok = text
        .trim_start_matches('\u{feff}')
        .split_whitespace()
        .next()?
        .trim();
    if tok.len() == 64 && tok.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(tok.to_ascii_lowercase())
    } else {
        None
    }
}

fn parse_release_json(json_str: &str, current_version: &str) -> Result<Option<UpdateInfo>, String> {
    let v: Value =
        serde_json::from_str(json_str).map_err(|e| format!("Invalid GitHub response: {e}"))?;
    if let Some(msg) = v.get("message").and_then(|m| m.as_str()) {
        if v.get("tag_name").is_none() {
            return Err(if msg.eq_ignore_ascii_case("Not Found") {
                "No published releases yet on GitHub.".to_string()
            } else {
                msg.to_string()
            });
        }
    }
    let tag_name = v
        .get("tag_name")
        .and_then(|t| t.as_str())
        .ok_or_else(|| "Release tag missing".to_string())?
        .to_string();
    if !is_newer_version(current_version, &tag_name) {
        return Ok(None);
    }
    let html_url = v
        .get("html_url")
        .and_then(|u| u.as_str())
        .unwrap_or(RELEASES_URL)
        .to_string();
    let mut windows_asset_url = None;
    let mut sha256_asset_url = None;
    if let Some(arr) = v.get("assets").and_then(|a| a.as_array()) {
        for item in arr {
            let Some(name) = item.get("name").and_then(|n| n.as_str()) else {
                continue;
            };
            let nl = name.to_ascii_lowercase();
            let Some(dl) = item.get("browser_download_url").and_then(|u| u.as_str()) else {
                continue;
            };
            if nl.ends_with(".zip.sha256") || nl.ends_with(".sha256") {
                sha256_asset_url = Some(dl.to_string());
            } else if nl.ends_with(".zip") {
                windows_asset_url = Some(dl.to_string());
            }
        }
    }
    let notes_preview = v
        .get("body")
        .and_then(|b| b.as_str())
        .unwrap_or("")
        .lines()
        .take(4)
        .collect::<Vec<_>>()
        .join("\n");

    Ok(Some(UpdateInfo {
        latest_version: tag_name.trim_start_matches(['v', 'V']).to_string(),
        tag_name,
        html_url,
        windows_asset_url,
        sha256_asset_url,
        notes_preview,
    }))
}

fn curl_binary() -> &'static str {
    if cfg!(target_os = "windows") {
        let sys_curl = Path::new(r"C:\Windows\System32\curl.exe");
        if sys_curl.exists() {
            r"C:\Windows\System32\curl.exe"
        } else {
            "curl"
        }
    } else {
        "curl"
    }
}

fn no_window(cmd: &mut Command) {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let _ = cmd;
}

fn fetch_latest_release() -> Result<Option<UpdateInfo>, String> {
    let url = format!("https://api.github.com/repos/{GITHUB_REPO}/releases/latest");
    let mut cmd = Command::new(curl_binary());
    cmd.args([
        "-sS",
        "--max-time",
        "5",
        "-H",
        "Accept: application/vnd.github+json",
        "-H",
        &format!("User-Agent: TSI-Xview/{CURRENT_VERSION}"),
        &url,
    ]);
    no_window(&mut cmd);

    let output = cmd
        .output()
        .map_err(|e| format!("Could not run update check: {e}"))?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if err.is_empty() {
            "Network unavailable for update check.".to_string()
        } else {
            err
        });
    }
    let body = String::from_utf8_lossy(&output.stdout);
    parse_release_json(&body, CURRENT_VERSION)
}

fn download_file(url: &str, dest: &Path, timeout_secs: &str) -> Result<(), String> {
    let mut cmd = Command::new(curl_binary());
    cmd.args([
        "-sSL",
        "--fail",
        "--max-time",
        timeout_secs,
        "-H",
        &format!("User-Agent: TSI-Xview/{CURRENT_VERSION}"),
        "-o",
        &dest.to_string_lossy(),
        url,
    ]);
    no_window(&mut cmd);
    let out = cmd
        .output()
        .map_err(|e| format!("Download command failed: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            format!("Failed downloading update ({})", out.status)
        } else {
            format!("Download failed: {err}")
        });
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn download_verify_and_stage_update(
    info: &UpdateInfo,
    res_tx: &Sender<UpdateStatus>,
) -> Result<String, String> {
    let Some(ref zip_url) = info.windows_asset_url else {
        open_url(&info.html_url);
        return Err("No Windows zip attached; opened release page in browser.".to_string());
    };

    let tmp_root = std::env::temp_dir().join(format!(
        "tsi_xview_update_{}",
        uuid::Uuid::new_v4().simple()
    ));
    let stage_dir = tmp_root.join("stage");
    std::fs::create_dir_all(&stage_dir)
        .map_err(|e| format!("Could not create temp update folder: {e}"))?;

    let zip_path = tmp_root.join("update.zip");
    download_file(zip_url, &zip_path, "90")?;

    // Verify SHA-256 checksum if published with the release
    if let Some(ref sha_url) = info.sha256_asset_url {
        let _ = res_tx.send(UpdateStatus::Installing(
            "Verifying SHA-256 checksum...".to_string(),
        ));
        let sha_path = tmp_root.join("update.zip.sha256");
        download_file(sha_url, &sha_path, "20")?;
        let sha_text = std::fs::read_to_string(&sha_path)
            .map_err(|e| format!("Could not read checksum file: {e}"))?;
        let expected = parse_expected_sha256(&sha_text)
            .ok_or_else(|| "Invalid SHA-256 checksum format in release.".to_string())?;

        let mut hcmd = Command::new("powershell");
        let ps_hash = format!(
            "(Get-FileHash -Algorithm SHA256 -LiteralPath '{}').Hash.ToLowerInvariant()",
            zip_path.to_string_lossy().replace('\'', "''")
        );
        hcmd.args(["-NoProfile", "-Command", &ps_hash]);
        no_window(&mut hcmd);
        let hout = hcmd
            .output()
            .map_err(|e| format!("Could not compute SHA-256: {e}"))?;
        let actual = String::from_utf8_lossy(&hout.stdout)
            .trim()
            .to_ascii_lowercase();
        if actual != expected {
            let _ = std::fs::remove_dir_all(&tmp_root);
            return Err("SHA-256 checksum mismatch — aborted update for safety.".to_string());
        }
    }

    let _ = res_tx.send(UpdateStatus::Installing(
        "Extracting update package...".to_string(),
    ));
    let mut ecmd = Command::new("powershell");
    let ps_extract = format!(
        "Add-Type -AssemblyName System.IO.Compression.FileSystem; [System.IO.Compression.ZipFile]::ExtractToDirectory('{}', '{}')",
        zip_path.to_string_lossy().replace('\'', "''"),
        stage_dir.to_string_lossy().replace('\'', "''")
    );
    ecmd.args(["-NoProfile", "-Command", &ps_extract]);
    no_window(&mut ecmd);
    let eout = ecmd
        .output()
        .map_err(|e| format!("Could not extract update zip: {e}"))?;
    if !eout.status.success() {
        let err = String::from_utf8_lossy(&eout.stderr).trim().to_string();
        let _ = std::fs::remove_dir_all(&tmp_root);
        return Err(format!("Failed extracting update zip: {err}"));
    }

    if !stage_dir.join("tsi-xview.exe").is_file() {
        let _ = std::fs::remove_dir_all(&tmp_root);
        return Err("Update zip does not contain tsi-xview.exe.".to_string());
    }

    let cur_exe = std::env::current_exe()
        .map_err(|e| format!("Could not determine running exe path: {e}"))?;
    let install_dir: PathBuf = cur_exe
        .parent()
        .ok_or_else(|| "Invalid running exe directory".to_string())?
        .to_path_buf();
    let pid = std::process::id();

    let esc = |p: &Path| p.to_string_lossy().replace('\'', "''");
    let script_path = tmp_root.join("apply-update.ps1");
    let script = format!(
        r#"$ErrorActionPreference = 'Stop'
$TargetPid = {pid}
$StageDir = '{stage}'
$InstallDir = '{install}'
$ExePath = Join-Path $InstallDir 'tsi-xview.exe'

for ($i = 0; $i -lt 40; $i++) {{
    if (-not (Get-Process -Id $TargetPid -ErrorAction SilentlyContinue)) {{ break }}
    Start-Sleep -Milliseconds 300
}}
Start-Sleep -Milliseconds 300

foreach ($name in @('tsi-xview.exe', 'tsi-sensor-helper.exe', 'README.md', 'HOW-TO.md', 'LICENSE')) {{
    $src = Join-Path $StageDir $name
    if (Test-Path -LiteralPath $src) {{
        Copy-Item -LiteralPath $src -Destination (Join-Path $InstallDir $name) -Force
    }}
}}
$srcIcon = Join-Path $StageDir 'assets\tsi-xview.ico'
if (Test-Path -LiteralPath $srcIcon) {{
    $dstAssets = Join-Path $InstallDir 'assets'
    if (Test-Path -LiteralPath $dstAssets) {{
        Copy-Item -LiteralPath $srcIcon -Destination (Join-Path $dstAssets 'tsi-xview.ico') -Force
    }} else {{
        Copy-Item -LiteralPath $srcIcon -Destination (Join-Path $InstallDir 'tsi-xview.ico') -Force
    }}
}}

if (Test-Path -LiteralPath $ExePath) {{
    Start-Process -FilePath $ExePath -WorkingDirectory $InstallDir
}}
Start-Sleep -Seconds 2
Remove-Item -LiteralPath '{tmp}' -Recurse -Force -ErrorAction SilentlyContinue
"#,
        stage = esc(&stage_dir),
        install = esc(&install_dir),
        tmp = esc(&tmp_root)
    );
    std::fs::write(&script_path, script)
        .map_err(|e| format!("Could not write updater script: {e}"))?;

    let mut ucmd = Command::new("powershell");
    ucmd.args([
        "-NoProfile",
        "-ExecutionPolicy",
        "Bypass",
        "-WindowStyle",
        "Hidden",
        "-File",
        &script_path.to_string_lossy(),
    ]);
    no_window(&mut ucmd);
    ucmd.spawn()
        .map_err(|e| format!("Could not launch updater script: {e}"))?;

    Ok(format!("Restarting to finish installing v{}...", info.latest_version))
}

#[cfg(not(target_os = "windows"))]
fn download_verify_and_stage_update(
    info: &UpdateInfo,
    _res_tx: &Sender<UpdateStatus>,
) -> Result<String, String> {
    open_url(&info.html_url);
    Err("Automated binary replacement is Windows-only; opened release page to rebuild from source.".to_string())
}

pub fn open_url(url: &str) {
    #[cfg(target_os = "windows")]
    {
        let mut cmd = Command::new("cmd");
        cmd.args(["/C", "start", "", url]);
        no_window(&mut cmd);
        let _ = cmd.spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("open").arg(url).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = Command::new("xdg-open").arg(url).spawn();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_semver_comparison() {
        assert!(is_newer_version("0.1.0", "v0.1.1"));
        assert!(is_newer_version("0.1.0", "0.2.0"));
        assert!(is_newer_version("0.1.9", "1.0.0"));
        assert!(!is_newer_version("0.1.0", "v0.1.0"));
        assert!(!is_newer_version("0.2.0", "v0.1.9"));
        assert!(!is_newer_version("0.1.0", "not-a-version"));
    }

    #[test]
    fn test_parse_expected_sha256() {
        let valid = "\u{feff}0123456789ABCDEF0123456789abcdef0123456789abcdef0123456789abcdef  TSI-Xview-Windows-x64.zip";
        assert_eq!(
            parse_expected_sha256(valid).as_deref(),
            Some("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
        );
        assert_eq!(parse_expected_sha256("short"), None);
    }

    #[test]
    fn test_parse_release_json_variants() {
        let newer = r#"{
            "tag_name": "v0.2.0",
            "html_url": "https://github.com/DonPedroII/tsi-xview/releases/tag/v0.2.0",
            "body": "Added new sensors\nBug fixes",
            "assets": [
                {"name": "TSI-Xview-Windows-x64.zip", "browser_download_url": "https://example.com/app.zip"},
                {"name": "TSI-Xview-Windows-x64.zip.sha256", "browser_download_url": "https://example.com/app.zip.sha256"}
            ]
        }"#;
        let info = parse_release_json(newer, "0.1.0").unwrap().unwrap();
        assert_eq!(info.latest_version, "0.2.0");
        assert_eq!(
            info.windows_asset_url.as_deref(),
            Some("https://example.com/app.zip")
        );
        assert_eq!(
            info.sha256_asset_url.as_deref(),
            Some("https://example.com/app.zip.sha256")
        );

        let same = r#"{"tag_name": "v0.1.0", "html_url": "https://example.com"}"#;
        assert!(parse_release_json(same, "0.1.0").unwrap().is_none());

        let none = r#"{"message": "Not Found"}"#;
        assert!(parse_release_json(none, "0.1.0").is_err());
    }
}
