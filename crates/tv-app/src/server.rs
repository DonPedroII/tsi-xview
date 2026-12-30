use crate::state::TigerApp;
use anyhow::{Context, Result};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tv_core::{AppConfig, PacsDestination, Patient, ServerMode};
use tv_db::Database;
use tv_dicom::pacs_c_echo;
use uuid::Uuid;

/// Parses a host/address and fallback port into `"host:port"`.
pub fn format_host_port(address: &str, default_port: u16) -> Result<(String, String)> {
    let trimmed = address
        .trim()
        .trim_start_matches("http://")
        .trim_start_matches("https://")
        .split('/')
        .next()
        .unwrap_or("")
        .trim();

    if trimmed.is_empty() {
        anyhow::bail!("Server address cannot be empty");
    }

    // Handle bracketed IPv6 [::1]:8080 or host:port
    if let Some((host, port_str)) = trimmed.rsplit_once(':') {
        if !host.contains(':') || host.starts_with('[') {
            if port_str.parse::<u16>().is_ok() {
                return Ok((host.to_string(), format!("{}:{}", host, port_str)));
            }
        }
    }

    Ok((trimmed.to_string(), format!("{}:{}", trimmed, default_port)))
}

fn tcp_connect(host_port: &str, timeout_secs: u64) -> Result<TcpStream> {
    let addr = host_port
        .to_socket_addrs()
        .with_context(|| format!("Could not resolve server address '{host_port}'"))?
        .next()
        .with_context(|| format!("No socket addresses resolved for '{host_port}'"))?;
    TcpStream::connect_timeout(&addr, Duration::from_secs(timeout_secs))
        .with_context(|| format!("Could not connect to {host_port}"))
}

fn http_get(host_port: &str, host_header: &str, path: &str) -> Result<(u16, String)> {
    let mut stream = tcp_connect(host_port, 3)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: {host_header}\r\nConnection: close\r\nAccept: application/json\r\n\r\n"
    );
    stream.write_all(req.as_bytes())?;

    let mut raw = String::new();
    stream.read_to_string(&mut raw)?;

    let (head, body) = raw
        .split_once("\r\n\r\n")
        .or_else(|| raw.split_once("\n\n"))
        .unwrap_or((&raw, ""));
    let status_code = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse::<u16>().ok())
        .unwrap_or(0);
    Ok((status_code, body.to_string()))
}

pub fn test_server_connection(cfg: &AppConfig) -> Result<String> {
    match cfg.server.mode {
        ServerMode::LocalStandalone => Ok("Local standalone database is active.".to_string()),
        ServerMode::ExternalSql => crate::mssql::test_external_sql(&cfg.server),
        ServerMode::NetworkShare => {
            let root = Path::new(cfg.server.address.trim());
            if cfg.server.address.trim().is_empty() {
                anyhow::bail!("Enter a UNC path (e.g. \\\\192.168.1.50\\ImagingShare) or mapped drive");
            }
            if !root.exists() {
                anyhow::bail!("Network path is not reachable: {}", root.display());
            }
            let has_db = root.join("tsi_xview.db").exists();
            let img_dir = if cfg.server.images_share_path.trim().is_empty() {
                root.join("images")
            } else {
                PathBuf::from(cfg.server.images_share_path.trim())
            };
            Ok(format!(
                "Reachable: {} (database: {}, images folder: {})",
                root.display(),
                if has_db { "found" } else { "not found" },
                if img_dir.exists() { "found" } else { "not found" }
            ))
        }
        ServerMode::HttpSync => {
            let (host, host_port) = format_host_port(&cfg.server.address, cfg.server.port)?;
            match http_get(&host_port, &host, "/api/patients") {
                Ok((code, _)) if code > 0 => {
                    Ok(format!("Connected to {host_port} (HTTP {code})"))
                }
                Ok(_) => Ok(format!("TCP connection to {host_port} succeeded")),
                Err(e) => Err(e),
            }
        }
        ServerMode::DicomPacs => {
            let (host, _) = format_host_port(&cfg.server.address, cfg.server.port)?;
            let port = if let Some((_, p)) = cfg.server.address.trim().rsplit_once(':') {
                p.parse::<u16>().unwrap_or(cfg.server.port)
            } else {
                cfg.server.port
            };
            let ae = if cfg.server.remote_ae_title.trim().is_empty() {
                "PACS_SCP"
            } else {
                cfg.server.remote_ae_title.trim()
            };
            let dest = PacsDestination {
                id: Uuid::nil(),
                name: "Local Server".into(),
                ae_title: ae.into(),
                host,
                port,
                use_tls: false,
                is_mwl: false,
            };
            pacs_c_echo(&cfg.local_ae_title, &dest)
        }
    }
}

pub fn pull_from_server(app: &mut TigerApp) -> Result<String> {
    let cfg = app.config.clone();
    match cfg.server.mode {
        ServerMode::LocalStandalone => Ok("Local Standalone mode active; nothing to pull.".into()),
        ServerMode::ExternalSql => crate::mssql::pull_from_external_sql(app),
        ServerMode::NetworkShare => pull_from_network_share(app, &cfg),
        ServerMode::HttpSync => pull_from_http_server(app, &cfg),
        ServerMode::DicomPacs => {
            let msg = test_server_connection(&cfg)?;
            // Ensure this PACS node is also saved in PACS destinations
            let (host, _) = format_host_port(&cfg.server.address, cfg.server.port)?;
            let ae = if cfg.server.remote_ae_title.trim().is_empty() {
                "PACS_SCP".to_string()
            } else {
                cfg.server.remote_ae_title.trim().to_string()
            };
            let exists = app
                .pacs_list
                .iter()
                .any(|p| p.host == host && p.port == cfg.server.port && p.ae_title == ae);
            if !exists {
                let _ = app.db.upsert_pacs(&PacsDestination {
                    id: Uuid::new_v4(),
                    name: "Local Network PACS".into(),
                    ae_title: ae,
                    host,
                    port: cfg.server.port,
                    use_tls: false,
                    is_mwl: false,
                });
                app.refresh_pacs();
            }
            Ok(msg)
        }
    }
}

fn pull_from_network_share(app: &mut TigerApp, cfg: &AppConfig) -> Result<String> {
    let root = Path::new(cfg.server.address.trim());
    if !root.exists() {
        anyhow::bail!("Network share unreachable: {}", root.display());
    }

    let remote_db_path = root.join("tsi_xview.db");
    if remote_db_path.exists() {
        // Copy remote SQLite DB to a temporary local file first to avoid SMB lock issues.
        let tmp_dir = std::env::temp_dir().join(format!("tv_sync_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&tmp_dir)?;
        std::fs::copy(&remote_db_path, tmp_dir.join("tsi_xview.db"))?;
        let remote_db = Database::open(&tmp_dir)?;

        let remote_img_root = if cfg.server.images_share_path.trim().is_empty() {
            root.join("images")
        } else {
            PathBuf::from(cfg.server.images_share_path.trim())
        };

        let mut p_count = 0usize;
        let mut s_count = 0usize;
        let mut i_count = 0usize;

        for pat in remote_db.list_patients("", true)? {
            app.db.upsert_patient(&pat)?;
            p_count += 1;
            for st in remote_db.list_studies(pat.id)? {
                app.db.upsert_study(&st)?;
                s_count += 1;
                for mut img in remote_db.list_images(st.id, true)? {
                    let src_name = Path::new(&img.file_path)
                        .file_name()
                        .map(|n| n.to_os_string())
                        .unwrap_or_default();
                    let candidate = if Path::new(&img.file_path).exists() {
                        PathBuf::from(&img.file_path)
                    } else {
                        remote_img_root.join(&src_name)
                    };
                    if candidate.exists() && !src_name.is_empty() {
                        let local_dst = app.db.images_dir().join(&src_name);
                        if !local_dst.exists() {
                            let _ = std::fs::copy(&candidate, &local_dst);
                        }
                        img.file_path = local_dst.to_string_lossy().to_string();
                    }
                    app.db.upsert_image(&img)?;
                    i_count += 1;
                }
            }
        }
        let _ = std::fs::remove_dir_all(&tmp_dir);
        app.refresh_patients();
        if let Some(pid) = app.selected_patient_id.or_else(|| app.patients.first().map(|p| p.id)) {
            app.select_patient(pid);
        }
        return Ok(format!(
            "Synced {p_count} patient(s), {s_count} study/studies, {i_count} image(s) from {}",
            root.display()
        ));
    }

    // Fallback: import image/DICOM files directly from the shared folder
    let scan_dir = if !cfg.server.images_share_path.trim().is_empty() {
        PathBuf::from(cfg.server.images_share_path.trim())
    } else {
        root.to_path_buf()
    };
    let mut files = Vec::new();
    if let Ok(rd) = std::fs::read_dir(&scan_dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_file() {
                let ext = p
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if matches!(ext.as_str(), "dcm" | "dicom" | "tig" | "png" | "tif" | "tiff" | "jpg" | "jpeg" | "bmp") {
                    files.push(p);
                }
            }
        }
    }
    if files.is_empty() {
        anyhow::bail!(
            "No tsi_xview.db or DICOM/image files found in {}",
            scan_dir.display()
        );
    }
    let total = files.len();
    app.import_files(files);
    Ok(format!("Imported {total} file(s) from {}", scan_dir.display()))
}

fn pull_from_http_server(app: &mut TigerApp, cfg: &AppConfig) -> Result<String> {
    let (host, host_port) = format_host_port(&cfg.server.address, cfg.server.port)?;
    let (code, body) = http_get(&host_port, &host, "/api/patients")?;
    if code < 200 || code >= 300 {
        anyhow::bail!("HTTP {code} from {host_port}/api/patients");
    }
    let remote_patients: Vec<Patient> = serde_json::from_str(&body)
        .context("Server responded, but /api/patients did not return TSI-Xview Patient JSON")?;
    let count = remote_patients.len();
    for p in &remote_patients {
        app.db.upsert_patient(p)?;
    }
    app.refresh_patients();
    if let Some(first) = app.patients.first().map(|p| p.id) {
        app.select_patient(first);
    }
    Ok(format!("Pulled {count} patient(s) from http://{host_port}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_host_port() {
        assert_eq!(
            format_host_port("192.168.1.50", 8080).unwrap(),
            ("192.168.1.50".to_string(), "192.168.1.50:8080".to_string())
        );
        assert_eq!(
            format_host_port("http://192.168.1.50:9000/api", 8080).unwrap(),
            ("192.168.1.50".to_string(), "192.168.1.50:9000".to_string())
        );
    }
}
