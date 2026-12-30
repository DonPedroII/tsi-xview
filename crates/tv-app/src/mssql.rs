use crate::state::TigerApp;
use anyhow::{Context, Result};
use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use libloading::Library;
use std::collections::HashMap;
use std::os::raw::c_void;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Mutex, OnceLock};
use std::thread;
use tv_core::{Patient, RawRadiograph, ServerConfig, Study, XrayImage};
use uuid::Uuid;

const SQL_HANDLE_ENV: i16 = 1;
const SQL_HANDLE_DBC: i16 = 2;
const SQL_HANDLE_STMT: i16 = 3;
const SQL_ATTR_ODBC_VERSION: i32 = 200;
const SQL_ATTR_LOGIN_TIMEOUT: i32 = 103;
const SQL_ATTR_CONNECTION_TIMEOUT: i32 = 113;
const SQL_ATTR_QUERY_TIMEOUT: i32 = 0;
const SQL_OV_ODBC3: usize = 3;
const SQL_DRIVER_NOPROMPT: u16 = 0;
const SQL_NTS: i16 = -3;
const SQL_C_WCHAR: i16 = -8;
const SQL_NULL_DATA: isize = -1;
const SQL_SUCCESS: i16 = 0;
const SQL_SUCCESS_WITH_INFO: i16 = 1;
const SQL_NO_DATA: i16 = 100;

type SqlAllocHandle = unsafe extern "system" fn(i16, *mut c_void, *mut *mut c_void) -> i16;
type SqlFreeHandle = unsafe extern "system" fn(i16, *mut c_void) -> i16;
type SqlSetEnvAttr = unsafe extern "system" fn(*mut c_void, i32, *mut c_void, i32) -> i16;
type SqlSetConnectAttrW = unsafe extern "system" fn(*mut c_void, i32, *mut c_void, i32) -> i16;
type SqlSetStmtAttr = unsafe extern "system" fn(*mut c_void, i32, *mut c_void, i32) -> i16;
type SqlDriverConnectW = unsafe extern "system" fn(
    *mut c_void,
    *mut c_void,
    *const u16,
    i16,
    *mut u16,
    i16,
    *mut i16,
    u16,
) -> i16;
type SqlDisconnect = unsafe extern "system" fn(*mut c_void) -> i16;
type SqlExecDirectW = unsafe extern "system" fn(*mut c_void, *const u16, i32) -> i16;
type SqlNumResultCols = unsafe extern "system" fn(*mut c_void, *mut i16) -> i16;
type SqlFetch = unsafe extern "system" fn(*mut c_void) -> i16;
type SqlGetData =
    unsafe extern "system" fn(*mut c_void, u16, i16, *mut c_void, isize, *mut isize) -> i16;
type SqlGetDiagRecW = unsafe extern "system" fn(
    i16,
    *mut c_void,
    i16,
    *mut u16,
    *mut i32,
    *mut u16,
    i16,
    *mut i16,
) -> i16;

struct OdbcApi {
    _lib: Library,
    alloc_handle: SqlAllocHandle,
    free_handle: SqlFreeHandle,
    set_env_attr: SqlSetEnvAttr,
    set_connect_attr_w: SqlSetConnectAttrW,
    set_stmt_attr: SqlSetStmtAttr,
    driver_connect_w: SqlDriverConnectW,
    disconnect: SqlDisconnect,
    exec_direct_w: SqlExecDirectW,
    num_result_cols: SqlNumResultCols,
    fetch: SqlFetch,
    get_data: SqlGetData,
    get_diag_rec_w: SqlGetDiagRecW,
}

unsafe impl Send for OdbcApi {}
unsafe impl Sync for OdbcApi {}

static ODBC_API: OnceLock<Result<OdbcApi, String>> = OnceLock::new();
static WORKING_DRIVER: Mutex<Option<String>> = Mutex::new(None);

fn get_odbc_api() -> Result<&'static OdbcApi> {
    let res = ODBC_API.get_or_init(|| {
        unsafe {
            let lib =
                Library::new("odbc32.dll").map_err(|e| format!("Failed to load odbc32.dll: {e}"))?;
            macro_rules! load_sym {
                ($name:literal, $ty:ty) => {
                    *lib.get::<$ty>($name)
                        .map_err(|e| format!("Missing ODBC symbol: {e}"))?
                };
            }
            let alloc_handle = load_sym!(b"SQLAllocHandle\0", SqlAllocHandle);
            let free_handle = load_sym!(b"SQLFreeHandle\0", SqlFreeHandle);
            let set_env_attr = load_sym!(b"SQLSetEnvAttr\0", SqlSetEnvAttr);
            let set_connect_attr_w = load_sym!(b"SQLSetConnectAttrW\0", SqlSetConnectAttrW);
            let set_stmt_attr = load_sym!(b"SQLSetStmtAttr\0", SqlSetStmtAttr);
            let driver_connect_w = load_sym!(b"SQLDriverConnectW\0", SqlDriverConnectW);
            let disconnect = load_sym!(b"SQLDisconnect\0", SqlDisconnect);
            let exec_direct_w = load_sym!(b"SQLExecDirectW\0", SqlExecDirectW);
            let num_result_cols = load_sym!(b"SQLNumResultCols\0", SqlNumResultCols);
            let fetch = load_sym!(b"SQLFetch\0", SqlFetch);
            let get_data = load_sym!(b"SQLGetData\0", SqlGetData);
            let get_diag_rec_w = load_sym!(b"SQLGetDiagRecW\0", SqlGetDiagRecW);

            Ok(OdbcApi {
                _lib: lib,
                alloc_handle,
                free_handle,
                set_env_attr,
                set_connect_attr_w,
                set_stmt_attr,
                driver_connect_w,
                disconnect,
                exec_direct_w,
                num_result_cols,
                fetch,
                get_data,
                get_diag_rec_w,
            })
        }
    });
    res.as_ref().map_err(|e| anyhow::anyhow!("{e}"))
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn from_wide_slice(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

fn ok_rc(rc: i16) -> bool {
    rc == SQL_SUCCESS || rc == SQL_SUCCESS_WITH_INFO
}

fn escape_sql_literal(s: &str) -> String {
    s.replace('\'', "''")
}

fn cfg_fingerprint(cfg: &ServerConfig) -> String {
    format!(
        "{}|{}|{}|{}|{}|{}",
        cfg.address.trim(),
        cfg.database_name.trim(),
        cfg.sql_auth,
        cfg.username.trim(),
        cfg.password,
        cfg.images_share_path.trim()
    )
}

type SchemaMap = HashMap<(String, String), Vec<String>>;

struct OdbcConn {
    api: &'static OdbcApi,
    henv: *mut c_void,
    hdbc: *mut c_void,
}

impl OdbcConn {
    fn connect(cfg: &ServerConfig) -> Result<Self> {
        let api = get_odbc_api()?;

        let mut henv: *mut c_void = std::ptr::null_mut();
        let rc = unsafe { (api.alloc_handle)(SQL_HANDLE_ENV, std::ptr::null_mut(), &mut henv) };
        if !ok_rc(rc) || henv.is_null() {
            anyhow::bail!("SQLAllocHandle(ENV) failed ({rc})");
        }
        unsafe {
            let _ = (api.set_env_attr)(henv, SQL_ATTR_ODBC_VERSION, SQL_OV_ODBC3 as *mut c_void, 0);
        }

        let server = cfg.address.trim();
        let db = if cfg.database_name.trim().is_empty() {
            anyhow::bail!("Enter a SQL Server database name in Settings");
        } else {
            cfg.database_name.trim()
        };
        let auth_part = if cfg.sql_auth {
            format!("Uid={};Pwd={};", cfg.username.trim(), cfg.password)
        } else {
            "Trusted_Connection=Yes;".to_string()
        };

        let base_drivers = [
            "ODBC Driver 17 for SQL Server",
            "SQL Server Native Client 11.0",
            "ODBC Driver 18 for SQL Server",
            "SQL Server",
        ];

        let mut drivers: Vec<String> = Vec::with_capacity(base_drivers.len() + 1);
        if let Ok(guard) = WORKING_DRIVER.lock() {
            if let Some(ref cached) = *guard {
                drivers.push(cached.clone());
            }
        }
        for drv in base_drivers {
            if !drivers.iter().any(|d| d.eq_ignore_ascii_case(drv)) {
                drivers.push(drv.to_string());
            }
        }

        let mut last_err = String::new();
        let mut connected_hdbc: *mut c_void = std::ptr::null_mut();

        for drv in drivers {
            let mut hdbc: *mut c_void = std::ptr::null_mut();
            let rc = unsafe { (api.alloc_handle)(SQL_HANDLE_DBC, henv, &mut hdbc) };
            if !ok_rc(rc) || hdbc.is_null() {
                last_err = format!("SQLAllocHandle(DBC) failed ({rc})");
                continue;
            }

            unsafe {
                let _ = (api.set_connect_attr_w)(
                    hdbc,
                    SQL_ATTR_LOGIN_TIMEOUT,
                    3usize as *mut c_void,
                    0,
                );
                let _ = (api.set_connect_attr_w)(
                    hdbc,
                    SQL_ATTR_CONNECTION_TIMEOUT,
                    5usize as *mut c_void,
                    0,
                );
            }

            let extra = if drv.contains("18") {
                "Encrypt=Optional;TrustServerCertificate=Yes;"
            } else {
                ""
            };
            let conn_str = format!(
                "Driver={{{drv}}};Server={server};Database={db};{auth_part}{extra}"
            );
            let wconn = to_wide_null(&conn_str);
            let mut out_buf = vec![0u16; 2048];
            let mut out_len: i16 = 0;
            let rc = unsafe {
                (api.driver_connect_w)(
                    hdbc,
                    std::ptr::null_mut(),
                    wconn.as_ptr(),
                    SQL_NTS,
                    out_buf.as_mut_ptr(),
                    out_buf.len() as i16,
                    &mut out_len,
                    SQL_DRIVER_NOPROMPT,
                )
            };
            if ok_rc(rc) {
                if let Ok(mut guard) = WORKING_DRIVER.lock() {
                    *guard = Some(drv);
                }
                connected_hdbc = hdbc;
                break;
            }

            last_err = format!("{drv}: {}", read_diag(api.get_diag_rec_w, SQL_HANDLE_DBC, hdbc));
            unsafe {
                let _ = (api.free_handle)(SQL_HANDLE_DBC, hdbc);
            }
        }

        if connected_hdbc.is_null() {
            unsafe {
                let _ = (api.free_handle)(SQL_HANDLE_ENV, henv);
            }
            anyhow::bail!("SQL Server ODBC connect failed: {last_err}");
        }

        Ok(Self {
            api,
            henv,
            hdbc: connected_hdbc,
        })
    }

    fn query_rows(&self, sql: &str) -> Result<Vec<Vec<Option<String>>>> {
        let mut hstmt: *mut c_void = std::ptr::null_mut();
        let rc = unsafe { (self.api.alloc_handle)(SQL_HANDLE_STMT, self.hdbc, &mut hstmt) };
        if !ok_rc(rc) || hstmt.is_null() {
            anyhow::bail!("SQLAllocHandle(STMT) failed ({rc})");
        }
        unsafe {
            let _ = (self.api.set_stmt_attr)(
                hstmt,
                SQL_ATTR_QUERY_TIMEOUT,
                8usize as *mut c_void,
                0,
            );
        }

        let wsql = to_wide_null(sql);
        let rc = unsafe { (self.api.exec_direct_w)(hstmt, wsql.as_ptr(), -3) };
        if !ok_rc(rc) {
            let diag = read_diag(self.api.get_diag_rec_w, SQL_HANDLE_STMT, hstmt);
            unsafe {
                let _ = (self.api.free_handle)(SQL_HANDLE_STMT, hstmt);
            }
            anyhow::bail!("SQL query failed: {diag}");
        }

        let mut ncols: i16 = 0;
        let _ = unsafe { (self.api.num_result_cols)(hstmt, &mut ncols) };
        let mut rows = Vec::new();
        let mut buf = vec![0u16; 2048];

        loop {
            let frc = unsafe { (self.api.fetch)(hstmt) };
            if frc == SQL_NO_DATA {
                break;
            }
            if !ok_rc(frc) {
                break;
            }
            let mut row = Vec::with_capacity(ncols.max(0) as usize);
            for col in 1..=ncols.max(0) as u16 {
                buf[0] = 0;
                let mut ind: isize = 0;
                let grc = unsafe {
                    (self.api.get_data)(
                        hstmt,
                        col,
                        SQL_C_WCHAR,
                        buf.as_mut_ptr().cast::<c_void>(),
                        (buf.len() * 2) as isize,
                        &mut ind,
                    )
                };
                if !ok_rc(grc) || ind == SQL_NULL_DATA {
                    row.push(None);
                } else if ind > 0 {
                    let chars = (ind as usize / 2).min(buf.len() - 1);
                    row.push(Some(from_wide_slice(&buf[..chars]).trim().to_string()));
                } else {
                    row.push(Some(from_wide_slice(&buf).trim().to_string()));
                }
            }
            rows.push(row);
        }

        unsafe {
            let _ = (self.api.free_handle)(SQL_HANDLE_STMT, hstmt);
        }
        Ok(rows)
    }

    fn execute_non_query(&self, sql: &str) -> Result<()> {
        let mut hstmt: *mut c_void = std::ptr::null_mut();
        let rc = unsafe { (self.api.alloc_handle)(SQL_HANDLE_STMT, self.hdbc, &mut hstmt) };
        if !ok_rc(rc) || hstmt.is_null() {
            anyhow::bail!("SQLAllocHandle(STMT) failed ({rc})");
        }
        unsafe {
            let _ = (self.api.set_stmt_attr)(
                hstmt,
                SQL_ATTR_QUERY_TIMEOUT,
                15usize as *mut c_void,
                0,
            );
        }

        let wsql = to_wide_null(sql);
        let rc = unsafe { (self.api.exec_direct_w)(hstmt, wsql.as_ptr(), -3) };
        if !ok_rc(rc) && rc != SQL_NO_DATA {
            let diag = read_diag(self.api.get_diag_rec_w, SQL_HANDLE_STMT, hstmt);
            unsafe {
                let _ = (self.api.free_handle)(SQL_HANDLE_STMT, hstmt);
            }
            anyhow::bail!("SQL execute failed: {diag}");
        }
        unsafe {
            let _ = (self.api.free_handle)(SQL_HANDLE_STMT, hstmt);
        }
        Ok(())
    }

    fn load_schema(&self) -> Result<SchemaMap> {
        let schema_rows = self.query_rows(
            "SELECT TABLE_SCHEMA, TABLE_NAME, COLUMN_NAME FROM INFORMATION_SCHEMA.COLUMNS ORDER BY TABLE_NAME, ORDINAL_POSITION",
        )?;
        let mut table_cols: SchemaMap = HashMap::new();
        for row in schema_rows {
            if let (Some(Some(sc)), Some(Some(tb)), Some(Some(col))) =
                (row.first(), row.get(1), row.get(2))
            {
                table_cols
                    .entry((sc.clone(), tb.clone()))
                    .or_default()
                    .push(col.clone());
            }
        }
        Ok(table_cols)
    }
}

impl Drop for OdbcConn {
    fn drop(&mut self) {
        unsafe {
            if !self.hdbc.is_null() {
                let _ = (self.api.disconnect)(self.hdbc);
                let _ = (self.api.free_handle)(SQL_HANDLE_DBC, self.hdbc);
            }
            if !self.henv.is_null() {
                let _ = (self.api.free_handle)(SQL_HANDLE_ENV, self.henv);
            }
        }
    }
}

fn read_diag(get_diag_rec_w: SqlGetDiagRecW, htype: i16, handle: *mut c_void) -> String {
    let mut state = [0u16; 6];
    let mut msg = [0u16; 512];
    let mut native: i32 = 0;
    let mut msg_len: i16 = 0;
    let rc = unsafe {
        get_diag_rec_w(
            htype,
            handle,
            1,
            state.as_mut_ptr(),
            &mut native,
            msg.as_mut_ptr(),
            msg.len() as i16,
            &mut msg_len,
        )
    };
    if ok_rc(rc) {
        format!("[{}] {}", from_wide_slice(&state), from_wide_slice(&msg))
    } else {
        "Unknown ODBC error".to_string()
    }
}

// ---------- Background SQL Worker ----------

pub enum SqlRequest {
    TestConnection {
        cfg: ServerConfig,
    },
    LoadAllPatients {
        req_id: u64,
        cfg: ServerConfig,
        search: String,
        find_by_id: bool,
    },
    FetchPatientImages {
        req_id: u64,
        cfg: ServerConfig,
        patient: Patient,
        default_mm_per_px: f64,
        include_rejected: bool,
    },
}

pub enum SqlResponse {
    Progress(String),
    TestConnectionResult(Result<String, String>),
    PatientsLoaded {
        req_id: u64,
        full_list: bool,
        result: Result<Vec<Patient>, String>,
    },
    PatientImagesLoaded {
        req_id: u64,
        patient_id: Uuid,
        result: Result<(Vec<Study>, Vec<(Study, Vec<XrayImage>)>, String, String), String>,
    },
}

enum ReqMeta {
    Test,
    Patients(u64),
    Images(u64, Uuid),
}

pub struct SqlWorker {
    tx: Sender<SqlRequest>,
    rx: Receiver<SqlResponse>,
}

impl SqlWorker {
    pub fn spawn() -> Self {
        let (req_tx, req_rx) = mpsc::channel::<SqlRequest>();
        let (res_tx, res_rx) = mpsc::channel::<SqlResponse>();

        let _ = thread::Builder::new()
            .name("tsi-xview-sql-worker".into())
            .spawn(move || {
                let mut cached: Option<(String, OdbcConn, SchemaMap)> = None;

                while let Ok(first) = req_rx.recv() {
                    // Coalesce burst requests so only the latest LoadAllPatients / FetchPatientImages runs.
                    let mut test_req: Option<SqlRequest> = None;
                    let mut pat_req: Option<SqlRequest> = None;
                    let mut img_req: Option<SqlRequest> = None;

                    let mut push = |r: SqlRequest| match r {
                        SqlRequest::TestConnection { .. } => test_req = Some(r),
                        SqlRequest::LoadAllPatients { .. } => pat_req = Some(r),
                        SqlRequest::FetchPatientImages { .. } => img_req = Some(r),
                    };
                    push(first);
                    loop {
                        match req_rx.try_recv() {
                            Ok(r) => push(r),
                            Err(TryRecvError::Empty) => break,
                            Err(TryRecvError::Disconnected) => return,
                        }
                    }

                    for req in [test_req, pat_req, img_req].into_iter().flatten() {
                        let meta = match &req {
                            SqlRequest::TestConnection { .. } => ReqMeta::Test,
                            SqlRequest::LoadAllPatients { req_id, .. } => ReqMeta::Patients(*req_id),
                            SqlRequest::FetchPatientImages {
                                req_id, patient, ..
                            } => ReqMeta::Images(*req_id, patient.id),
                        };
                        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            handle_sql_request(req, &mut cached, Some(&res_tx))
                        }));
                        match res {
                            Ok(Some(msg)) => {
                                let _ = res_tx.send(msg);
                            }
                            Ok(None) => {}
                            Err(_) => {
                                cached = None;
                                let err_msg = "Unexpected panic inside SQL worker".to_string();
                                let fallback = match meta {
                                    ReqMeta::Test => SqlResponse::TestConnectionResult(Err(err_msg)),
                                    ReqMeta::Patients(req_id) => SqlResponse::PatientsLoaded {
                                        req_id,
                                        full_list: false,
                                        result: Err(err_msg),
                                    },
                                    ReqMeta::Images(req_id, patient_id) => {
                                        SqlResponse::PatientImagesLoaded {
                                            req_id,
                                            patient_id,
                                            result: Err(err_msg),
                                        }
                                    }
                                };
                                let _ = res_tx.send(fallback);
                            }
                        }
                    }
                }
            });

        Self { tx: req_tx, rx: res_rx }
    }

    pub fn send(&self, req: SqlRequest) {
        let _ = self.tx.send(req);
    }

    pub fn try_recv(&self) -> Option<SqlResponse> {
        self.rx.try_recv().ok()
    }
}

fn ensure_conn<'a>(
    cached: &'a mut Option<(String, OdbcConn, SchemaMap)>,
    cfg: &ServerConfig,
) -> Result<(&'a OdbcConn, &'a SchemaMap)> {
    let fp = cfg_fingerprint(cfg);
    let needs_reconnect = match cached {
        Some((old_fp, _, _)) => *old_fp != fp,
        None => true,
    };
    if needs_reconnect {
        *cached = None;
        let conn = OdbcConn::connect(cfg)?;
        let schema = conn.load_schema()?;
        *cached = Some((fp, conn, schema));
    }
    let (_, conn, schema) = cached.as_ref().unwrap();
    Ok((conn, schema))
}

fn handle_sql_request(
    req: SqlRequest,
    cached: &mut Option<(String, OdbcConn, SchemaMap)>,
    progress_tx: Option<&Sender<SqlResponse>>,
) -> Option<SqlResponse> {
    match req {
        SqlRequest::TestConnection { cfg } => {
            *cached = None;
            let result = (|| -> Result<String> {
                let (conn, schema) = ensure_conn(cached, &cfg)?;
                let _ = conn;
                let share_ok = if cfg.images_share_path.trim().is_empty() {
                    false
                } else {
                    Path::new(cfg.images_share_path.trim()).exists()
                };
                let mut table_names: Vec<String> =
                    schema.keys().map(|(_, t)| t.clone()).collect();
                table_names.sort();
                let pat_info = find_patients_table(schema)
                    .map(|((_, t), cols)| {
                        let pk = pick_patient_pk_col(cols).unwrap_or("?");
                        format!("{t}(pk={pk})")
                    })
                    .unwrap_or_else(|| "none".to_string());
                Ok(format!(
                    "Connected to {} / {} ({} tables; Patients={}). Sample: {}. Images folder {}: {}",
                    cfg.address,
                    cfg.database_name,
                    table_names.len(),
                    pat_info,
                    table_names
                        .iter()
                        .take(10)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", "),
                    cfg.images_share_path,
                    if share_ok {
                        "reachable"
                    } else {
                        "NOT reachable"
                    }
                ))
            })()
            .map_err(|e| e.to_string());
            Some(SqlResponse::TestConnectionResult(result))
        }
        SqlRequest::LoadAllPatients {
            req_id,
            cfg,
            search,
            find_by_id,
        } => {
            let full_list = search.trim().is_empty();
            let mut result = ensure_conn(cached, &cfg)
                .and_then(|(conn, schema)| query_patients_with_conn(conn, schema, &search, find_by_id));
            if result.is_err() {
                // Retry once after reconnect in case of a stale SQL connection.
                *cached = None;
                result = ensure_conn(cached, &cfg).and_then(|(conn, schema)| {
                    query_patients_with_conn(conn, schema, &search, find_by_id)
                });
            }
            Some(SqlResponse::PatientsLoaded {
                req_id,
                full_list,
                result: result.map_err(|e| e.to_string()),
            })
        }
        SqlRequest::FetchPatientImages {
            req_id,
            cfg,
            patient,
            default_mm_per_px,
            include_rejected,
        } => {
            let patient_id = patient.id;
            let mut result = ensure_conn(cached, &cfg).and_then(|(conn, schema)| {
                fetch_patient_data_with_conn(
                    conn,
                    schema,
                    &cfg,
                    &patient,
                    default_mm_per_px,
                    include_rejected,
                    progress_tx,
                )
            });
            if result.is_err() {
                *cached = None;
                result = ensure_conn(cached, &cfg).and_then(|(conn, schema)| {
                    fetch_patient_data_with_conn(
                        conn,
                        schema,
                        &cfg,
                        &patient,
                        default_mm_per_px,
                        include_rejected,
                        progress_tx,
                    )
                });
            }
            Some(SqlResponse::PatientImagesLoaded {
                req_id,
                patient_id,
                result: result.map_err(|e| e.to_string()),
            })
        }
    }
}

// ---------- Helpers & Column Pickers ----------

pub fn deterministic_uuid(tag: &str) -> Uuid {
    let mut h1: u64 = 0xcbf29ce484222325;
    let mut h2: u64 = 0x84222325cbf29ce4;
    for &b in tag.as_bytes() {
        h1 ^= b as u64;
        h1 = h1.wrapping_mul(0x100000001b3);
        h2 = h2.wrapping_mul(0x100000001b3);
        h2 ^= b as u64;
    }
    let val = ((h1 as u128) << 64) | (h2 as u128);
    let adjusted = (val & 0xffffffff_ffff_0fff_3fff_ffffffffffff)
        | 0x00000000_0000_4000_8000_000000000000;
    Uuid::from_u128(adjusted)
}

fn pick_col<'a>(cols: &'a [String], candidates: &[&str]) -> Option<&'a str> {
    for cand in candidates {
        if let Some(found) = cols.iter().find(|c| c.eq_ignore_ascii_case(cand)) {
            return Some(found.as_str());
        }
    }
    for cand in candidates {
        let cl = cand.to_ascii_lowercase();
        if let Some(found) = cols.iter().find(|c| c.to_ascii_lowercase().contains(&cl)) {
            return Some(found.as_str());
        }
    }
    None
}

fn is_excluded_non_patient_id(col_lower: &str) -> bool {
    const EXCLUDED: &[&str] = &[
        "provider", "doctor", "dentist", "hygienist", "practice", "office", "facility", "clinic",
        "location", "user", "operator", "carrier", "insur", "employer", "guarantor", "referr",
        "bridge", "template", "mount", "study", "series", "image", "visit", "exam", "species",
        "technique", "archive", "device", "region", "view", "group", "setting", "list",
    ];
    EXCLUDED.iter().any(|tok| col_lower.contains(tok))
}

fn pick_patient_pk_col(cols: &[String]) -> Option<&str> {
    const EXACT: &[&str] = &[
        "OrdID",
        "PatientOrdID",
        "PatOrdID",
        "PatientPK",
        "PKID",
        "PatientID",
        "PatID",
        "Pat_ID",
        "Patient_ID",
        "PersonOrdID",
        "PersonID",
        "RecordID",
        "InternalID",
        "PatientKey",
        "PatientGUID",
        "UID",
        "GUID",
        "ID",
    ];
    for cand in EXACT {
        if let Some(found) = cols.iter().find(|c| c.eq_ignore_ascii_case(cand)) {
            return Some(found.as_str());
        }
    }
    const SUBS: &[&str] = &[
        "patientid",
        "patid",
        "pat_id",
        "patient_id",
        "patientpk",
        "personid",
        "patientguid",
        "pkid",
    ];
    for sub in SUBS {
        if let Some(found) = cols.iter().find(|c| {
            let cl = c.to_ascii_lowercase();
            cl.contains(sub) && !is_excluded_non_patient_id(&cl)
        }) {
            return Some(found.as_str());
        }
    }
    if let Some(found) = cols.iter().find(|c| {
        let cl = c.to_ascii_lowercase();
        (cl.ends_with("id") || cl.ends_with("key") || cl.ends_with("guid"))
            && !is_excluded_non_patient_id(&cl)
    }) {
        return Some(found.as_str());
    }
    cols.first().map(|s| s.as_str())
}

fn pick_patient_chart_col<'a>(cols: &'a [String], fallback_pk: &'a str) -> &'a str {
    const EXACT: &[&str] = &[
        "PatientIDNumber",
        "ChartID",
        "ChartNumber",
        "ChartNo",
        "ExternalID",
        "PMSID",
        "PatNum",
        "PatientNumber",
        "PatientNo",
        "PatientID",
        "PatID",
    ];
    for cand in EXACT {
        if let Some(found) = cols.iter().find(|c| c.eq_ignore_ascii_case(cand)) {
            return found.as_str();
        }
    }
    const SUBS: &[&str] = &[
        "chart",
        "pmsid",
        "externalid",
        "patnum",
        "patientnum",
        "patientno",
        "patientid",
        "patid",
    ];
    for sub in SUBS {
        if let Some(found) = cols.iter().find(|c| {
            let cl = c.to_ascii_lowercase();
            cl.contains(sub) && !is_excluded_non_patient_id(&cl)
        }) {
            return found.as_str();
        }
    }
    fallback_pk
}

fn is_excluded_file_col(col_lower: &str) -> bool {
    const EXCLUDED: &[&str] = &[
        "filesize",
        "filetype",
        "fileformat",
        "filedate",
        "fileext",
        "filecount",
        "pathext",
        "is_",
        "has_",
        "thumbsize",
        "width",
        "height",
    ];
    EXCLUDED.iter().any(|tok| col_lower.contains(tok))
}

fn pick_file_col(cols: &[String]) -> Option<&str> {
    const EXACT: &[&str] = &[
        "FileName",
        "ImageFileName",
        "ImageFile",
        "ImageName",
        "FilePath",
        "ImagePath",
        "ObjectFile",
        "ReferencedFileID",
        "StorageFilePath",
        "StoragePath",
        "FullPath",
        "RelativePath",
        "RelPath",
        "SubPath",
        "ArchivePath",
        "SourceFile",
        "SourcePath",
        "ServerPath",
        "LocalPath",
        "NetPath",
        "SharePath",
        "UNCPath",
        "FileLocation",
        "Location",
        "ImgFile",
        "ImgFileName",
        "ImgPath",
        "ImgName",
        "Fname",
        "MediaFile",
        "DicomFile",
        "URI",
        "URL",
        "File",
        "Path",
    ];
    for cand in EXACT {
        if let Some(found) = cols.iter().find(|c| {
            c.eq_ignore_ascii_case(cand) && !is_excluded_file_col(&c.to_ascii_lowercase())
        }) {
            return Some(found.as_str());
        }
    }
    const SUBS: &[&str] = &[
        "filename",
        "imagefile",
        "imagename",
        "filepath",
        "imagepath",
        "objectfile",
        "referencedfile",
        "storagepath",
        "fullpath",
        "relativepath",
        "uncpath",
        "filelocation",
        "imgfile",
        "imgpath",
        "imgname",
        "mediafile",
        "dicomfile",
    ];
    for sub in SUBS {
        if let Some(found) = cols.iter().find(|c| {
            let cl = c.to_ascii_lowercase();
            cl.contains(sub) && !is_excluded_file_col(&cl)
        }) {
            return Some(found.as_str());
        }
    }
    None
}

fn is_high_confidence_file_col(col: &str) -> bool {
    const HIGH: &[&str] = &[
        "FileName",
        "ImageFile",
        "FilePath",
        "ImagePath",
        "ObjectFile",
        "ReferencedFileID",
    ];
    HIGH.iter().any(|c| col.eq_ignore_ascii_case(c))
}

fn pick_optional_dir_col<'a>(cols: &'a [String], chosen_file_col: &str) -> Option<&'a str> {
    const DIRS: &[&str] = &[
        "FolderPath",
        "Directory",
        "Folder",
        "SubFolder",
        "SubDir",
        "StorageFolder",
        "ArchivePath",
        "FilePath",
        "Path",
    ];
    for cand in DIRS {
        if let Some(found) = cols.iter().find(|c| {
            if c.eq_ignore_ascii_case(chosen_file_col) {
                return false;
            }
            let cl = c.to_ascii_lowercase();
            if cl.contains("size") || cl.contains("type") {
                return false;
            }
            c.eq_ignore_ascii_case(cand)
        }) {
            return Some(found.as_str());
        }
    }
    None
}

fn parse_sql_date(s: &str) -> Option<NaiveDate> {
    let trimmed = s.split_whitespace().next().unwrap_or(s).trim();
    NaiveDate::parse_from_str(trimmed, "%Y-%m-%d")
        .or_else(|_| NaiveDate::parse_from_str(trimmed, "%m/%d/%Y"))
        .or_else(|_| NaiveDate::parse_from_str(trimmed, "%Y%m%d"))
        .or_else(|_| NaiveDate::parse_from_str(trimmed, "%Y/%m/%d"))
        .ok()
}

fn parse_sql_datetime(s: &str) -> Option<DateTime<Utc>> {
    let s = s.trim();
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Some(dt.with_timezone(&Utc));
    }
    for fmt in [
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%d",
        "%Y%m%d%H%M%S",
        "%Y%m%d",
    ] {
        if let Ok(ndt) = NaiveDateTime::parse_from_str(s, fmt) {
            return Some(DateTime::<Utc>::from_naive_utc_and_offset(ndt, Utc));
        }
    }
    parse_sql_date(s).and_then(|d| {
        d.and_hms_opt(12, 0, 0)
            .map(|ndt| DateTime::<Utc>::from_naive_utc_and_offset(ndt, Utc))
    })
}

pub fn test_external_sql(cfg: &ServerConfig) -> Result<String> {
    let mut cached = None;
    match handle_sql_request(SqlRequest::TestConnection { cfg: cfg.clone() }, &mut cached, None) {
        Some(SqlResponse::TestConnectionResult(Ok(msg))) => Ok(msg),
        Some(SqlResponse::TestConnectionResult(Err(e))) => anyhow::bail!("{e}"),
        _ => anyhow::bail!("Unexpected SQL test response"),
    }
}

/// Instant in-memory patient filter supporting `"Last, First"` (including `"Brown,  "`).
pub fn filter_patients_in_memory(all: &[Patient], search: &str, find_by_id: bool) -> Vec<Patient> {
    let trimmed = search.trim();
    if trimmed.is_empty() {
        return all.to_vec();
    }
    let q = trimmed.to_ascii_lowercase();

    let mut prefix: Vec<Patient> = all
        .iter()
        .filter(|p| {
            let last = p.last_name.trim().to_ascii_lowercase();
            let first = p.first_name.trim().to_ascii_lowercase();
            let cid = p.patient_id_number.trim().to_ascii_lowercase();
            let pid = p.pms_id.trim().to_ascii_lowercase();
            if find_by_id {
                cid.starts_with(&q) || pid.starts_with(&q)
            } else if let Some((lq, fq)) = q.split_once(',') {
                let lq = lq.trim();
                let fq = fq.trim();
                (lq.is_empty() || last.starts_with(lq)) && (fq.is_empty() || first.starts_with(fq))
            } else {
                last.starts_with(&q) || cid.starts_with(&q)
            }
        })
        .cloned()
        .collect();

    if prefix.is_empty() {
        prefix = all
            .iter()
            .filter(|p| {
                let last = p.last_name.trim().to_ascii_lowercase();
                let first = p.first_name.trim().to_ascii_lowercase();
                let cid = p.patient_id_number.trim().to_ascii_lowercase();
                let pid = p.pms_id.trim().to_ascii_lowercase();
                if find_by_id {
                    cid.contains(&q) || pid.contains(&q)
                } else if let Some((lq, fq)) = q.split_once(',') {
                    let lq = lq.trim();
                    let fq = fq.trim();
                    (lq.is_empty() || last.contains(lq)) && (fq.is_empty() || first.contains(fq))
                } else {
                    last.contains(&q) || first.contains(&q) || cid.contains(&q)
                }
            })
            .cloned()
            .collect();
    }

    prefix.sort_by(|a, b| {
        if find_by_id {
            a.patient_id_number
                .to_ascii_lowercase()
                .cmp(&b.patient_id_number.to_ascii_lowercase())
        } else {
            a.last_name
                .trim()
                .to_ascii_lowercase()
                .cmp(&b.last_name.trim().to_ascii_lowercase())
                .then_with(|| {
                    a.first_name
                        .trim()
                        .to_ascii_lowercase()
                        .cmp(&b.first_name.trim().to_ascii_lowercase())
                })
        }
    });
    prefix
}

fn patient_search_where_clause(
    pat_pk: &str,
    pat_chart: &str,
    pat_last: &str,
    pat_first: &str,
    search: &str,
    find_by_id: bool,
    prefix_only: bool,
) -> String {
    let trimmed = search.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if find_by_id {
        let q = escape_sql_literal(trimmed);
        let pat = if prefix_only {
            format!("{q}%")
        } else {
            format!("%{q}%")
        };
        return format!(
            "WHERE LTRIM(RTRIM(CAST([{pat_chart}] AS varchar(64)))) LIKE '{pat}' OR LTRIM(RTRIM(CAST([{pat_pk}] AS varchar(64)))) LIKE '{pat}'"
        );
    }
    if let Some((last_q, first_q)) = trimmed.split_once(',') {
        let lq = escape_sql_literal(last_q.trim());
        let fq = escape_sql_literal(first_q.trim());
        let lp = if prefix_only {
            format!("{lq}%")
        } else {
            format!("%{lq}%")
        };
        if fq.is_empty() {
            return format!("WHERE LTRIM(RTRIM([{pat_last}])) LIKE '{lp}'");
        }
        let fp = if prefix_only {
            format!("{fq}%")
        } else {
            format!("%{fq}%")
        };
        return format!(
            "WHERE LTRIM(RTRIM([{pat_last}])) LIKE '{lp}' AND LTRIM(RTRIM([{pat_first}])) LIKE '{fp}'"
        );
    }
    let q = escape_sql_literal(trimmed);
    if prefix_only {
        format!(
            "WHERE LTRIM(RTRIM([{pat_last}])) LIKE '{q}%' OR LTRIM(RTRIM(CAST([{pat_chart}] AS varchar(64)))) LIKE '{q}%'"
        )
    } else {
        format!(
            "WHERE LTRIM(RTRIM([{pat_last}])) LIKE '%{q}%' OR LTRIM(RTRIM([{pat_first}])) LIKE '%{q}%' OR LTRIM(RTRIM(CAST([{pat_chart}] AS varchar(64)))) LIKE '%{q}%'"
        )
    }
}

fn query_patients_with_conn(
    conn: &OdbcConn,
    table_cols: &SchemaMap,
    search: &str,
    find_by_id: bool,
) -> Result<Vec<Patient>> {
    let (pat_key, pat_cols) = find_patients_table(table_cols)
        .context("Could not find a Patients table with FirstName/LastName in SQL database")?;

    let pat_pk = pick_patient_pk_col(pat_cols).context("Patients table has no ID column")?;
    let pat_chart = pick_patient_chart_col(pat_cols, pat_pk);
    let pat_first = pick_col(pat_cols, &["FirstName", "First_Name"]).unwrap();
    let pat_last = pick_col(pat_cols, &["LastName", "Last_Name"]).unwrap();
    let pat_dob = pick_col(pat_cols, &["BirthDate", "DOB", "PatientBirthDate"]);

    let sel_dob = pat_dob
        .map(|c| format!(", CONVERT(varchar(32), [{c}], 23)"))
        .unwrap_or_else(|| ", NULL".to_string());

    let order_by = if find_by_id {
        format!("CAST([{pat_chart}] AS varchar(64))")
    } else {
        format!("[{pat_last}], [{pat_first}]")
    };

    let limit = if search.trim().is_empty() { 25000 } else { 1500 };
    let prefix_where = patient_search_where_clause(
        pat_pk,
        pat_chart,
        pat_last,
        pat_first,
        search,
        find_by_id,
        true,
    );
    let sql = format!(
        "SELECT TOP {limit} CAST([{pat_pk}] AS varchar(64)), CAST([{pat_chart}] AS varchar(64)), [{pat_last}], [{pat_first}]{sel_dob} FROM [{}].[{}] {prefix_where} ORDER BY {order_by}",
        pat_key.0, pat_key.1
    );
    let mut rows = conn.query_rows(&sql)?;

    if rows.is_empty() && !search.trim().is_empty() {
        let contains_where = patient_search_where_clause(
            pat_pk,
            pat_chart,
            pat_last,
            pat_first,
            search,
            find_by_id,
            false,
        );
        let fallback_sql = format!(
            "SELECT TOP 500 CAST([{pat_pk}] AS varchar(64)), CAST([{pat_chart}] AS varchar(64)), [{pat_last}], [{pat_first}]{sel_dob} FROM [{}].[{}] {contains_where} ORDER BY {order_by}",
            pat_key.0, pat_key.1
        );
        rows = conn.query_rows(&fallback_sql)?;
    }

    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        let pk = r.first().and_then(|v| v.clone()).unwrap_or_default();
        if pk.is_empty() {
            continue;
        }
        let chart = r
            .get(1)
            .and_then(|v| v.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| pk.clone());
        let last = r.get(2).and_then(|v| v.clone()).unwrap_or_default();
        let first = r.get(3).and_then(|v| v.clone()).unwrap_or_default();
        let dob = r.get(4).and_then(|v| v.as_deref()).and_then(parse_sql_date);

        let mut pat = Patient::new(chart, first, last);
        pat.id = deterministic_uuid(&format!("sql_pat_{pk}"));
        pat.pms_id = pk;
        pat.dob = dob;
        out.push(pat);
    }
    Ok(out)
}

/// Synchronous wrapper (used by tests or external callers); UI uses `SqlWorker`.
#[allow(dead_code)]
pub fn query_patients_live(
    cfg: &ServerConfig,
    search: &str,
    find_by_id: bool,
) -> Result<Vec<Patient>> {
    let conn = OdbcConn::connect(cfg)?;
    let schema = conn.load_schema()?;
    query_patients_with_conn(&conn, &schema, search, find_by_id)
}

/// Fetches a single patient's studies, saved template associations, and UNC image paths live from SQL Server.
/// Nothing is written to local SQLite or copied to local disk.
#[allow(dead_code)]
pub fn fetch_patient_data_live(
    cfg: &ServerConfig,
    patient: &Patient,
    default_mm_per_px: f64,
    include_rejected: bool,
) -> Result<(Vec<Study>, Vec<(Study, Vec<XrayImage>)>, String, String)> {
    let conn = OdbcConn::connect(cfg)?;
    let schema = conn.load_schema()?;
    fetch_patient_data_with_conn(
        &conn,
        &schema,
        cfg,
        patient,
        default_mm_per_px,
        include_rejected,
        None,
    )
}

fn pick_patient_fk_col(cols: &[String]) -> Option<&str> {
    const EXACT: &[&str] = &[
        "PatientOrdID",
        "PatOrdID",
        "FKPatientOrdID",
        "Patient_OrdID",
        "PatientID",
        "FKPatientID",
        "FK_PatientID",
        "Patient_ID",
        "PatientPK",
        "PatientFK",
        "FK_Patient",
        "PatID",
        "Pat_ID",
        "PatPK",
        "PatFK",
        "PersonOrdID",
        "PersonID",
        "ChartID",
        "PMSID",
        "PatientGUID",
    ];
    for cand in EXACT {
        if let Some(found) = cols.iter().find(|c| c.eq_ignore_ascii_case(cand)) {
            return Some(found.as_str());
        }
    }
    cols.iter()
        .find(|c| {
            let cl = c.to_ascii_lowercase();
            !is_excluded_non_patient_id(&cl)
                && (cl.starts_with("patient")
                    || cl.starts_with("fkpatient")
                    || cl.starts_with("fk_patient")
                    || cl.starts_with("patord")
                    || cl == "pat_ordid")
                && (cl.ends_with("ordid")
                    || cl.ends_with("id")
                    || cl.ends_with("pk")
                    || cl.ends_with("fk")
                    || cl.ends_with("key")
                    || cl.ends_with("guid"))
        })
        .map(|s| s.as_str())
}

fn pick_parent_pk<'a>(pcols: &'a [String], fk_cands: &[&str]) -> Option<&'a str> {
    pick_col(pcols, fk_cands).or_else(|| {
        pcols
            .iter()
            .find(|c| {
                c.eq_ignore_ascii_case("OrdID")
                    || c.eq_ignore_ascii_case("ID")
                    || c.eq_ignore_ascii_case("PKID")
            })
            .map(|s| s.as_str())
    })
}

fn classify_pat_key_kind(fk_col: &str) -> PatKeyKind {
    let cl = fk_col.to_ascii_lowercase();
    if cl.contains("ordid") || cl.contains("pk") || cl.contains("guid") {
        PatKeyKind::OrdKey
    } else if cl.contains("chart") || cl.contains("pms") || cl.contains("num") {
        PatKeyKind::ChartKey
    } else {
        PatKeyKind::Either
    }
}

fn format_relevant_schema_tables(tables_sorted: &[(&(String, String), &Vec<String>)]) -> String {
    const HINTS: &[&str] = &[
        "image", "img", "pat", "stud", "exam", "series", "mount", "template", "hole", "file",
        "media", "photo", "thumb", "visit",
    ];
    let mut relevant: Vec<String> = tables_sorted
        .iter()
        .filter(|((_, t), _)| {
            let tl = t.to_ascii_lowercase();
            HINTS.iter().any(|h| tl.contains(h))
        })
        .take(10)
        .map(|((_, t), cols)| {
            format!(
                "{t}({})",
                cols.iter().take(10).cloned().collect::<Vec<_>>().join(",")
            )
        })
        .collect();
    if relevant.is_empty() {
        relevant = tables_sorted
            .iter()
            .take(10)
            .map(|((_, t), cols)| {
                format!(
                    "{t}({})",
                    cols.iter().take(10).cloned().collect::<Vec<_>>().join(",")
                )
            })
            .collect();
    }
    relevant.join("; ")
}

fn filter_keys_for_column(keys: &[String], col_name: &str) -> Vec<String> {
    let cl = col_name.to_ascii_lowercase();
    let is_ord = cl.contains("ordid");
    let is_guid = cl.contains("guid");
    keys.iter()
        .filter(|k| {
            let s = k.trim();
            if s.is_empty() {
                return false;
            }
            if is_ord {
                s.chars().all(|c| c.is_ascii_digit())
            } else if is_guid {
                s.contains('-') && s.len() >= 32
            } else {
                true
            }
        })
        .cloned()
        .collect()
}

fn emit_progress(tx: Option<&Sender<SqlResponse>>, msg: impl Into<String>) {
    if let Some(sender) = tx {
        let _ = sender.send(SqlResponse::Progress(msg.into()));
    }
}

fn unc_host_prefix(path: &Path) -> Option<String> {
    let s = path.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\") {
        let host = rest.split(['\\', '/']).next().unwrap_or("");
        if !host.is_empty() {
            return Some(format!(r"\\{}", host.to_ascii_lowercase()));
        }
    }
    None
}

fn is_safe_unc_path_for_root(candidate: &Path, share_root: &Path) -> bool {
    match (unc_host_prefix(candidate), unc_host_prefix(share_root)) {
        (Some(ch), Some(sh)) => ch == sh,
        (Some(_), None) => false,
        (None, _) => true,
    }
}

fn query_extra_locator_cols(
    conn: &OdbcConn,
    cand: &ImageTableCandidate,
    in_list: &str,
) -> (Vec<String>, HashMap<String, Vec<(String, String)>>) {
    let mut map: HashMap<String, Vec<(String, String)>> = HashMap::new();
    let sc = escape_sql_literal(&cand.schema);
    let tb = escape_sql_literal(&cand.table);
    let meta_sql = format!(
        "SELECT COLUMN_NAME, DATA_TYPE FROM INFORMATION_SCHEMA.COLUMNS WHERE TABLE_SCHEMA = '{sc}' AND TABLE_NAME = '{tb}' ORDER BY ORDINAL_POSITION"
    );
    let Ok(meta_rows) = conn.query_rows(&meta_sql) else {
        return (Vec::new(), map);
    };

    const SKIP_COLS: &[&str] = &[
        "teeth",
        "toothnumber",
        "tooth",
        "toothno",
        "comments",
        "notes",
        "entrytext",
        "annotation",
        "annotations",
        "memo",
        "description",
    ];
    let mut all_table_cols = Vec::new();
    let mut extra_cols = Vec::new();
    for r in meta_rows {
        let Some(Some(col_name)) = r.first() else {
            continue;
        };
        let dtype = r
            .get(1)
            .and_then(|v| v.as_deref())
            .unwrap_or("")
            .to_ascii_lowercase();
        all_table_cols.push(format!("{col_name}:{dtype}"));
        let is_text = matches!(
            dtype.as_str(),
            "varchar" | "nvarchar" | "char" | "nchar" | "uniqueidentifier"
        );
        if !is_text {
            continue;
        }
        let cl = col_name.to_ascii_lowercase();
        if SKIP_COLS.iter().any(|s| cl == *s) {
            continue;
        }
        if extra_cols.len() < 10 {
            extra_cols.push(col_name.clone());
        }
    }

    if extra_cols.is_empty() {
        return (all_table_cols, map);
    }

    let sel_extra = extra_cols
        .iter()
        .map(|c| format!("CAST(i.[{c}] AS nvarchar(512))"))
        .collect::<Vec<_>>()
        .join(", ");
    let qsql = match &cand.join_spec {
        JoinSpec::Direct => format!(
            "SELECT TOP 500 CAST(i.[{}] AS varchar(64)), {sel_extra} FROM [{}].[{}] i WHERE i.[{}] IN ({in_list})",
            cand.pk_col, cand.schema, cand.table, cand.pat_filter_col
        ),
        JoinSpec::OneHop {
            parent_schema,
            parent_table,
            child_fk,
            parent_pk,
            parent_pat_col,
            ..
        } => format!(
            "SELECT TOP 500 CAST(i.[{}] AS varchar(64)), {sel_extra} FROM [{}].[{}] i INNER JOIN [{}].[{}] p ON i.[{child_fk}] = p.[{parent_pk}] WHERE p.[{parent_pat_col}] IN ({in_list})",
            cand.pk_col, cand.schema, cand.table, parent_schema, parent_table
        ),
        JoinSpec::TwoHop {
            mid_schema,
            mid_table,
            child_fk,
            mid_pk,
            mid_study_fk,
            top_schema,
            top_table,
            top_pk,
            top_pat_col,
            ..
        } => format!(
            "SELECT TOP 500 CAST(i.[{}] AS varchar(64)), {sel_extra} FROM [{}].[{}] i INNER JOIN [{}].[{}] m ON i.[{child_fk}] = m.[{mid_pk}] INNER JOIN [{}].[{}] s ON m.[{mid_study_fk}] = s.[{top_pk}] WHERE s.[{top_pat_col}] IN ({in_list})",
            cand.pk_col, cand.schema, cand.table, mid_schema, mid_table, top_schema, top_table
        ),
    };

    if let Ok(erows) = conn.query_rows(&qsql) {
        for r in erows {
            let Some(Some(ipk)) = r.first() else {
                continue;
            };
            let mut pairs = Vec::new();
            for (idx, col_name) in extra_cols.iter().enumerate() {
                if let Some(Some(val)) = r.get(idx + 1) {
                    let v = val.trim();
                    if !v.is_empty() {
                        pairs.push((col_name.clone(), v.to_string()));
                    }
                }
            }
            map.insert(ipk.clone(), pairs);
        }
    }
    (all_table_cols, map)
}

fn fetch_patient_data_with_conn(
    conn: &OdbcConn,
    table_cols: &SchemaMap,
    cfg: &ServerConfig,
    patient: &Patient,
    default_mm_per_px: f64,
    include_rejected: bool,
    progress_tx: Option<&Sender<SqlResponse>>,
) -> Result<(Vec<Study>, Vec<(Study, Vec<XrayImage>)>, String, String)> {
    let mut ord_keys: Vec<String> = Vec::new();
    let mut chart_keys: Vec<String> = Vec::new();
    let push_unique = |list: &mut Vec<String>, val: &str| {
        let s = val.trim();
        if !s.is_empty() && !list.iter().any(|k| k.eq_ignore_ascii_case(s)) {
            list.push(s.to_string());
        }
    };

    push_unique(&mut chart_keys, &patient.patient_id_number);

    if let Some((pat_key, pat_cols)) = find_patients_table(table_cols) {
        let pat_pk = pick_patient_pk_col(pat_cols).unwrap_or("OrdID");
        let pat_chart = pick_patient_chart_col(pat_cols, pat_pk);
        if !pat_pk.eq_ignore_ascii_case(pat_chart) {
            push_unique(&mut ord_keys, &patient.pms_id);
        }

        let id_cols: Vec<&String> = pat_cols
            .iter()
            .filter(|c| {
                let cl = c.to_ascii_lowercase();
                !is_excluded_non_patient_id(&cl)
                    && (cl.contains("id")
                        || cl.contains("guid")
                        || cl.contains("key")
                        || cl.contains("chart")
                        || cl.contains("pms")
                        || cl.ends_with("no")
                        || cl.ends_with("num")
                        || cl.contains("folder"))
            })
            .take(12)
            .collect();
        let seek_clause = if !patient.pms_id.trim().is_empty() {
            let valid = filter_keys_for_column(&[patient.pms_id.trim().to_string()], pat_pk);
            valid
                .first()
                .map(|k| format!("[{pat_pk}] = '{}'", escape_sql_literal(k)))
        } else if !patient.patient_id_number.trim().is_empty() {
            let valid =
                filter_keys_for_column(&[patient.patient_id_number.trim().to_string()], pat_chart);
            valid
                .first()
                .map(|k| format!("[{pat_chart}] = '{}'", escape_sql_literal(k)))
        } else {
            None
        };
        if let (false, Some(where_eq)) = (id_cols.is_empty(), seek_clause) {
            let sel = id_cols
                .iter()
                .map(|c| format!("CAST([{c}] AS varchar(64))"))
                .collect::<Vec<_>>()
                .join(", ");
            let psql = format!(
                "SELECT TOP 1 {sel} FROM [{}].[{}] WHERE {where_eq}",
                pat_key.0, pat_key.1
            );
            if let Ok(prows) = conn.query_rows(&psql) {
                if let Some(row) = prows.first() {
                    for (col_name, val_opt) in id_cols.iter().zip(row.iter()) {
                        let Some(val) = val_opt.as_deref() else {
                            continue;
                        };
                        let s = val.trim();
                        if s.is_empty() || s == "0" {
                            continue;
                        }
                        let cl = col_name.to_ascii_lowercase();
                        if cl.contains("ordid")
                            || cl.ends_with("pk")
                            || cl.ends_with("pkid")
                            || cl.contains("guid")
                        {
                            push_unique(&mut ord_keys, s);
                        } else if cl.contains("chart")
                            || cl.contains("pms")
                            || cl.contains("patientid")
                            || cl.ends_with("patid")
                            || cl.ends_with("num")
                            || cl.ends_with("no")
                        {
                            push_unique(&mut chart_keys, s);
                        }
                    }
                }
            }
        }
    } else {
        push_unique(&mut ord_keys, &patient.pms_id);
    }

    if ord_keys.is_empty() {
        ord_keys = chart_keys.clone();
    }
    if chart_keys.is_empty() {
        chart_keys = ord_keys.clone();
    }

    let mut all_keys: Vec<String> = Vec::new();
    for k in ord_keys.iter().chain(chart_keys.iter()) {
        push_unique(&mut all_keys, k);
    }

    let mut tables_sorted: Vec<(&(String, String), &Vec<String>)> = table_cols.iter().collect();
    tables_sorted.sort_by(|((_, a), _), ((_, b), _)| a.cmp(b));

    let mut candidates = build_image_table_candidates(&tables_sorted);
    if candidates.is_empty() {
        anyhow::bail!(
            "No image table matched in {}. Relevant tables: {}",
            cfg.database_name,
            format_relevant_schema_tables(&tables_sorted)
        );
    }

    emit_progress(progress_tx, "Querying SQL image records...");
    let mut rows: Vec<Vec<Option<String>>> = Vec::new();
    let mut winning_cand: Option<ImageTableCandidate> = None;
    let mut winning_in_list: String = String::new();
    let mut tried_traces: Vec<String> = Vec::new();
    let mut last_err: Option<String> = None;

    for cand in candidates.drain(..) {
        let filter_col_name = cand
            .pat_filter_col
            .rsplit('.')
            .next()
            .unwrap_or(&cand.pat_filter_col);
        let key_lists: Vec<(&str, Vec<String>)> = match cand.key_kind {
            PatKeyKind::OrdKey => {
                vec![("ord", filter_keys_for_column(&ord_keys, filter_col_name))]
            }
            PatKeyKind::ChartKey => {
                vec![("chart", filter_keys_for_column(&chart_keys, filter_col_name))]
            }
            PatKeyKind::Either => {
                let c_keys = filter_keys_for_column(&chart_keys, filter_col_name);
                let o_keys = filter_keys_for_column(&ord_keys, filter_col_name);
                if c_keys == o_keys {
                    vec![("id", c_keys)]
                } else {
                    vec![("chart", c_keys), ("ord", o_keys)]
                }
            }
        };

        for (tag, keys) in key_lists {
            if keys.is_empty() {
                continue;
            }
            let in_list = sql_in_list(&keys);
            let img_sql = build_image_select_sql(&cand, &in_list);
            match conn.query_rows(&img_sql) {
                Ok(found) => {
                    tried_traces.push(format!(
                        "{}.{}[{}]={}",
                        cand.table,
                        cand.pat_filter_col,
                        tag,
                        found.len()
                    ));
                    if !found.is_empty() {
                        rows = found;
                        winning_in_list = in_list;
                        winning_cand = Some(cand);
                        break;
                    }
                }
                Err(e) => {
                    let err_msg = e.to_string();
                    tried_traces.push(format!(
                        "{}.{}[{}(err)]",
                        cand.table, cand.pat_filter_col, tag
                    ));
                    last_err = Some(err_msg);
                }
            }
        }
        if !rows.is_empty() {
            break;
        }
    }

    // Only query MountHoles / Mounts / Archive / BodyViews / Extra Locator Cols scoped to returned rows!
    let mut hole_by_img_id: HashMap<String, (String, i32)> = HashMap::new();
    let mut mount_names_by_id: HashMap<String, String> = HashMap::new();
    let mut archive_roots: HashMap<String, PathBuf> = HashMap::new();
    let mut body_view_names: HashMap<String, String> = HashMap::new();
    let mut winning_cols_diag: Vec<String> = Vec::new();
    let mut extra_locators_by_ipk: HashMap<String, Vec<(String, String)>> = HashMap::new();

    if !rows.is_empty() {
        if let Some(ref wc) = winning_cand {
            let (cols_meta, extras) = query_extra_locator_cols(conn, wc, &winning_in_list);
            winning_cols_diag = cols_meta;
            extra_locators_by_ipk = extras;
        }

        emit_progress(
            progress_tx,
            format!("Matching mount templates for {} image(s)...", rows.len()),
        );

        let mut img_ids: Vec<String> = Vec::new();
        let mut mount_ids: Vec<String> = Vec::new();
        let mut archive_ids: Vec<String> = Vec::new();
        let mut has_numeric_body = false;
        for (idx, r) in rows.iter().enumerate() {
            let ipk = r
                .first()
                .and_then(|v| v.clone())
                .unwrap_or_else(|| idx.to_string());
            push_unique(&mut img_ids, &ipk);
            if let Some(Some(bp)) = r.get(4) {
                let b = bp.trim();
                if !b.is_empty() && b.chars().all(|c| c.is_ascii_digit()) {
                    has_numeric_body = true;
                }
            }
            if let Some(Some(mid)) = r.get(5) {
                let m = mid.trim();
                if !m.is_empty() && m != "0" {
                    push_unique(&mut mount_ids, m);
                }
            }
            if let Some(Some(aid)) = r.get(11) {
                let a = aid.trim();
                if !a.is_empty() && a != "0" {
                    push_unique(&mut archive_ids, a);
                }
            }
        }

        if has_numeric_body {
            let body_tbl = tables_sorted
                .iter()
                .find(|((_, t), cols)| {
                    let tl = t.to_ascii_lowercase();
                    tl.contains("bodyview")
                        && pick_col(cols, &["ViewID", "OrdID", "ID"]).is_some()
                        && pick_col(cols, &["DisplayName", "Name"]).is_some()
                })
                .or_else(|| {
                    tables_sorted.iter().find(|((_, t), cols)| {
                        let tl = t.to_ascii_lowercase();
                        tl.contains("anatomicalregion")
                            && pick_col(cols, &["ViewID", "OrdID", "ID"]).is_some()
                            && pick_col(cols, &["DisplayName", "Name"]).is_some()
                    })
                });
            if let Some((b_key, b_cols)) = body_tbl {
                if let (Some(bpk), Some(bname)) = (
                    pick_col(b_cols, &["ViewID", "OrdID", "ID"]),
                    pick_col(b_cols, &["DisplayName", "Name"]),
                ) {
                    let bsql = format!(
                        "SELECT TOP 500 CAST([{bpk}] AS varchar(64)), CAST([{bname}] AS varchar(128)) FROM [{}].[{}]",
                        b_key.0, b_key.1
                    );
                    if let Ok(brows) = conn.query_rows(&bsql) {
                        for r in brows {
                            if let (Some(Some(id)), Some(Some(nm))) = (r.first(), r.get(1)) {
                                let nm_t = nm.trim();
                                if !nm_t.is_empty() {
                                    body_view_names.insert(id.clone(), nm_t.to_string());
                                }
                            }
                        }
                    }
                }
            }
        }

        // Scoped MountHoles / MountImages lookup (index seek on returned ImageOrdID/ImageID list)
        if !img_ids.is_empty() {
            if let Some((h_key, h_cols)) = tables_sorted.iter().find(|((_, t), cols)| {
                let tl = t.to_ascii_lowercase();
                (tl.contains("hole")
                    || tl.contains("mountimage")
                    || tl.contains("mounted")
                    || tl.contains("mountslot")
                    || tl.contains("mountitem"))
                    && pick_col(cols, &["ImageOrdID", "ImgOrdID", "ImageID", "FKImageID"]).is_some()
                    && pick_col(cols, &["MountOrdID", "MountID", "FKMountID"]).is_some()
            }) {
                if let (Some(h_img), Some(h_mnt), Some(h_idx)) = (
                    pick_col(h_cols, &["ImageOrdID", "ImgOrdID", "ImageID", "FKImageID"]),
                    pick_col(h_cols, &["MountOrdID", "MountID", "FKMountID"]),
                    pick_col(
                        h_cols,
                        &[
                            "HoleIndex",
                            "HoleNumber",
                            "Hole",
                            "SlotIndex",
                            "Position",
                            "OrderIndex",
                        ],
                    ),
                ) {
                    let valid_imgs = filter_keys_for_column(&img_ids, h_img);
                    if !valid_imgs.is_empty() {
                        let img_in = sql_in_list(&valid_imgs);
                        let hsql = format!(
                            "SELECT TOP 1000 CAST([{h_img}] AS varchar(64)), CAST([{h_mnt}] AS varchar(64)), CAST([{h_idx}] AS varchar(16)) FROM [{}].[{}] WHERE [{h_img}] IN ({img_in})",
                            h_key.0, h_key.1
                        );
                        if let Ok(hrows) = conn.query_rows(&hsql) {
                            for r in hrows {
                                if let (Some(Some(iid)), Some(Some(mid)), Some(Some(hstr))) =
                                    (r.first(), r.get(1), r.get(2))
                                {
                                    if let Ok(idx) = hstr.trim().parse::<i32>() {
                                        hole_by_img_id.insert(iid.clone(), (mid.clone(), idx));
                                        let m = mid.trim();
                                        if !m.is_empty() && m != "0" {
                                            push_unique(&mut mount_ids, m);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // Scoped Mount / Study lookup (index seek on returned MountOrdID/MountID list)
        if !mount_ids.is_empty() {
            if let Some((m_key, m_cols)) = tables_sorted.iter().find(|((_, t), cols)| {
                let tl = t.to_ascii_lowercase();
                (tl.contains("mount") || tl == "studies" || tl == "study" || tl.contains("template"))
                    && !tl.contains("hole")
                    && pick_col(
                        cols,
                        &["OrdID", "MountOrdID", "MountID", "StudyID", "ID", "PKID"],
                    )
                    .is_some()
                    && pick_col(
                        cols,
                        &[
                            "DisplayName",
                            "MountName",
                            "TemplateName",
                            "Name",
                            "Description",
                            "StudyDescription",
                        ],
                    )
                    .is_some()
            }) {
                if let (Some(mpk), Some(mname)) = (
                    pick_col(
                        m_cols,
                        &["OrdID", "MountOrdID", "MountID", "StudyID", "ID", "PKID"],
                    ),
                    pick_col(
                        m_cols,
                        &[
                            "DisplayName",
                            "MountName",
                            "TemplateName",
                            "Name",
                            "Description",
                            "StudyDescription",
                        ],
                    ),
                ) {
                    let valid_mnts = filter_keys_for_column(&mount_ids, mpk);
                    if !valid_mnts.is_empty() {
                        let mnt_in = sql_in_list(&valid_mnts);
                        let msql = format!(
                            "SELECT TOP 500 CAST([{mpk}] AS varchar(64)), CAST([{mname}] AS varchar(128)) FROM [{}].[{}] WHERE [{mpk}] IN ({mnt_in})",
                            m_key.0, m_key.1
                        );
                        if let Ok(mrows) = conn.query_rows(&msql) {
                            for r in mrows {
                                if let (Some(Some(id)), Some(Some(nm))) = (r.first(), r.get(1)) {
                                    if !nm.trim().is_empty() {
                                        mount_names_by_id.insert(id.clone(), nm.trim().to_string());
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // Only query Archive table when at least one returned row references a non-zero ArchiveOrdID
        if !archive_ids.is_empty() {
            if let Some((a_key, a_cols)) = tables_sorted.iter().find(|((_, t), cols)| {
                t.eq_ignore_ascii_case("archive")
                    && pick_col(cols, &["OrdID", "ArchiveOrdID", "ArchiveID", "ID"]).is_some()
                    && pick_col(cols, &["ArchivePath", "Path", "RootPath"]).is_some()
            }) {
                if let (Some(apk), Some(apath)) = (
                    pick_col(a_cols, &["OrdID", "ArchiveOrdID", "ArchiveID", "ID"]),
                    pick_col(a_cols, &["ArchivePath", "Path", "RootPath"]),
                ) {
                    let asql = format!(
                        "SELECT TOP 100 CAST([{apk}] AS varchar(64)), CAST([{apath}] AS nvarchar(512)) FROM [{}].[{}]",
                        a_key.0, a_key.1
                    );
                    if let Ok(arows) = conn.query_rows(&asql) {
                        for r in arows {
                            if let (Some(Some(id)), Some(Some(p))) = (r.first(), r.get(1)) {
                                let pt = p.trim();
                                if !pt.is_empty() {
                                    archive_roots.insert(id.clone(), PathBuf::from(pt));
                                }
                            }
                        }
                    }
                }
            }
        }

        emit_progress(
            progress_tx,
            format!("Locating {} image file(s) on server share...", rows.len()),
        );
    }

    let pat_lookup = ord_keys
        .first()
        .or_else(|| chart_keys.first())
        .cloned()
        .unwrap_or_default();
    let share_root = PathBuf::from(cfg.images_share_path.trim());

    // Collect exam dates, image OrdIDs, and &t-tokens from all rows to discover matching share folders once
    let mut exam_dates: Vec<DateTime<Utc>> = Vec::new();
    let mut extra_folder_tokens: Vec<String> = Vec::new();
    let mut all_image_ord_ids: Vec<String> = Vec::new();
    for (idx, r) in rows.iter().enumerate() {
        if let Some(dt) = r.get(2).and_then(|v| v.as_deref()).and_then(parse_sql_datetime) {
            if !exam_dates
                .iter()
                .any(|d| d.format("%Y-%m-%d").to_string() == dt.format("%Y-%m-%d").to_string())
            {
                exam_dates.push(dt);
            }
        }
        let ipk = r
            .first()
            .and_then(|v| v.clone())
            .unwrap_or_else(|| idx.to_string());
        push_unique(&mut all_image_ord_ids, &ipk);
        if let Some(fp) = r.get(1).and_then(|v| v.as_deref()) {
            collect_amp_t_tokens(fp, &mut extra_folder_tokens);
        }
        if let Some(extras) = extra_locators_by_ipk.get(&ipk) {
            for (_, v) in extras {
                collect_amp_t_tokens(v, &mut extra_folder_tokens);
            }
        }
    }

    let mut unc_idx_cache: Option<UncPatientIndex> = None;
    let mut arch_idx_caches: HashMap<String, Option<UncPatientIndex>> = HashMap::new();
    let mut unresolved_count = 0usize;
    let mut first_row_debug = String::new();

    struct PendingRow {
        ipk: String,
        raw_file: String,
        resolved_path: PathBuf,
        is_file: bool,
        is_mount_record: bool,
        dt: DateTime<Utc>,
        date_key: String,
        tooth: String,
        body_part: String,
        mount_fk: String,
        direct_tpl: String,
        hole_idx: Option<i32>,
        rej_flag: bool,
        flip_h: bool,
        flip_v: bool,
        rotation_deg: u16,
        pixel_spacing_mm: f64,
    }
    let mut pending: Vec<PendingRow> = Vec::new();

    for (idx, r) in rows.iter().enumerate() {
        let ipk = r
            .first()
            .and_then(|v| v.clone())
            .unwrap_or_else(|| idx.to_string());
        let del_flag = r
            .get(12)
            .and_then(|v| v.as_deref())
            .is_some_and(|s| {
                let t = s.trim();
                t == "1" || t.eq_ignore_ascii_case("true")
            });
        if del_flag {
            continue;
        }

        let file_part = r.get(1).and_then(|v| v.clone()).unwrap_or_default();
        let dir_part = r.get(9).and_then(|v| v.clone()).unwrap_or_default();
        let mut raw_file = combine_dir_and_file(&dir_part, &file_part);
        let ext_part = r
            .get(10)
            .and_then(|v| v.as_deref())
            .unwrap_or("")
            .trim()
            .trim_start_matches('.');
        if !raw_file.is_empty()
            && !ext_part.is_empty()
            && !raw_file
                .to_ascii_lowercase()
                .ends_with(&format!(".{}", ext_part.to_ascii_lowercase()))
        {
            raw_file = format!("{raw_file}.{ext_part}");
        }
        let archive_fk_owned = clean_fk_id(r.get(11).and_then(|v| v.as_deref()).unwrap_or(""));
        let archive_fk = archive_fk_owned.as_str();

        let rej_flag = r
            .get(8)
            .and_then(|v| v.as_deref())
            .is_some_and(|s| {
                let t = s.trim();
                t == "1"
                    || t.eq_ignore_ascii_case("true")
                    || t.parse::<i64>().is_ok_and(|n| n > 0)
            });
        if rej_flag && !include_rejected {
            continue;
        }

        let flip_h = r
            .get(13)
            .and_then(|v| v.as_deref())
            .is_some_and(|s| {
                let t = s.trim();
                t == "1" || t.eq_ignore_ascii_case("true")
            });
        let flip_v = r
            .get(14)
            .and_then(|v| v.as_deref())
            .is_some_and(|s| {
                let t = s.trim();
                t == "1" || t.eq_ignore_ascii_case("true")
            });
        let rotation_deg = r
            .get(15)
            .and_then(|v| v.as_deref())
            .and_then(|s| s.trim().parse::<i32>().ok())
            .map(|deg| (((deg.rem_euclid(360) + 45) / 90 * 90) % 360) as u16)
            .unwrap_or(0);
        let pixel_spacing_mm = r
            .get(16)
            .and_then(|v| v.as_deref())
            .and_then(|s| s.trim().parse::<f64>().ok())
            .map(|cal| {
                if (0.001..=1.0).contains(&cal) {
                    cal
                } else if (5.0..=200.0).contains(&cal) {
                    // Pixels per mm
                    1.0 / cal
                } else if cal > 200.0 && cal <= 5000.0 {
                    // DPI (pixels per inch)
                    25.4 / cal
                } else {
                    default_mm_per_px
                }
            })
            .unwrap_or(default_mm_per_px);

        let dt = r
            .get(2)
            .and_then(|v| v.as_deref())
            .and_then(parse_sql_datetime)
            .unwrap_or_else(Utc::now);
        let date_key = dt.format("%Y-%m-%d").to_string();

        let raw_tooth = r.get(3).and_then(|v| v.clone()).unwrap_or_default();
        let tooth = decode_tooth_value(&raw_tooth);
        let raw_body = r.get(4).and_then(|v| v.clone()).unwrap_or_default();
        let body_part = if !raw_body.is_empty() && raw_body.chars().all(|c| c.is_ascii_digit()) {
            body_view_names
                .get(raw_body.trim())
                .filter(|nm| {
                    !nm.eq_ignore_ascii_case("none") && !nm.eq_ignore_ascii_case("unknown")
                })
                .cloned()
                .unwrap_or_default()
        } else {
            raw_body
        };

        let mut mount_fk = clean_fk_id(r.get(5).and_then(|v| v.as_deref()).unwrap_or(""));
        let direct_tpl = r.get(6).and_then(|v| v.clone()).unwrap_or_default();
        let mut hole_idx = r
            .get(7)
            .and_then(|v| v.as_deref())
            .and_then(|s| s.trim().parse::<i32>().ok());

        if let Some((hole_mid, h_idx)) = hole_by_img_id.get(&ipk) {
            if mount_fk.is_empty() {
                mount_fk = hole_mid.clone();
            }
            if hole_idx.is_none() {
                hole_idx = Some(*h_idx);
            }
        }

        let extra_vals = extra_locators_by_ipk.get(&ipk).map(|v| v.as_slice()).unwrap_or(&[]);
        let row_cands = build_row_locator_candidates(&raw_file, ext_part, extra_vals, &ipk);
        if row_cands.is_empty() {
            continue;
        }
        let display_raw = if raw_file.is_empty() {
            row_cands[0].clone()
        } else {
            raw_file.clone()
        };

        let mut resolved_path = PathBuf::new();
        let mut is_file = false;
        let mut is_mount_record = false;

        let try_direct_ord =
            raw_file.is_empty() || raw_file.trim().eq_ignore_ascii_case(ipk.trim());
        if try_direct_ord {
            match probe_direct_ord_file(&share_root, &ipk) {
                DirectOrdProbe::ImageFile(p) => {
                    resolved_path = p;
                    is_file = true;
                }
                DirectOrdProbe::MountContainer => {
                    resolved_path = share_root.join(format!("img{}.mnt", ipk.trim()));
                    is_mount_record = true;
                }
                DirectOrdProbe::NotFound => {}
            }
        }

        if !is_file && !is_mount_record {
            resolved_path = resolve_row_image_path(
                &share_root,
                &row_cands,
                &ipk,
                &all_keys,
                &all_image_ord_ids,
                &patient.last_name,
                &exam_dates,
                &extra_folder_tokens,
                &mut unc_idx_cache,
            );
            if !resolved_path.is_file() && !archive_fk.is_empty() {
                if let Some(arch_root) = archive_roots.get(archive_fk) {
                    if is_safe_unc_path_for_root(arch_root, &share_root) {
                        let cache_slot =
                            arch_idx_caches.entry(archive_fk.to_string()).or_insert(None);
                        let cand_arch = resolve_row_image_path(
                            arch_root,
                            &row_cands,
                            &ipk,
                            &all_keys,
                            &all_image_ord_ids,
                            &patient.last_name,
                            &exam_dates,
                            &extra_folder_tokens,
                            cache_slot,
                        );
                        if cand_arch.is_file() {
                            resolved_path = cand_arch;
                        }
                    }
                }
            }

            if resolved_path.is_file() {
                let ext_lc = resolved_path
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if ext_lc == "mnt" {
                    is_mount_record = true;
                    is_file = false;
                } else if is_non_image_ext(&resolved_path) {
                    is_file = false;
                } else {
                    is_file = true;
                }
            }
        }

        if !is_file && !is_mount_record {
            unresolved_count += 1;
            if first_row_debug.is_empty() {
                let extra_str = extra_vals
                    .iter()
                    .map(|(k, v)| format!("{k}={v}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                first_row_debug = format!(
                    "ipk={ipk}, file_col={raw_file}, dir_col={dir_part}, ext={ext_part}, archive={archive_fk}, resolved={} | extra={{{extra_str}}}",
                    resolved_path.display()
                );
            }
        }

        pending.push(PendingRow {
            ipk,
            raw_file: display_raw,
            resolved_path,
            is_file,
            is_mount_record,
            dt,
            date_key,
            tooth,
            body_part,
            mount_fk,
            direct_tpl,
            hole_idx,
            rej_flag,
            flip_h,
            flip_v,
            rotation_deg,
            pixel_spacing_mm,
        });
    }

    // Propagate non-file / .mnt Mount header template names (e.g. "4 BW 2 PA") to child MountOrdID & same-date siblings
    let mut header_tpl_by_date: HashMap<String, String> = HashMap::new();
    let mut real_files_by_date: HashMap<String, usize> = HashMap::new();
    for pr in &pending {
        if pr.is_file {
            *real_files_by_date.entry(pr.date_key.clone()).or_insert(0) += 1;
        } else if (pr.is_mount_record || !pr.is_file) && !pr.direct_tpl.trim().is_empty() {
            let nm = pr.direct_tpl.trim().to_string();
            mount_names_by_id
                .entry(pr.ipk.clone())
                .or_insert_with(|| nm.clone());
            header_tpl_by_date
                .entry(pr.date_key.clone())
                .or_insert(nm);
        }
    }

    let mut studies_map: HashMap<(String, String), (Study, Vec<XrayImage>)> = HashMap::new();
    for pr in pending {
        if pr.is_mount_record {
            continue;
        }
        let has_real_siblings = real_files_by_date.get(&pr.date_key).copied().unwrap_or(0) > 0;
        if !pr.is_file && !pr.direct_tpl.trim().is_empty() && has_real_siblings {
            continue;
        }

        let template_name = if !pr.direct_tpl.trim().is_empty() {
            pr.direct_tpl.trim().to_string()
        } else if let Some(mname) = mount_names_by_id.get(&pr.mount_fk) {
            mname.clone()
        } else if let Some(htpl) = header_tpl_by_date.get(&pr.date_key) {
            htpl.clone()
        } else if pr.body_part.to_ascii_uppercase().contains("PANO")
            || pr.raw_file.to_ascii_lowercase().contains("pano")
        {
            "Panoramic (Pano)".to_string()
        } else if pr.body_part.to_ascii_uppercase().contains("CEPH")
            || pr.raw_file.to_ascii_lowercase().contains("ceph")
        {
            "Cephalometric (Ceph)".to_string()
        } else {
            "Unmounted / Individual X-Rays".to_string()
        };

        let group_key = (
            if !pr.mount_fk.is_empty() {
                format!("mnt_{}", pr.mount_fk)
            } else {
                format!("{template_name}_{}", pr.date_key)
            },
            pr.date_key.clone(),
        );

        let entry = studies_map.entry(group_key.clone()).or_insert_with(|| {
            let sid = deterministic_uuid(&format!(
                "sql_study_{pat_lookup}_{}_{}",
                group_key.0, group_key.1
            ));
            let mut st = Study::new(patient.id, template_name.clone(), "IO");
            st.id = sid;
            st.study_date = pr.dt;
            (st, Vec::new())
        });

        let display_name = if pr.raw_file.trim().chars().all(|c| c.is_ascii_digit()) {
            if pr.is_file {
                pr.resolved_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| format!("Image #{}", pr.ipk))
            } else {
                format!("Image #{}", pr.ipk)
            }
        } else {
            Path::new(&pr.raw_file)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(&pr.raw_file)
                .to_string()
        };

        let img_uuid = deterministic_uuid(&format!("sql_img_{}", pr.ipk));
        let mut ximg = XrayImage::new(
            entry.0.id,
            (entry.1.len() + 1) as i32,
            pr.resolved_path.to_string_lossy().to_string(),
            display_name,
            640,
            512,
            12,
        );
        ximg.id = img_uuid;
        ximg.tooth_number = pr.tooth;
        ximg.body_part = pr.body_part;
        ximg.template_name = template_name;
        ximg.hole_index = pr.hole_idx;
        ximg.rejected = pr.rej_flag;
        ximg.created_at = pr.dt;
        ximg.adjustments.flip_h = pr.flip_h;
        ximg.adjustments.flip_v = pr.flip_v;
        ximg.adjustments.rotation_deg = pr.rotation_deg;
        ximg.pixel_spacing_mm = Some((pr.pixel_spacing_mm, pr.pixel_spacing_mm));
        entry.1.push(ximg);
    }

    // Fallback: if SQL returned 0 image rows, scan patient-named folders directly on the UNC share
    if studies_map.is_empty() && !cfg.images_share_path.trim().is_empty() {
        emit_progress(progress_tx, "Checking server patient folders...");
        let share_files = scan_unc_patient_folder(&share_root, &all_keys);
        if !share_files.is_empty() {
            let dt = Utc::now();
            let sid = deterministic_uuid(&format!("sql_unc_folder_{pat_lookup}"));
            let mut st = Study::new(patient.id, "Server Folder Images", "IO");
            st.id = sid;
            st.study_date = dt;
            let mut imgs = Vec::new();
            for (idx, p) in share_files.into_iter().enumerate() {
                let fname = p
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("xray")
                    .to_string();
                let mut ximg = XrayImage::new(
                    sid,
                    (idx + 1) as i32,
                    p.to_string_lossy().to_string(),
                    fname,
                    640,
                    512,
                    12,
                );
                ximg.id = deterministic_uuid(&format!("sql_unc_{}_{}", pat_lookup, idx));
                ximg.template_name = "Server Folder Images".to_string();
                ximg.created_at = dt;
                ximg.pixel_spacing_mm = Some((default_mm_per_px, default_mm_per_px));
                imgs.push(ximg);
            }
            studies_map.insert(("unc_folder".to_string(), "all".to_string()), (st, imgs));
        }
    }

    let mut groups: Vec<(Study, Vec<XrayImage>)> = studies_map.into_values().collect();
    groups.sort_by(|a, b| b.0.study_date.cmp(&a.0.study_date));
    for (_, imgs) in &mut groups {
        imgs.sort_by_key(|im| (im.hole_index.unwrap_or(999), im.created_at));
    }
    let studies: Vec<Study> = groups.iter().map(|(s, _)| s.clone()).collect();
    let total_imgs: usize = groups.iter().map(|(_, v)| v.len()).sum();

    let debug_detail = if total_imgs == 0 || unresolved_count > 0 {
        let tbl_label = winning_cand
            .as_ref()
            .map(|c| format!("{}.{}", c.schema, c.table))
            .unwrap_or_else(|| "none".to_string());
        let share_exists = !share_root.as_os_str().is_empty() && share_root.exists();
        let samples = unc_idx_cache
            .as_ref()
            .map(|i| i.sample_entries.join(", "))
            .unwrap_or_default();
        format!(
            "table={tbl_label} cols=[{}]\nsample_row={first_row_debug}\nshare={} reachable={share_exists} entries=[{samples}]",
            winning_cols_diag.join(", "),
            share_root.display()
        )
    } else {
        String::new()
    };

    let diag = if total_imgs == 0 {
        let extra = last_err
            .map(|e| format!(" | last SQL err: {e}"))
            .unwrap_or_default();
        format!(
            "0 images for ord=[{}] chart=[{}] (checks: {}){extra} | tables: {}",
            ord_keys.join(", "),
            chart_keys.join(", "),
            tried_traces.join(", "),
            format_relevant_schema_tables(&tables_sorted)
        )
    } else if unresolved_count > 0 {
        format!(
            "Loaded {total_imgs} record(s) from {} ({unresolved_count} file(s) not located on share)",
            cfg.address
        )
    } else {
        format!(
            "Loaded {total_imgs} image(s) from {} (data stays on server)",
            cfg.address
        )
    };
    Ok((studies, groups, diag, debug_detail))
}

fn combine_dir_and_file(dir_part: &str, file_part: &str) -> String {
    let d = dir_part.trim();
    let f = file_part.trim();
    if f.is_empty() {
        return String::new();
    }
    if d.is_empty() {
        return f.to_string();
    }
    let fp = Path::new(f);
    if fp.is_absolute() || f.contains('\\') || f.contains('/') {
        return f.to_string();
    }
    format!(
        "{}\\{}",
        d.trim_end_matches(['\\', '/']),
        f.trim_start_matches(['\\', '/'])
    )
}

fn find_patients_table<'a>(
    table_cols: &'a SchemaMap,
) -> Option<(&'a (String, String), &'a Vec<String>)> {
    let mut matches: Vec<_> = table_cols
        .iter()
        .filter(|((_, t), cols)| {
            let tl = t.to_ascii_lowercase();
            (tl.contains("patient") || tl == "patients")
                && !tl.contains("image")
                && pick_col(cols, &["LastName", "Last_Name"]).is_some()
                && pick_col(cols, &["FirstName", "First_Name"]).is_some()
        })
        .collect();
    matches.sort_by_key(|((_, t), _)| {
        let tl = t.to_ascii_lowercase();
        let exact = !(tl == "patients" || tl == "patient" || tl == "tbpatients");
        (exact, t.len(), tl)
    });
    matches.into_iter().next()
}

fn sql_in_list(keys: &[String]) -> String {
    keys.iter()
        .map(|k| format!("'{}'", escape_sql_literal(k)))
        .collect::<Vec<_>>()
        .join(", ")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PatKeyKind {
    OrdKey,
    ChartKey,
    Either,
}

enum JoinSpec {
    Direct,
    OneHop {
        parent_schema: String,
        parent_table: String,
        child_fk: String,
        parent_pk: String,
        parent_pat_col: String,
        parent_date_col: Option<String>,
        parent_desc_col: Option<String>,
    },
    TwoHop {
        mid_schema: String,
        mid_table: String,
        child_fk: String,
        mid_pk: String,
        mid_study_fk: String,
        mid_desc_col: Option<String>,
        top_schema: String,
        top_table: String,
        top_pk: String,
        top_pat_col: String,
        top_date_col: Option<String>,
        top_desc_col: Option<String>,
    },
}

struct ImageTableCandidate {
    priority: u8,
    schema: String,
    table: String,
    pk_col: String,
    file_col: String,
    dir_col: Option<String>,
    ext_col: Option<String>,
    archive_fk_col: Option<String>,
    pat_filter_col: String,
    key_kind: PatKeyKind,
    join_spec: JoinSpec,
    date_col: Option<String>,
    tooth_col: Option<String>,
    body_col: Option<String>,
    mount_fk_col: Option<String>,
    tpl_name_col: Option<String>,
    hole_col: Option<String>,
    rej_col: Option<String>,
    del_col: Option<String>,
    flip_h_col: Option<String>,
    flip_v_col: Option<String>,
    rot_col: Option<String>,
    cal_col: Option<String>,
}

fn build_image_select_sql(cand: &ImageTableCandidate, in_list: &str) -> String {
    let date_expr = match (&cand.date_col, &cand.join_spec) {
        (Some(c), _) => format!("CONVERT(varchar(32), i.[{c}], 120)"),
        (None, JoinSpec::OneHop { parent_date_col: Some(c), .. }) => {
            format!("CONVERT(varchar(32), p.[{c}], 120)")
        }
        (None, JoinSpec::TwoHop { top_date_col: Some(c), .. }) => {
            format!("CONVERT(varchar(32), s.[{c}], 120)")
        }
        _ => "NULL".to_string(),
    };
    let tpl_expr = match (&cand.tpl_name_col, &cand.join_spec) {
        (Some(c), _) => format!("CAST(i.[{c}] AS varchar(128))"),
        (None, JoinSpec::OneHop { parent_desc_col: Some(c), .. }) => {
            format!("CAST(p.[{c}] AS varchar(128))")
        }
        (
            None,
            JoinSpec::TwoHop {
                mid_desc_col,
                top_desc_col,
                ..
            },
        ) => match (mid_desc_col, top_desc_col) {
            (Some(mc), Some(tc)) => {
                format!("COALESCE(NULLIF(CAST(m.[{mc}] AS varchar(128)), ''), CAST(s.[{tc}] AS varchar(128)))")
            }
            (Some(mc), None) => format!("CAST(m.[{mc}] AS varchar(128))"),
            (None, Some(tc)) => format!("CAST(s.[{tc}] AS varchar(128))"),
            (None, None) => "NULL".to_string(),
        },
        _ => "NULL".to_string(),
    };
    let sel_tooth = cand
        .tooth_col
        .as_deref()
        .map(|c| format!("CAST(i.[{c}] AS varchar(64))"))
        .unwrap_or_else(|| "NULL".to_string());
    let sel_body = cand
        .body_col
        .as_deref()
        .map(|c| format!("CAST(i.[{c}] AS varchar(64))"))
        .unwrap_or_else(|| "NULL".to_string());
    let sel_mount_fk = cand
        .mount_fk_col
        .as_deref()
        .map(|c| format!("CAST(i.[{c}] AS varchar(64))"))
        .unwrap_or_else(|| "NULL".to_string());
    let sel_hole = cand
        .hole_col
        .as_deref()
        .map(|c| format!("CAST(i.[{c}] AS varchar(16))"))
        .unwrap_or_else(|| "NULL".to_string());
    let sel_rej = cand
        .rej_col
        .as_deref()
        .map(|c| format!("CAST(i.[{c}] AS varchar(8))"))
        .unwrap_or_else(|| "'0'".to_string());
    let sel_dir = cand
        .dir_col
        .as_deref()
        .map(|c| format!("CAST(i.[{c}] AS nvarchar(512))"))
        .unwrap_or_else(|| "NULL".to_string());
    let sel_ext = cand
        .ext_col
        .as_deref()
        .map(|c| format!("CAST(i.[{c}] AS varchar(16))"))
        .unwrap_or_else(|| "NULL".to_string());
    let sel_archive_fk = cand
        .archive_fk_col
        .as_deref()
        .map(|c| format!("CAST(i.[{c}] AS varchar(64))"))
        .unwrap_or_else(|| "NULL".to_string());
    let sel_del = cand
        .del_col
        .as_deref()
        .map(|c| format!("CAST(i.[{c}] AS varchar(8))"))
        .unwrap_or_else(|| "'0'".to_string());
    let sel_flip_h = cand
        .flip_h_col
        .as_deref()
        .map(|c| format!("CAST(i.[{c}] AS varchar(8))"))
        .unwrap_or_else(|| "'0'".to_string());
    let sel_flip_v = cand
        .flip_v_col
        .as_deref()
        .map(|c| format!("CAST(i.[{c}] AS varchar(8))"))
        .unwrap_or_else(|| "'0'".to_string());
    let sel_rot = cand
        .rot_col
        .as_deref()
        .map(|c| format!("CAST(i.[{c}] AS varchar(16))"))
        .unwrap_or_else(|| "'0'".to_string());
    let sel_cal = cand
        .cal_col
        .as_deref()
        .map(|c| format!("CAST(i.[{c}] AS varchar(32))"))
        .unwrap_or_else(|| "NULL".to_string());

    let cols = format!(
        "CAST(i.[{}] AS varchar(64)), CAST(i.[{}] AS nvarchar(512)), {date_expr}, {sel_tooth}, {sel_body}, {sel_mount_fk}, {tpl_expr}, {sel_hole}, {sel_rej}, {sel_dir}, {sel_ext}, {sel_archive_fk}, {sel_del}, {sel_flip_h}, {sel_flip_v}, {sel_rot}, {sel_cal}",
        cand.pk_col, cand.file_col
    );

    match &cand.join_spec {
        JoinSpec::Direct => format!(
            "SELECT TOP 500 {cols} FROM [{}].[{}] i WHERE i.[{}] IN ({in_list})",
            cand.schema, cand.table, cand.pat_filter_col
        ),
        JoinSpec::OneHop {
            parent_schema,
            parent_table,
            child_fk,
            parent_pk,
            parent_pat_col,
            ..
        } => format!(
            "SELECT TOP 500 {cols} FROM [{}].[{}] i INNER JOIN [{}].[{}] p ON i.[{child_fk}] = p.[{parent_pk}] WHERE p.[{parent_pat_col}] IN ({in_list})",
            cand.schema, cand.table, parent_schema, parent_table
        ),
        JoinSpec::TwoHop {
            mid_schema,
            mid_table,
            child_fk,
            mid_pk,
            mid_study_fk,
            top_schema,
            top_table,
            top_pk,
            top_pat_col,
            ..
        } => format!(
            "SELECT TOP 500 {cols} FROM [{}].[{}] i INNER JOIN [{}].[{}] m ON i.[{child_fk}] = m.[{mid_pk}] INNER JOIN [{}].[{}] s ON m.[{mid_study_fk}] = s.[{top_pk}] WHERE s.[{top_pat_col}] IN ({in_list})",
            cand.schema, cand.table, mid_schema, mid_table, top_schema, top_table
        ),
    }
}

fn build_image_table_candidates(
    tables_sorted: &[(&(String, String), &Vec<String>)],
) -> Vec<ImageTableCandidate> {
    let mut out = Vec::new();
    const STUDY_FK_CANDS: &[&str] = &[
        "StudyOrdID",
        "ExamOrdID",
        "VisitOrdID",
        "ExamDateOrdID",
        "FKStudyOrdID",
        "FKExamOrdID",
        "StudyID",
        "FKStudyID",
        "FK_StudyID",
        "StudyFK",
        "StudyPK",
        "StudyInstanceUID",
    ];
    const SERIES_FK_CANDS: &[&str] = &[
        "SeriesOrdID",
        "FKSeriesOrdID",
        "SeriesID",
        "FKSeriesID",
        "FK_SeriesID",
        "SeriesFK",
        "SeriesPK",
        "SeriesInstanceUID",
    ];
    const MOUNT_FK_CANDS: &[&str] = &[
        "MountOrdID",
        "FKMountOrdID",
        "TemplateOrdID",
        "MountTemplateOrdID",
        "MountID",
        "FKMountID",
        "TemplateID",
    ];
    const IMAGE_FK_CANDS: &[&str] = &[
        "ImageOrdID",
        "ImgOrdID",
        "FKImageOrdID",
        "ImageID",
        "FKImageID",
        "ImgID",
    ];
    const TABLE_HINTS: &[&str] = &[
        "image",
        "xray",
        "media",
        "radiograph",
        "instance",
        "object",
        "file",
        "photo",
        "picture",
        "capture",
        "exposure",
        "frame",
        "scan",
    ];

    for ((sc, tb), cols) in tables_sorted {
        let tl = tb.to_ascii_lowercase();
        if tl == "archive" || tl == "calibration" || tl == "dicom" {
            continue;
        }
        let is_noisy = tl.contains("reject")
            || tl.contains("delete")
            || tl.contains("audit")
            || tl.contains("log")
            || tl.contains("history")
            || tl.contains("temp")
            || tl.contains("backup")
            || tl.contains("filter")
            || tl.contains("sys")
            || tl.contains("config")
            || tl.contains("setting");
        if tl.contains("patient") && !tl.contains("image") && !tl.contains("photo") {
            continue;
        }
        let is_primary_image_table = tl == "images"
            || tl == "image"
            || tl == "tbimages"
            || tl == "patientimages"
            || tl == "dicomimages"
            || tl == "imagefiles"
            || tl == "imageinfo";
        let pk_guess = pick_col(
            cols,
            &[
                "OrdID",
                "ImageOrdID",
                "ImageID",
                "InstanceOrdID",
                "InstanceID",
                "ID",
                "PKID",
                "ImgID",
            ],
        );
        let Some(file_col) = pick_file_col(cols).or_else(|| {
            if is_primary_image_table {
                pk_guess
            } else {
                None
            }
        }) else {
            continue;
        };
        let is_img_table =
            TABLE_HINTS.iter().any(|h| tl.contains(h)) || (!is_noisy && is_high_confidence_file_col(file_col));
        if !is_img_table {
            continue;
        }

        let base_prio = if is_primary_image_table || tl == "instances" || tl == "sopinstances" {
            0
        } else if !is_noisy {
            1
        } else {
            3
        };

        let pk_col = pk_guess.unwrap_or(file_col);
        let dir_col = pick_optional_dir_col(cols, file_col).map(str::to_string);
        let ext_col = cols
            .iter()
            .find(|c| {
                c.eq_ignore_ascii_case("FileExt")
                    || c.eq_ignore_ascii_case("Extension")
                    || c.eq_ignore_ascii_case("ImageExt")
                    || c.eq_ignore_ascii_case("Ext")
            })
            .cloned();
        let archive_fk_col =
            pick_col(cols, &["ArchiveOrdID", "ArchiveID"]).map(str::to_string);
        let date_col = pick_col(
            cols,
            &[
                "Created",
                "ImageDate",
                "OriginalCreated",
                "ExamDate",
                "AcquireDate",
                "AcquisitionDate",
                "CaptureDate",
                "CreatedDate",
                "CreationDate",
                "DateCreated",
                "StudyDate",
                "ContentDate",
                "EntryDate",
                "LastExamDate",
                "DateTime",
                "Date",
            ],
        )
        .map(str::to_string);
        let tooth_col = pick_col(
            cols,
            &[
                "ToothNumber",
                "Teeth",
                "ToothNumbers",
                "ToothRange",
                "ToothList",
                "Tooth",
                "ToothNo",
                "AnatomicalRegion",
            ],
        )
        .map(str::to_string);
        let body_col = if tooth_col
            .as_deref()
            .is_some_and(|c| c.eq_ignore_ascii_case("AnatomicalRegion"))
        {
            pick_col(cols, &["BodyView", "BodyPart", "BodyPartExamined", "ViewName"])
                .map(str::to_string)
        } else {
            pick_col(
                cols,
                &[
                    "BodyView",
                    "BodyPart",
                    "BodyPartExamined",
                    "AnatomicalRegion",
                    "ViewName",
                ],
            )
            .map(str::to_string)
        };
        let mount_fk_col = pick_col(
            cols,
            &[
                "MountOrdID",
                "FKMountOrdID",
                "TemplateOrdID",
                "MountTemplateOrdID",
                "MountID",
                "FKMountID",
                "TemplateID",
                "SeriesOrdID",
                "SeriesID",
                "FKSeriesID",
                "StudyOrdID",
                "StudyID",
                "FKStudyID",
            ],
        )
        .map(str::to_string);
        let tpl_name_col = pick_col(
            cols,
            &[
                "DisplayName",
                "MountName",
                "TemplateName",
                "Description",
                "StudyDescription",
                "SeriesDescription",
                "MountTemplate",
            ],
        )
        .map(str::to_string);
        let hole_col = pick_col(
            cols,
            &[
                "HoleIndex",
                "MountHole",
                "SlotIndex",
                "HoleNumber",
                "Hole",
                "SequenceNumber",
                "InstanceNumber",
            ],
        )
        .map(str::to_string);
        let rej_col =
            pick_col(cols, &["Rejected", "IsRejected", "RejectedOrdID"]).map(str::to_string);
        let del_col = pick_col(cols, &["IsDeleted", "Deleted"]).map(str::to_string);
        let flip_h_col = pick_col(cols, &["FlipLeftRight"]).map(str::to_string);
        let flip_v_col = pick_col(cols, &["FlipTopBottom"]).map(str::to_string);
        let rot_col = pick_col(cols, &["RotationAngle"]).map(str::to_string);
        let cal_col = pick_col(cols, &["CalibrationFactor"]).map(str::to_string);

        // 0-hop: direct patient foreign key
        if let Some(pat_col) = pick_patient_fk_col(cols) {
            out.push(ImageTableCandidate {
                priority: base_prio,
                schema: (*sc).clone(),
                table: (*tb).clone(),
                pk_col: pk_col.to_string(),
                file_col: file_col.to_string(),
                dir_col: dir_col.clone(),
                ext_col: ext_col.clone(),
                archive_fk_col: archive_fk_col.clone(),
                pat_filter_col: pat_col.to_string(),
                key_kind: classify_pat_key_kind(pat_col),
                join_spec: JoinSpec::Direct,
                date_col: date_col.clone(),
                tooth_col: tooth_col.clone(),
                body_col: body_col.clone(),
                mount_fk_col: mount_fk_col.clone(),
                tpl_name_col: tpl_name_col.clone(),
                hole_col: hole_col.clone(),
                rej_col: rej_col.clone(),
                del_col: del_col.clone(),
                flip_h_col: flip_h_col.clone(),
                flip_v_col: flip_v_col.clone(),
                rot_col: rot_col.clone(),
                cal_col: cal_col.clone(),
            });
            continue;
        }

        // 1-hop: child -> parent -> patient
        for (fk_cands, tbl_hints) in [
            (STUDY_FK_CANDS, &["stud", "exam", "visit"][..]),
            (
                &[
                    "ExamOrdID",
                    "VisitOrdID",
                    "ExamID",
                    "FKExamID",
                    "VisitID",
                    "FKVisitID",
                ][..],
                &["exam", "visit", "stud"][..],
            ),
            (SERIES_FK_CANDS, &["series", "stud"][..]),
            (MOUNT_FK_CANDS, &["mount"][..]),
            (IMAGE_FK_CANDS, &["patientimage", "patimage"][..]),
        ] {
            let Some(child_fk) = pick_col(cols, fk_cands) else {
                continue;
            };
            for ((psc, ptb), pcols) in tables_sorted {
                let ptl = ptb.to_ascii_lowercase();
                if ptb == tb || !tbl_hints.iter().any(|h| ptl.contains(h)) {
                    continue;
                }
                let Some(ppk) = pick_parent_pk(pcols, fk_cands) else {
                    continue;
                };
                let Some(ppat) = pick_patient_fk_col(pcols) else {
                    continue;
                };
                let pdate = pick_col(
                    pcols,
                    &[
                        "StudyDate",
                        "CreatedDate",
                        "ExamDate",
                        "LastExamDate",
                        "VisitDate",
                        "Date",
                    ],
                )
                .map(str::to_string);
                let pdesc = pick_col(
                    pcols,
                    &[
                        "DisplayName",
                        "StudyDescription",
                        "SeriesDescription",
                        "MountName",
                        "TemplateName",
                        "Description",
                        "Name",
                    ],
                )
                .map(str::to_string);
                out.push(ImageTableCandidate {
                    priority: base_prio + 1,
                    schema: (*sc).clone(),
                    table: (*tb).clone(),
                    pk_col: pk_col.to_string(),
                    file_col: file_col.to_string(),
                    dir_col: dir_col.clone(),
                    ext_col: ext_col.clone(),
                    archive_fk_col: archive_fk_col.clone(),
                    pat_filter_col: format!("{ptb}.{ppat}"),
                    key_kind: classify_pat_key_kind(ppat),
                    join_spec: JoinSpec::OneHop {
                        parent_schema: (*psc).clone(),
                        parent_table: (*ptb).clone(),
                        child_fk: child_fk.to_string(),
                        parent_pk: ppk.to_string(),
                        parent_pat_col: ppat.to_string(),
                        parent_date_col: pdate,
                        parent_desc_col: pdesc,
                    },
                    date_col: date_col.clone(),
                    tooth_col: tooth_col.clone(),
                    body_col: body_col.clone(),
                    mount_fk_col: mount_fk_col.clone(),
                    tpl_name_col: tpl_name_col.clone(),
                    hole_col: hole_col.clone(),
                    rej_col: rej_col.clone(),
                    del_col: del_col.clone(),
                    flip_h_col: flip_h_col.clone(),
                    flip_v_col: flip_v_col.clone(),
                    rot_col: rot_col.clone(),
                    cal_col: cal_col.clone(),
                });
            }
        }

        // 2-hop: DICOM Instances/Images -> Series -> Studies -> Patients
        if let Some(child_series_fk) = pick_col(cols, SERIES_FK_CANDS) {
            for ((msc, mtb), mcols) in tables_sorted {
                let mtl = mtb.to_ascii_lowercase();
                if mtb == tb || !mtl.contains("series") {
                    continue;
                }
                let Some(mpk) = pick_parent_pk(mcols, SERIES_FK_CANDS) else {
                    continue;
                };
                let Some(mid_study_fk) = pick_col(mcols, STUDY_FK_CANDS) else {
                    continue;
                };
                let mdesc = pick_col(
                    mcols,
                    &["DisplayName", "SeriesDescription", "Description", "Name"],
                )
                .map(str::to_string);
                for ((tsc, ttb), tcols) in tables_sorted {
                    let ttl = ttb.to_ascii_lowercase();
                    if ttb == tb
                        || ttb == mtb
                        || !(ttl.contains("stud") || ttl.contains("exam") || ttl.contains("visit"))
                    {
                        continue;
                    }
                    let Some(tpk) = pick_parent_pk(tcols, STUDY_FK_CANDS) else {
                        continue;
                    };
                    let Some(tpat) = pick_patient_fk_col(tcols) else {
                        continue;
                    };
                    let tdate = pick_col(
                        tcols,
                        &[
                            "StudyDate",
                            "CreatedDate",
                            "ExamDate",
                            "LastExamDate",
                            "VisitDate",
                            "Date",
                        ],
                    )
                    .map(str::to_string);
                    let tdesc = pick_col(
                        tcols,
                        &["DisplayName", "StudyDescription", "Description", "Name"],
                    )
                    .map(str::to_string);
                    out.push(ImageTableCandidate {
                        priority: base_prio + 2,
                        schema: (*sc).clone(),
                        table: (*tb).clone(),
                        pk_col: pk_col.to_string(),
                        file_col: file_col.to_string(),
                        dir_col: dir_col.clone(),
                        ext_col: ext_col.clone(),
                        archive_fk_col: archive_fk_col.clone(),
                        pat_filter_col: format!("{mtb}.{ttb}.{tpat}"),
                        key_kind: classify_pat_key_kind(tpat),
                        join_spec: JoinSpec::TwoHop {
                            mid_schema: (*msc).clone(),
                            mid_table: (*mtb).clone(),
                            child_fk: child_series_fk.to_string(),
                            mid_pk: mpk.to_string(),
                            mid_study_fk: mid_study_fk.to_string(),
                            mid_desc_col: mdesc.clone(),
                            top_schema: (*tsc).clone(),
                            top_table: (*ttb).clone(),
                            top_pk: tpk.to_string(),
                            top_pat_col: tpat.to_string(),
                            top_date_col: tdate,
                            top_desc_col: tdesc,
                        },
                        date_col: date_col.clone(),
                        tooth_col: tooth_col.clone(),
                        body_col: body_col.clone(),
                        mount_fk_col: mount_fk_col.clone(),
                        tpl_name_col: tpl_name_col.clone(),
                        hole_col: hole_col.clone(),
                        rej_col: rej_col.clone(),
                        del_col: del_col.clone(),
                        flip_h_col: flip_h_col.clone(),
                        flip_v_col: flip_v_col.clone(),
                        rot_col: rot_col.clone(),
                        cal_col: cal_col.clone(),
                    });
                }
            }
        }
    }

    out.sort_by_key(|c| (c.priority, c.table.len()));
    out
}

pub fn pull_from_external_sql(app: &mut TigerApp) -> Result<String> {
    app.refresh_patients();
    Ok(format!(
        "Connecting to {} in background (no local copy saved)...",
        app.config.server.address
    ))
}

fn expand_patient_keys(patient_keys: &[String]) -> Vec<String> {
    let mut expanded = Vec::new();
    for k in patient_keys {
        let s = k.trim();
        if s.is_empty() {
            continue;
        }
        if !expanded.iter().any(|x: &String| x.eq_ignore_ascii_case(s)) {
            expanded.push(s.to_string());
        }
        if s.chars().all(|c| c.is_ascii_digit()) {
            for width in [6usize, 8usize] {
                if s.len() < width {
                    let padded = format!("{:0>width$}", s, width = width);
                    if !expanded.iter().any(|x| x == &padded) {
                        expanded.push(padded);
                    }
                }
            }
        }
    }
    expanded
}

/// Decodes 32-bit Universal Tooth bitmask (`AnatomicalRegion`) into readable ranges.
pub fn decode_tooth_value(raw: &str) -> String {
    let t = raw.trim();
    if t.len() == 32 && t.bytes().all(|b| b == b'0' || b == b'1') {
        let teeth: Vec<u8> = t
            .bytes()
            .enumerate()
            .filter_map(|(i, b)| if b == b'1' { Some((i + 1) as u8) } else { None })
            .collect();
        if teeth.is_empty() || teeth.len() == 32 {
            return String::new();
        }
        let mut ranges: Vec<String> = Vec::new();
        let mut start = teeth[0];
        let mut end = teeth[0];
        for &n in &teeth[1..] {
            if n == end + 1 {
                end = n;
            } else {
                ranges.push(if start == end {
                    format!("{start}")
                } else {
                    format!("{start}-{end}")
                });
                start = n;
                end = n;
            }
        }
        ranges.push(if start == end {
            format!("{start}")
        } else {
            format!("{start}-{end}")
        });
        return ranges.join(", ");
    }
    t.to_string()
}

/// Encodes readable Universal tooth ranges (e.g. `"1-3, 30-32"`, `"14, 19"`)
/// into the 32-char `'0'`/`'1'` bitmask used by `dbo.Images.AnatomicalRegion`.
pub fn encode_tooth_bitmask(teeth_str: &str) -> String {
    let mut bits = [b'0'; 32];
    for part in teeth_str.split([',', ';', ' ']) {
        let p = part.trim().trim_start_matches('#');
        if p.is_empty() {
            continue;
        }
        if let Some((a, b)) = p.split_once('-') {
            if let (Ok(s), Ok(e)) = (a.trim().parse::<usize>(), b.trim().parse::<usize>()) {
                let (lo, hi) = if s <= e { (s, e) } else { (e, s) };
                for t in lo..=hi {
                    if (1..=32).contains(&t) {
                        bits[t - 1] = b'1';
                    }
                }
            }
        } else if let Ok(t) = p.parse::<usize>() {
            if (1..=32).contains(&t) {
                bits[t - 1] = b'1';
            }
        }
    }
    String::from_utf8_lossy(&bits).into_owned()
}

struct ImageColSpec {
    name: String,
    data_type: String,
    is_nullable: bool,
    has_default: bool,
}

fn default_sql_expr_for_type(data_type: &str) -> &'static str {
    match data_type {
        "int" | "bigint" | "smallint" | "tinyint" | "bit" | "real" | "float" | "decimal"
        | "numeric" | "money" | "smallmoney" => "0",
        "datetime" | "datetime2" | "smalldatetime" | "date" | "time" | "datetimeoffset" => {
            "GETDATE()"
        }
        "uniqueidentifier" => "NEWID()",
        "binary" | "varbinary" | "image" => "0x",
        _ => "N''",
    }
}

fn build_image_insert_sql(
    schema: &str,
    table: &str,
    cols: &[ImageColSpec],
    is_identity: bool,
    patient_ord_id: i64,
    meta: &XrayImage,
    raw: &RawRadiograph,
    default_mm_per_px: f64,
    sop_uid_amp_t: &str,
) -> String {
    let bitmask = encode_tooth_bitmask(&meta.tooth_number);
    let desc = if meta.template_name.trim().is_empty() {
        "X-Ray".to_string()
    } else {
        meta.template_name.trim().to_string()
    };
    let desc_esc = escape_sql_literal(&desc);
    let is_photo = if raw.color_rgb.is_some() { 1 } else { 0 };
    let max_val = if raw.bits_stored >= 12 {
        (1u32 << raw.bits_stored.min(16)) - 1
    } else {
        255
    };
    let cal_mm = meta
        .pixel_spacing_mm
        .map(|s| s.0)
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(default_mm_per_px);
    let flip_lr = if meta.adjustments.flip_h { 1 } else { 0 };
    let flip_tb = if meta.adjustments.flip_v { 1 } else { 0 };
    let rot_deg = (meta.adjustments.rotation_deg % 360) as i32;
    let seq = meta.sequence_number.max(1);

    let mut col_names: Vec<String> = Vec::new();
    let mut val_exprs: Vec<String> = Vec::new();

    for c in cols {
        let cl = c.name.to_ascii_lowercase();
        if cl == "ordid" {
            if !is_identity {
                col_names.push(format!("[{}]", c.name));
                val_exprs.push("@new_id".to_string());
            }
            continue;
        }
        let known: Option<String> = match cl.as_str() {
            "patientordid" => Some(patient_ord_id.to_string()),
            "source" => Some("1".to_string()),
            "mountordid" => Some("0".to_string()),
            "created" | "originalcreated" | "lastmodified" | "studydate" | "seriesdate" => {
                Some("GETDATE()".to_string())
            }
            "anatomicalregion" => Some(format!("N'{bitmask}'")),
            "bodypart" | "bodyview" | "laterality" | "contrast" | "brightness" | "gamma"
            | "sharpness" | "saturation" | "hue" | "dynamicrange" | "exposure"
            | "exposureindex" | "xraysize" | "techordid" | "rejectedordid" | "cloudordid"
            | "cloudzipped" | "devicetype" | "sensororientation" | "seriesnumber" => {
                Some("0".to_string())
            }
            "windowmin" => Some("0".to_string()),
            "windowmax" => Some(max_val.to_string()),
            "flipleftright" => Some(flip_lr.to_string()),
            "fliptopbottom" => Some(flip_tb.to_string()),
            "rotationangle" => Some(rot_deg.to_string()),
            "locked" | "isdeleted" => Some("0".to_string()),
            "original" => Some("1".to_string()),
            "patientphoto" => Some(is_photo.to_string()),
            "calibrationfactor" => Some(format!("{cal_mm:.6}")),
            "description" | "studydescription" | "seriesdescription" => {
                Some(format!("N'{desc_esc}'"))
            }
            "sequencenumber" | "instancenumber" => Some(seq.to_string()),
            "sopinstanceuid" => Some(format!("N'{}'", escape_sql_literal(sop_uid_amp_t))),
            "devicemanufacturer" => Some("N'TSI-Xview'".to_string()),
            "devicemodelname" => Some("N'Schick 33'".to_string()),
            "deviceserialnumber" | "lutname" | "stationname" => Some("N''".to_string()),
            _ => None,
        };

        if let Some(expr) = known {
            col_names.push(format!("[{}]", c.name));
            val_exprs.push(expr);
        } else if !c.is_nullable && !c.has_default {
            col_names.push(format!("[{}]", c.name));
            val_exprs.push(default_sql_expr_for_type(&c.data_type).to_string());
        }
    }

    let col_list = col_names.join(", ");
    let val_list = val_exprs.join(", ");
    if is_identity {
        format!(
            "SET NOCOUNT ON; INSERT INTO [{schema}].[{table}] ({col_list}) VALUES ({val_list}); SELECT CAST(SCOPE_IDENTITY() AS varchar(64));"
        )
    } else {
        format!(
            "SET NOCOUNT ON; DECLARE @new_id int = ISNULL((SELECT MAX([OrdID]) FROM [{schema}].[{table}] WITH (UPDLOCK, HOLDLOCK)), 0) + 1; INSERT INTO [{schema}].[{table}] ({col_list}) VALUES ({val_list}); SELECT CAST(@new_id AS varchar(64));"
        )
    }
}

/// Inserts a new image row into `dbo.Images` and writes `img<OrdID>.tig` to the UNC share.
/// Atomic: rolls back the SQL transaction if writing or renaming the `.tig` file fails.
pub fn save_image_to_external_sql(
    cfg: &ServerConfig,
    patient: &Patient,
    meta: &mut XrayImage,
    raw: &RawRadiograph,
    default_mm_per_px: f64,
) -> Result<i64> {
    if !cfg.allow_sql_writes {
        anyhow::bail!(
            "SQL Server writes are disabled. Enable 'Allow saving new X-rays to SQL Server' in Settings first."
        );
    }
    let pat_ord_str = patient.pms_id.trim();
    if pat_ord_str.is_empty() || !pat_ord_str.chars().all(|c| c.is_ascii_digit()) {
        anyhow::bail!("Selected patient does not have a valid numeric SQL OrdID.");
    }
    let patient_ord_id: i64 = pat_ord_str
        .parse()
        .context("Invalid numeric patient OrdID")?;

    let share_str = cfg.images_share_path.trim();
    if share_str.is_empty() {
        anyhow::bail!("Images Folder (UNC share path) is empty in Settings.");
    }
    let share_root = Path::new(share_str);
    if !share_root.exists() {
        anyhow::bail!("Images Folder is not reachable: {share_str}");
    }

    let conn = OdbcConn::connect(cfg)?;
    let col_rows = conn.query_rows(
        "SELECT COLUMN_NAME, DATA_TYPE, IS_NULLABLE, CASE WHEN COLUMN_DEFAULT IS NULL THEN '0' ELSE '1' END FROM INFORMATION_SCHEMA.COLUMNS WHERE TABLE_SCHEMA = 'dbo' AND TABLE_NAME = 'Images' ORDER BY ORDINAL_POSITION",
    )?;
    if col_rows.is_empty() {
        anyhow::bail!("Table [dbo].[Images] not found in database '{}'.", cfg.database_name);
    }
    let mut cols: Vec<ImageColSpec> = Vec::with_capacity(col_rows.len());
    for r in col_rows {
        let Some(Some(name)) = r.first() else {
            continue;
        };
        let data_type = r
            .get(1)
            .and_then(|v| v.as_deref())
            .unwrap_or("nvarchar")
            .to_ascii_lowercase();
        let is_nullable = r
            .get(2)
            .and_then(|v| v.as_deref())
            .map(|s| s.eq_ignore_ascii_case("YES"))
            .unwrap_or(true);
        let has_default = r
            .get(3)
            .and_then(|v| v.as_deref())
            .map(|s| s == "1")
            .unwrap_or(false);
        cols.push(ImageColSpec {
            name: name.clone(),
            data_type,
            is_nullable,
            has_default,
        });
    }

    let id_rows = conn.query_rows(
        "SELECT ISNULL(COLUMNPROPERTY(OBJECT_ID('[dbo].[Images]'), 'OrdID', 'IsIdentity'), 0)",
    )?;
    let is_identity = id_rows
        .first()
        .and_then(|r| r.first())
        .and_then(|v| v.as_deref())
        .map(|s| s.trim() == "1")
        .unwrap_or(true);

    let now = Utc::now();
    let rand_part = (Uuid::new_v4().as_u128() % 900_000_000u128) + 100_000_000u128;
    let sop_uid_amp_t = format!(
        "2&t25&t{rand_part}&t{}&t{}&t{}",
        now.format("%Y%m%d"),
        now.format("%H%M%S"),
        meta.sequence_number.max(1)
    );
    let insert_sql = build_image_insert_sql(
        "dbo",
        "Images",
        &cols,
        is_identity,
        patient_ord_id,
        meta,
        raw,
        default_mm_per_px,
        &sop_uid_amp_t,
    );

    conn.execute_non_query("SET XACT_ABORT ON; BEGIN TRAN;")?;
    let ord_id_res: Result<i64> = (|| {
        let rows = conn.query_rows(&insert_sql)?;
        let raw_id = rows
            .first()
            .and_then(|r| r.first())
            .and_then(|v| v.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .context("INSERT into [dbo].[Images] did not return a new OrdID")?;
        raw_id
            .parse::<i64>()
            .with_context(|| format!("Invalid new OrdID returned: '{raw_id}'"))
    })();

    let ord_id = match ord_id_res {
        Ok(id) => id,
        Err(e) => {
            let _ = conn.execute_non_query("IF @@TRANCOUNT > 0 ROLLBACK TRAN;");
            return Err(e);
        }
    };

    let final_path = share_root.join(format!("img{ord_id}.tig"));
    let tmp_path = share_root.join(format!("img{ord_id}.tig.tmp"));

    let write_res: Result<()> = (|| {
        raw.save_tig_file(&tmp_path, &meta.adjustments)
            .with_context(|| format!("Failed writing {}", tmp_path.display()))?;
        let fmeta = std::fs::metadata(&tmp_path)
            .with_context(|| format!("Missing written file {}", tmp_path.display()))?;
        if fmeta.len() == 0 {
            anyhow::bail!("Written image file is empty: {}", tmp_path.display());
        }
        std::fs::rename(&tmp_path, &final_path).with_context(|| {
            format!(
                "Failed renaming {} -> {}",
                tmp_path.display(),
                final_path.display()
            )
        })?;
        Ok(())
    })();

    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp_path);
        let _ = conn.execute_non_query("IF @@TRANCOUNT > 0 ROLLBACK TRAN;");
        return Err(e);
    }

    if let Err(e) = conn.execute_non_query("IF @@TRANCOUNT > 0 COMMIT TRAN;") {
        let _ = std::fs::remove_file(&final_path);
        return Err(e.context("SQL COMMIT failed after writing image file"));
    }

    meta.id = deterministic_uuid(&format!("sql_img_{ord_id}"));
    meta.file_path = final_path.to_string_lossy().to_string();
    meta.original_filename = format!("img{ord_id}.tig");
    meta.sop_instance_uid = sop_uid_amp_t.replace("&t", ".");
    Ok(ord_id)
}

fn is_amp_t_oid(s: &str) -> bool {
    if !s.contains("&t") {
        return false;
    }
    let parts: Vec<&str> = s.split("&t").collect();
    (parts[0] == "1" || parts[0] == "2")
        && parts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}

fn extract_numeric_file_id(stem_lc: &str) -> Option<(u64, bool)> {
    let is_thumb = stem_lc.contains("thumb") || stem_lc.contains("thm") || stem_lc.ends_with("_t");
    let mut s = stem_lc;
    for suf in [
        "_org", "_orig", "_raw", "_full", "_img", "_dcm", "_thumb", "_thm", "_t",
    ] {
        if let Some(stripped) = s.strip_suffix(suf) {
            s = stripped;
            break;
        }
    }
    for pre in [
        "image_", "image", "img_", "img", "xray_", "im_", "im", "i_", "p_", "x_", "i",
    ] {
        if let Some(stripped) = s.strip_prefix(pre) {
            if !stripped.is_empty() && stripped.chars().all(|c| c.is_ascii_digit()) {
                s = stripped;
                break;
            }
        }
    }
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()) {
        s.parse::<u64>().ok().map(|id| (id, is_thumb))
    } else {
        None
    }
}

fn collect_amp_t_tokens(val: &str, out: &mut Vec<String>) {
    if !val.contains("&t") {
        return;
    }
    for tok in val.split("&t") {
        let t = tok.trim();
        if t.len() >= 3 && !out.iter().any(|x| x.eq_ignore_ascii_case(t)) && out.len() < 32 {
            out.push(t.to_string());
        }
    }
}

fn build_row_locator_candidates(
    raw_file: &str,
    ext_part: &str,
    extra_vals: &[(String, String)],
    ipk: &str,
) -> Vec<String> {
    let mut cands: Vec<String> = Vec::new();
    let push_uniq = |list: &mut Vec<String>, s: String| {
        let trimmed = s.trim();
        if !trimmed.is_empty() && !list.iter().any(|x| x.eq_ignore_ascii_case(trimmed)) {
            list.push(trimmed.to_string());
        }
    };
    let push_with_amp_t = |list: &mut Vec<String>, s: &str| {
        if is_amp_t_oid(s) {
            push_uniq(list, s.replace("&t", "."));
            push_uniq(list, s.to_string());
            return;
        }
        if s.contains("&t") {
            push_uniq(list, s.replace("&t", "\\"));
            if let Some(last) = s.split("&t").last() {
                push_uniq(list, last.to_string());
            }
        }
        push_uniq(list, s.to_string());
    };

    if !raw_file.trim().is_empty() {
        push_with_amp_t(&mut cands, raw_file);
    }

    // Prioritize extra columns that look like file paths or filenames with extensions
    for (_, v) in extra_vals {
        let vl = v.to_ascii_lowercase();
        if v.contains('\\')
            || v.contains('/')
            || vl.ends_with(".tig")
            || vl.ends_with(".dcm")
            || vl.ends_with(".jpg")
            || vl.ends_with(".jpeg")
            || vl.ends_with(".tif")
            || vl.ends_with(".tiff")
            || vl.ends_with(".png")
            || vl.ends_with(".bmp")
        {
            push_with_amp_t(&mut cands, v);
        }
    }
    for (_, v) in extra_vals {
        push_with_amp_t(&mut cands, v);
    }

    let ipk_t = ipk.trim();
    if !ipk_t.is_empty() {
        push_uniq(&mut cands, ipk_t.to_string());
        if !ext_part.is_empty() {
            push_uniq(&mut cands, format!("{ipk_t}.{ext_part}"));
        }
        if ipk_t.chars().all(|c| c.is_ascii_digit()) {
            for width in [6usize, 8usize] {
                if ipk_t.len() < width {
                    let padded = format!("{:0>width$}", ipk_t, width = width);
                    push_uniq(&mut cands, padded.clone());
                    if !ext_part.is_empty() {
                        push_uniq(&mut cands, format!("{padded}.{ext_part}"));
                    }
                }
            }
        }
    }
    cands
}

struct UncPatientIndex {
    by_name: HashMap<String, PathBuf>,
    by_stem: HashMap<String, PathBuf>,
    by_numeric_id: HashMap<u64, PathBuf>,
    sample_entries: Vec<String>,
}

impl UncPatientIndex {
    fn build(
        share_root: &Path,
        patient_keys: &[String],
        image_ord_ids: &[String],
        last_name: &str,
        exam_dates: &[DateTime<Utc>],
        extra_tokens: &[String],
    ) -> Self {
        const SKIP_DIRS: &[&str] = &[
            "certificates",
            "graphics",
            "luts",
            "temp",
            "backup",
            "$recycle.bin",
            "system volume information",
        ];
        const SKIP_FILE_EXTS: &[&str] = &[
            "mnt", "lck", "txt", "log", "ini", "xml", "db", "mdf", "ldf", "cer", "crt", "lut",
            "bak", "tmp", "cfg", "dat",
        ];
        const PREFERRED_REPOS: &[&str] = &[
            "images",
            "originals",
            "patients",
            "data",
            "dicom",
            "storage",
            "store",
            "files",
            "media",
            "xrays",
            "studies",
            "archive",
            "thumbs",
            "thumbnails",
        ];
        const MAX_DIRS: usize = 140;

        fn record_file(p: PathBuf, idx: &mut UncPatientIndex) {
            let ext_lc = p
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if SKIP_FILE_EXTS.contains(&ext_lc.as_str()) {
                return;
            }
            if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                idx.by_name
                    .entry(name.to_ascii_lowercase())
                    .or_insert_with(|| p.clone());
            }
            if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                let stem_lc = stem.to_ascii_lowercase();
                idx.by_stem
                    .entry(stem_lc.clone())
                    .or_insert_with(|| p.clone());
                if let Some((num_id, is_thumb)) = extract_numeric_file_id(&stem_lc) {
                    if !is_thumb {
                        idx.by_numeric_id.insert(num_id, p);
                    } else {
                        idx.by_numeric_id.entry(num_id).or_insert(p);
                    }
                }
            }
        }

        fn index_dir(
            dir: &Path,
            depth: u8,
            max_depth: u8,
            dirs_visited: &mut usize,
            idx: &mut UncPatientIndex,
        ) {
            if *dirs_visited >= MAX_DIRS {
                return;
            }
            *dirs_visited += 1;
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for e in entries.flatten() {
                let p = e.path();
                if p.is_dir() && depth < max_depth {
                    index_dir(&p, depth + 1, max_depth, dirs_visited, idx);
                } else if p.is_file() {
                    record_file(p, idx);
                }
            }
        }

        let mut idx = Self {
            by_name: HashMap::new(),
            by_stem: HashMap::new(),
            by_numeric_id: HashMap::new(),
            sample_entries: Vec::new(),
        };
        if share_root.as_os_str().is_empty() {
            return idx;
        }

        let expanded_keys: Vec<String> = expand_patient_keys(patient_keys)
            .into_iter()
            .map(|k| k.to_ascii_lowercase())
            .collect();
        let mut pat_buckets: Vec<String> = Vec::new();
        for k in patient_keys {
            if let Ok(n) = k.trim().parse::<u64>() {
                for b in [(n / 1000).to_string(), (n / 100).to_string()] {
                    if !pat_buckets.contains(&b) {
                        pat_buckets.push(b);
                    }
                }
            }
        }

        let img_ids_lc: Vec<String> = image_ord_ids
            .iter()
            .map(|k| k.trim().to_ascii_lowercase())
            .filter(|k| !k.is_empty())
            .collect();
        let mut img_buckets: Vec<String> = Vec::new();
        for k in image_ord_ids {
            if let Ok(id) = k.trim().parse::<u64>() {
                for b in [
                    (id / 1000).to_string(),
                    (id / 100).to_string(),
                    (id / 10000).to_string(),
                    format!("{:04}", id / 1000),
                    format!("{:03}", id / 1000),
                    format!("{:02}", id / 1000),
                    ((id / 1000) * 1000).to_string(),
                    format!("{:02x}", (id >> 8) & 0xff),
                ] {
                    if !img_buckets.iter().any(|x| x.eq_ignore_ascii_case(&b)) {
                        img_buckets.push(b.to_ascii_lowercase());
                    }
                }
            }
        }

        let last_lc = last_name.trim().to_ascii_lowercase();
        let mut date_tokens: Vec<String> = Vec::new();
        for dt in exam_dates {
            for t in [
                dt.format("%Y").to_string(),
                dt.format("%Y-%m-%d").to_string(),
                dt.format("%Y%m%d").to_string(),
            ] {
                if !date_tokens.contains(&t) {
                    date_tokens.push(t);
                }
            }
        }
        let extra_lc: Vec<String> = extra_tokens
            .iter()
            .map(|t| t.to_ascii_lowercase())
            .collect();

        // Step 1: Collect all non-system top-level directories FIRST (so audlog.txt* never hides them)
        let mut top_dirs: Vec<(String, PathBuf)> = Vec::new();
        let mut root_files: Vec<PathBuf> = Vec::new();
        let mut dirs_visited = 1usize;
        if let Ok(entries) = std::fs::read_dir(share_root) {
            for e in entries.flatten() {
                let p = e.path();
                let name = e.file_name().to_string_lossy().to_string();
                let name_lc = name.to_ascii_lowercase();
                if p.is_dir() {
                    if name_lc.starts_with("mssql") || SKIP_DIRS.contains(&name_lc.as_str()) {
                        continue;
                    }
                    top_dirs.push((name, p));
                } else if p.is_file() {
                    root_files.push(p);
                }
            }
        }
        top_dirs.sort_by(|(a, _), (b, _)| a.cmp(b));
        for (name, _) in top_dirs.iter().take(24) {
            idx.sample_entries.push(format!("{name}/"));
        }
        // Sample up to 12 sub-entries from inside the first 3 top-level directories
        let mut sub_samples = 0usize;
        for (dname, dp) in top_dirs.iter().take(3) {
            if sub_samples >= 12 || dirs_visited >= MAX_DIRS {
                break;
            }
            if let Ok(entries) = std::fs::read_dir(dp) {
                for e in entries.flatten().take(6) {
                    if sub_samples >= 12 {
                        break;
                    }
                    let nm = e.file_name().to_string_lossy().to_string();
                    let suffix = if e.path().is_dir() { "/" } else { "" };
                    idx.sample_entries.push(format!("{dname}/{nm}{suffix}"));
                    sub_samples += 1;
                }
            }
        }
        for rf in root_files {
            if idx.sample_entries.len() < 24 {
                if let Some(nm) = rf.file_name().and_then(|n| n.to_str()) {
                    idx.sample_entries.push(nm.to_string());
                }
            }
            record_file(rf, &mut idx);
        }

        // Prioritize repository roots if > 20 top-level dirs exist
        let mut repo_roots: Vec<PathBuf> = Vec::new();
        if top_dirs.len() <= 20 {
            for (_, p) in &top_dirs {
                repo_roots.push(p.clone());
            }
        } else {
            for (name, p) in &top_dirs {
                let nl = name.to_ascii_lowercase();
                if PREFERRED_REPOS.iter().any(|r| nl.contains(r))
                    || expanded_keys.iter().any(|k| nl == *k)
                    || img_buckets.iter().any(|b| nl == *b)
                    || date_tokens.iter().any(|d| nl == *d)
                {
                    repo_roots.push(p.clone());
                }
            }
        }

        for repo in &repo_roots {
            if dirs_visited >= MAX_DIRS {
                break;
            }
            dirs_visited += 1;
            let mut subdirs: Vec<(String, PathBuf)> = Vec::new();
            if let Ok(entries) = std::fs::read_dir(repo) {
                for e in entries.flatten() {
                    let p = e.path();
                    if p.is_file() {
                        record_file(p, &mut idx);
                    } else if p.is_dir() {
                        let name_lc = e.file_name().to_string_lossy().to_ascii_lowercase();
                        if !name_lc.starts_with("mssql") && !SKIP_DIRS.contains(&name_lc.as_str()) {
                            subdirs.push((name_lc, p));
                        }
                    }
                }
            }

            let small_hierarchy = top_dirs.len() <= 8 && subdirs.len() <= 15;
            for (sub_lc, sub_p) in &subdirs {
                if dirs_visited >= MAX_DIRS {
                    break;
                }
                let matches_key = expanded_keys.iter().any(|k| {
                    *sub_lc == *k
                        || (k.len() >= 2
                            && (sub_lc.starts_with(k)
                                || sub_lc.ends_with(k)
                                || sub_lc.contains(&format!("_{k}"))
                                || sub_lc.contains(&format!("{k}_"))))
                }) || pat_buckets.iter().any(|b| *sub_lc == *b);
                let matches_img =
                    img_ids_lc.iter().any(|i| *sub_lc == *i) || img_buckets.iter().any(|b| *sub_lc == *b);
                let matches_last = last_lc.len() >= 2 && sub_lc.contains(&last_lc);
                let matches_letter =
                    sub_lc.len() == 1 && !last_lc.is_empty() && last_lc.starts_with(sub_lc.as_str());
                let matches_date = date_tokens.iter().any(|d| *sub_lc == *d || sub_lc.contains(d));
                let matches_tok = extra_lc.iter().any(|t| *sub_lc == *t);

                if matches_key || matches_img || matches_last || matches_date || matches_tok || small_hierarchy {
                    index_dir(sub_p, 0, 2, &mut dirs_visited, &mut idx);
                } else if matches_letter {
                    if let Ok(l_entries) = std::fs::read_dir(sub_p) {
                        dirs_visited += 1;
                        for le in l_entries.flatten() {
                            let lp = le.path();
                            let lnm = le.file_name().to_string_lossy().to_ascii_lowercase();
                            if lp.is_dir()
                                && (lnm.contains(&last_lc)
                                    || expanded_keys.iter().any(|k| lnm == *k))
                            {
                                index_dir(&lp, 0, 2, &mut dirs_visited, &mut idx);
                            }
                        }
                    }
                }
            }

            // Direct probes inside repo root for patient key, buckets, and YYYY\MM\DD
            for key in expand_patient_keys(patient_keys) {
                if dirs_visited >= MAX_DIRS {
                    break;
                }
                index_dir(&repo.join(&key), 0, 2, &mut dirs_visited, &mut idx);
                if let Ok(key_num) = key.parse::<u64>() {
                    let bucket = (key_num / 1000).to_string();
                    index_dir(&repo.join(&bucket).join(&key), 0, 2, &mut dirs_visited, &mut idx);
                }
            }
            for bucket in &img_buckets {
                if dirs_visited >= MAX_DIRS {
                    break;
                }
                index_dir(&repo.join(bucket), 0, 1, &mut dirs_visited, &mut idx);
            }
            for dt in exam_dates {
                if dirs_visited >= MAX_DIRS {
                    break;
                }
                let y = dt.format("%Y").to_string();
                let m = dt.format("%m").to_string();
                let d = dt.format("%d").to_string();
                index_dir(&repo.join(&y).join(&m).join(&d), 0, 1, &mut dirs_visited, &mut idx);
            }
        }
        idx
    }
}

fn clean_fk_id(s: &str) -> String {
    let t = s.trim();
    if t.is_empty() || t == "0" || t == "-1" {
        String::new()
    } else {
        t.to_string()
    }
}

fn is_non_image_ext(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "mnt"
            | "lck"
            | "txt"
            | "log"
            | "ini"
            | "xml"
            | "db"
            | "mdf"
            | "ldf"
            | "cer"
            | "crt"
            | "lut"
            | "bak"
            | "tmp"
            | "cfg"
            | "dat"
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum DirectOrdProbe {
    ImageFile(PathBuf),
    MountContainer,
    NotFound,
}

fn probe_direct_ord_file(share_root: &Path, ipk: &str) -> DirectOrdProbe {
    let id = ipk.trim();
    if share_root.as_os_str().is_empty() || id.is_empty() {
        return DirectOrdProbe::NotFound;
    }
    let images_sub = share_root.join("Images");
    let dirs = [share_root, images_sub.as_path()];
    for dir in dirs {
        for cand_name in [
            format!("img{id}.tig"),
            format!("{id}.tig"),
            format!("img{id}.dcm"),
            format!("img{id}.jpg"),
            format!("img{id}.tif"),
        ] {
            let p = dir.join(cand_name);
            if p.is_file() {
                return DirectOrdProbe::ImageFile(p);
            }
        }
    }
    for dir in dirs {
        if dir.join(format!("img{id}.mnt")).is_file() {
            return DirectOrdProbe::MountContainer;
        }
    }
    DirectOrdProbe::NotFound
}

fn probe_direct_file_with_exts(path: &Path) -> Option<PathBuf> {
    if path.is_file() {
        return Some(path.to_path_buf());
    }
    if path.extension().is_none() {
        let base_str = path.to_string_lossy();
        for ext in [".tig", ".dcm", ".jpg", ".jpeg", ".tif", ".tiff", ".png", ".bmp"] {
            let cand = PathBuf::from(format!("{base_str}{ext}"));
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

fn resolve_row_image_path(
    share_root: &Path,
    candidates: &[String],
    ipk: &str,
    patient_keys: &[String],
    all_image_ord_ids: &[String],
    last_name: &str,
    exam_dates: &[DateTime<Utc>],
    extra_tokens: &[String],
    idx_cache: &mut Option<UncPatientIndex>,
) -> PathBuf {
    let fallback = candidates
        .first()
        .map(|s| share_root.join(s.trim_start_matches(['\\', '/'])))
        .unwrap_or_else(|| share_root.to_path_buf());

    // Pass 1: fast direct relative / stripped-marker checks (with extension probing even without slashes)
    for raw_file in candidates {
        let p = Path::new(raw_file);
        if p.is_absolute() && is_safe_unc_path_for_root(p, share_root) {
            if let Some(hit) = probe_direct_file_with_exts(p) {
                return hit;
            }
        }

        let clean = raw_file.trim_start_matches(['\\', '/']);
        if let Some(hit) = probe_direct_file_with_exts(&share_root.join(clean)) {
            return hit;
        }
        if let Some(hit) = probe_direct_file_with_exts(&share_root.join("Images").join(clean)) {
            return hit;
        }

        let lower = raw_file.to_ascii_lowercase();
        let mut markers: Vec<String> = Vec::with_capacity(6);
        if let Some(share_name) = share_root.file_name().and_then(|n| n.to_str()) {
            let sn = share_name.trim().to_ascii_lowercase();
            if !sn.is_empty() {
                markers.push(format!("{sn}\\"));
                markers.push(format!("{sn}/"));
            }
        }
        markers.push("images\\".to_string());
        markers.push("images/".to_string());
        markers.push("dicom\\".to_string());
        markers.push("dicom/".to_string());
        for marker in &markers {
            if let Some(idx) = lower.find(marker.as_str()) {
                let tail = raw_file[idx + marker.len()..].trim_start_matches(['\\', '/']);
                if let Some(hit) = probe_direct_file_with_exts(&share_root.join(tail)) {
                    return hit;
                }
                if let Some(hit) = probe_direct_file_with_exts(&share_root.join("Images").join(tail))
                {
                    return hit;
                }
            }
        }
    }

    // Pass 2: build/reuse O(1) bounded UNC directory index (handles OrdID buckets, date, name, key, UIDs)
    let idx = idx_cache.get_or_insert_with(|| {
        UncPatientIndex::build(
            share_root,
            patient_keys,
            all_image_ord_ids,
            last_name,
            exam_dates,
            extra_tokens,
        )
    });

    if let Ok(ipk_num) = ipk.trim().parse::<u64>() {
        if let Some(hit) = idx.by_numeric_id.get(&ipk_num) {
            return hit.clone();
        }
    }

    for raw_file in candidates {
        let p = Path::new(raw_file);
        if let Some(fname) = p.file_name().and_then(|n| n.to_str()) {
            let mut variants = vec![fname.to_ascii_lowercase()];
            if fname.chars().all(|c| c.is_ascii_digit()) {
                for width in [6usize, 8usize] {
                    if fname.len() < width {
                        variants.push(format!("{:0>width$}", fname, width = width));
                    }
                }
            }
            for v in &variants {
                if let Some(hit) = idx.by_name.get(v) {
                    return hit.clone();
                }
                if let Some(hit) = idx.by_stem.get(v) {
                    return hit.clone();
                }
            }
            if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                let sl = stem.to_ascii_lowercase();
                if let Some(hit) = idx.by_stem.get(&sl) {
                    return hit.clone();
                }
            }
        }
    }

    fallback
}

#[cfg(test)]
fn resolve_unc_image_path(share_root: &Path, raw_file: &str, patient_keys: &[String]) -> PathBuf {
    let mut cache = None;
    resolve_row_image_path(
        share_root,
        &[raw_file.to_string()],
        "",
        patient_keys,
        &[],
        "",
        &[],
        &[],
        &mut cache,
    )
}

fn scan_unc_patient_folder(share_root: &Path, patient_keys: &[String]) -> Vec<PathBuf> {
    fn collect_images_in_dir(dir: &Path, depth: u8, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() && depth < 2 {
                collect_images_in_dir(&p, depth + 1, out);
            } else if p.is_file() {
                let ext = p
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if matches!(
                    ext.as_str(),
                    "tig" | "png" | "jpg" | "jpeg" | "tif" | "tiff" | "bmp" | "dcm" | "dicom"
                ) {
                    out.push(p);
                }
            }
        }
    }

    let mut found = Vec::new();
    const SUBDIRS: &[&str] = &["Images", "Data", "DICOM", "Patients"];
    for key in expand_patient_keys(patient_keys) {
        collect_images_in_dir(&share_root.join(&key), 0, &mut found);
        for sub in SUBDIRS {
            collect_images_in_dir(&share_root.join(sub).join(&key), 0, &mut found);
        }
        if !found.is_empty() {
            break;
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pick_patient_pk_avoids_provider_id_and_handles_missing_patientid() {
        let cols = vec![
            "ProviderID".to_string(),
            "PatID".to_string(),
            "LastName".to_string(),
            "FirstName".to_string(),
            "DOB".to_string(),
        ];
        assert_eq!(pick_patient_pk_col(&cols), Some("PatID"));
        assert_eq!(pick_patient_chart_col(&cols, "PatID"), "PatID");

        let cols2 = vec![
            "DoctorID".to_string(),
            "ClinicID".to_string(),
            "PersonKey".to_string(),
            "LastName".to_string(),
            "FirstName".to_string(),
        ];
        assert_eq!(pick_patient_pk_col(&cols2), Some("PersonKey"));
    }

    #[test]
    fn test_pick_file_col_avoids_filesize_and_picks_exact() {
        let cols = vec![
            "FileSize".to_string(),
            "FileType".to_string(),
            "FileName".to_string(),
            "PatientID".to_string(),
        ];
        assert_eq!(pick_file_col(&cols), Some("FileName"));

        let cols_no_file = vec!["FileSize".to_string(), "FileType".to_string()];
        assert_eq!(pick_file_col(&cols_no_file), None);
    }

    #[test]
    fn test_filter_patients_in_memory_and_sql_where() {
        let mut p1 = Patient::new("1001", "Sam", "Smith");
        p1.pms_id = "1001".into();
        let mut p2 = Patient::new("2001", "Alice", "Brown");
        p2.pms_id = "2001".into();
        let mut p3 = Patient::new("2002", "John", "Brown");
        p3.pms_id = "2002".into();
        let mut p4 = Patient::new("3001", "Mark", "Adams");
        p4.pms_id = "3001".into();
        let all = vec![p4, p3, p1, p2];

        let res_comma = filter_patients_in_memory(&all, "Brown,  ", false);
        assert_eq!(res_comma.len(), 2);
        assert_eq!(res_comma[0].first_name, "Alice");
        assert_eq!(res_comma[1].first_name, "John");

        let res_comma_first = filter_patients_in_memory(&all, "Brown, J", false);
        assert_eq!(res_comma_first.len(), 1);
        assert_eq!(res_comma_first[0].first_name, "John");

        let res_s = filter_patients_in_memory(&all, "s", false);
        assert_eq!(res_s.len(), 1);
        assert_eq!(res_s[0].last_name, "Smith");

        let res_id = filter_patients_in_memory(&all, "100", true);
        assert_eq!(res_id.len(), 1);
        assert_eq!(res_id[0].patient_id_number, "1001");

        let w_comma = patient_search_where_clause(
            "PatID",
            "ChartID",
            "LastName",
            "FirstName",
            "Brown,  ",
            false,
            true,
        );
        assert!(w_comma.contains("LTRIM(RTRIM([LastName])) LIKE 'Brown%'"));
        assert!(!w_comma.contains("[FirstName]"));

        let w_s = patient_search_where_clause(
            "PatID",
            "ChartID",
            "LastName",
            "FirstName",
            "s",
            false,
            true,
        );
        assert!(w_s.contains("LTRIM(RTRIM([LastName])) LIKE 's%'"));
        assert!(!w_s.contains("%s%"));

        let w_bj = patient_search_where_clause(
            "PatID",
            "ChartID",
            "LastName",
            "FirstName",
            "Brown, J",
            false,
            true,
        );
        assert!(w_bj.contains("LTRIM(RTRIM([LastName])) LIKE 'Brown%'"));
        assert!(w_bj.contains("LTRIM(RTRIM([FirstName])) LIKE 'J%'"));

        let w_id = patient_search_where_clause(
            "PatID",
            "ChartID",
            "LastName",
            "FirstName",
            "100",
            true,
            true,
        );
        assert!(w_id.contains("LIKE '100%'"));
    }

    #[test]
    fn test_image_table_candidates_0_1_and_2_hop_dicom() {
        let mut schema: SchemaMap = HashMap::new();
        schema.insert(
            ("dbo".into(), "DeletedImages".into()),
            vec!["ImageID".into(), "PatientID".into(), "FileName".into()],
        );
        schema.insert(
            ("dbo".into(), "Images".into()),
            vec![
                "ImageID".into(),
                "PatientID".into(),
                "FileName".into(),
                "CreatedDate".into(),
            ],
        );
        schema.insert(
            ("dbo".into(), "Studies".into()),
            vec![
                "StudyID".into(),
                "PatientID".into(),
                "StudyDate".into(),
                "StudyDescription".into(),
            ],
        );
        schema.insert(
            ("dbo".into(), "StudyImages".into()),
            vec!["ID".into(), "StudyID".into(), "ImagePath".into()],
        );
        schema.insert(
            ("dbo".into(), "Series".into()),
            vec![
                "SeriesID".into(),
                "StudyID".into(),
                "SeriesDescription".into(),
            ],
        );
        schema.insert(
            ("dbo".into(), "Instances".into()),
            vec!["InstanceID".into(), "SeriesID".into(), "ObjectFile".into()],
        );

        let mut sorted: Vec<(&(String, String), &Vec<String>)> = schema.iter().collect();
        sorted.sort_by(|((_, a), _), ((_, b), _)| a.cmp(b));
        let cands = build_image_table_candidates(&sorted);

        let direct = cands.iter().find(|c| c.table == "Images").unwrap();
        assert!(matches!(direct.join_spec, JoinSpec::Direct));
        assert_eq!(cands[0].table, "Images");

        let one_hop = cands.iter().find(|c| c.table == "StudyImages").unwrap();
        assert!(matches!(one_hop.join_spec, JoinSpec::OneHop { .. }));

        let two_hop = cands.iter().find(|c| c.table == "Instances").unwrap();
        assert!(matches!(two_hop.join_spec, JoinSpec::TwoHop { .. }));
        let sql = build_image_select_sql(two_hop, "'1001'");
        assert!(sql.contains("INNER JOIN [dbo].[Series] m"));
        assert!(sql.contains("INNER JOIN [dbo].[Studies] s"));
        assert!(sql.contains("SeriesDescription"));
        assert!(sql.contains("StudyDescription"));
        assert!(sql.contains("StudyDate"));
    }

    #[test]
    fn test_resolve_unc_extensions_dir_join_and_zero_padded_folder() {
        let tmp = std::env::temp_dir().join(format!("tsix_unc_test_{}", Uuid::new_v4()));
        let pat_dir = tmp.join("DICOM").join("001001");
        std::fs::create_dir_all(&pat_dir).unwrap();
        let sample = pat_dir.join("img_01.dcm");
        std::fs::write(&sample, b"DICM").unwrap();

        let keys = vec!["1001".to_string()];
        // Extensionless name in SQL should resolve to `.dcm` inside zero-padded DICOM folder
        let resolved = resolve_unc_image_path(&tmp, "img_01", &keys);
        assert_eq!(resolved, sample);

        // dir_col + file_col combining
        assert_eq!(combine_dir_and_file(r"Images\1001\", "bw1.jpg"), r"Images\1001\bw1.jpg");

        let scanned = scan_unc_patient_folder(&tmp, &keys);
        assert_eq!(scanned.len(), 1);
        assert_eq!(scanned[0], sample);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_parse_sql_date_dicom_format() {
        assert_eq!(
            parse_sql_date("19421223"),
            NaiveDate::from_ymd_opt(1942, 12, 23)
        );
        assert_eq!(
            parse_sql_date("20190629"),
            NaiveDate::from_ymd_opt(2019, 6, 29)
        );
        assert_eq!(
            parse_sql_date("2019-06-29"),
            NaiveDate::from_ymd_opt(2019, 6, 29)
        );
        assert_eq!(
            parse_sql_date("06/29/2019"),
            NaiveDate::from_ymd_opt(2019, 6, 29)
        );
    }

    #[test]
    fn test_ordid_schema_and_key_isolation() {
        let mut schema: SchemaMap = HashMap::new();
        schema.insert(
            ("dbo".into(), "AnatomicalRegions".into()),
            vec!["AppType".into(), "GroupID".into(), "OrdID".into(), "DisplayName".into()],
        );
        schema.insert(
            ("dbo".into(), "Archive".into()),
            vec!["OrdID".into(), "ArchiveType".into(), "ArchiveDate".into(), "ArchivePath".into()],
        );
        schema.insert(
            ("dbo".into(), "Calibration".into()),
            vec!["DeviceType".into(), "SourceHash".into(), "SourceName".into()],
        );
        schema.insert(
            ("dbo".into(), "DICOM".into()),
            vec!["OrdID".into(), "DICOMType".into(), "AETitle".into()],
        );
        schema.insert(
            ("dbo".into(), "ExamDates".into()),
            vec!["OrdID".into(), "LastExamDate".into()],
        );
        schema.insert(
            ("dbo".into(), "Patients".into()),
            vec![
                "OrdID".into(),
                "PatientID".into(),
                "LastName".into(),
                "FirstName".into(),
                "BirthDate".into(),
                "ProviderOrdID".into(),
            ],
        );
        schema.insert(
            ("dbo".into(), "Mounts".into()),
            vec!["OrdID".into(), "PatientOrdID".into(), "DisplayName".into()],
        );
        schema.insert(
            ("dbo".into(), "Images".into()),
            vec![
                "OrdID".into(),
                "PatientOrdID".into(),
                "MountOrdID".into(),
                "FileName".into(),
                "ImageDate".into(),
                "BodyPart".into(),
                "BodyView".into(),
                "Teeth".into(),
                "HoleIndex".into(),
                "ArchiveOrdID".into(),
            ],
        );
        schema.insert(
            ("dbo".into(), "Exams".into()),
            vec![
                "OrdID".into(),
                "PatientOrdID".into(),
                "ExamDate".into(),
                "DisplayName".into(),
            ],
        );
        schema.insert(
            ("dbo".into(), "ExamImages".into()),
            vec!["OrdID".into(), "ExamOrdID".into(), "ImageFile".into()],
        );

        let pat_cols = schema.get(&("dbo".into(), "Patients".into())).unwrap();
        assert_eq!(pick_patient_pk_col(pat_cols), Some("OrdID"));
        assert_eq!(pick_patient_chart_col(pat_cols, "OrdID"), "PatientID");

        let mut sorted: Vec<(&(String, String), &Vec<String>)> = schema.iter().collect();
        sorted.sort_by(|((_, a), _), ((_, b), _)| a.cmp(b));
        let cands = build_image_table_candidates(&sorted);

        assert!(!cands.iter().any(|c| c.table == "Archive"));
        assert!(!cands.iter().any(|c| c.table == "Calibration"));
        assert!(!cands.iter().any(|c| c.table == "DICOM"));

        let imgs = &cands[0];
        assert_eq!(imgs.table, "Images");
        assert_eq!(imgs.pk_col, "OrdID");
        assert_eq!(imgs.pat_filter_col, "PatientOrdID");
        assert_eq!(imgs.key_kind, PatKeyKind::OrdKey);
        assert_eq!(imgs.tooth_col.as_deref(), Some("Teeth"));
        assert_eq!(imgs.body_col.as_deref(), Some("BodyView"));
        assert_eq!(imgs.archive_fk_col.as_deref(), Some("ArchiveOrdID"));

        let exam_imgs = cands.iter().find(|c| c.table == "ExamImages").unwrap();
        let esql = build_image_select_sql(exam_imgs, "'542'");
        assert!(esql.contains("SELECT TOP 500"));
        assert!(esql.contains("ON i.[ExamOrdID] = p.[OrdID]"));
        assert!(esql.contains("WHERE p.[PatientOrdID] IN ('542')"));

        let keys = vec!["542".into(), "ABC-1001".into()];
        assert_eq!(filter_keys_for_column(&keys, "PatientOrdID"), vec!["542"]);
        assert_eq!(
            filter_keys_for_column(&keys, "ChartID"),
            vec!["542", "ABC-1001"]
        );
    }

    #[test]
    fn test_resolve_bare_stem_and_amp_t_tokens_and_date_folders() {
        let tmp = std::env::temp_dir().join(format!("tsix_ampt_test_{}", Uuid::new_v4()));
        let date_dir = tmp.join("Images").join("2026").join("10").join("09");
        let pat_dir = tmp.join("Images").join("001001");
        std::fs::create_dir_all(&date_dir).unwrap();
        std::fs::create_dir_all(&pat_dir).unwrap();

        let date_file = date_dir.join("202610098347.jpg");
        std::fs::write(&date_file, b"jpg").unwrap();
        let dcm_file = tmp.join("Images").join("123456&t987654321&t202610098347.dcm");
        std::fs::write(&dcm_file, b"DICM").unwrap();
        let ord_file = pat_dir.join("00015823.png");
        std::fs::write(&ord_file, b"png").unwrap();

        let dt = parse_sql_datetime("2026-10-09 15:47:00").unwrap();
        let mut cache = None;

        // 1. Bare extensionless stem resolved inside Images\YYYY\MM\DD
        let c1 = build_row_locator_candidates("202610098347", "", &[], "999");
        let r1 = resolve_row_image_path(&tmp, &c1, "999", &["1001".into()], &["999".into()], "Brown", &[dt], &[], &mut cache);
        assert_eq!(r1, date_file);

        // 2. &t-delimited composite string with .dcm extension on disk
        let c2 = build_row_locator_candidates("123456&t987654321&t202610098347", "", &[], "999");
        let r2 = resolve_row_image_path(&tmp, &c2, "999", &["1001".into()], &["999".into()], "Brown", &[dt], &[], &mut cache);
        assert_eq!(r2, dcm_file);

        // 3. Primary column doesn't match a file, extra locator / OrdID resolves inside Images\001001
        let extras = vec![("DiskFile".to_string(), "00015823.png".to_string())];
        let c3 = build_row_locator_candidates("nomatch_hash", "", &extras, "15823");
        let r3 = resolve_row_image_path(&tmp, &c3, "15823", &["1001".into()], &["15823".into()], "Brown", &[dt], &[], &mut cache);
        assert_eq!(r3, ord_file);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_decode_32bit_tooth_bitmask() {
        assert_eq!(
            decode_tooth_value("11100000000000000000000000000111"),
            "1-3, 30-32"
        );
        assert_eq!(
            decode_tooth_value("00000001100000000000000000000000"),
            "8-9"
        );
        assert_eq!(
            decode_tooth_value("00000000000001000010000000000000"),
            "14, 19"
        );
        assert_eq!(decode_tooth_value("00000000000000000000000000000000"), "");
    }

    #[test]
    fn test_encode_tooth_bitmask_roundtrip() {
        assert_eq!(
            encode_tooth_bitmask("1-3, 30-32"),
            "11100000000000000000000000000111"
        );
        assert_eq!(
            decode_tooth_value(&encode_tooth_bitmask("1-3, 30-32")),
            "1-3, 30-32"
        );
        assert_eq!(
            decode_tooth_value(&encode_tooth_bitmask("#14, #19")),
            "14, 19"
        );
        assert_eq!(
            encode_tooth_bitmask(""),
            "00000000000000000000000000000000"
        );
    }

    #[test]
    fn test_oid_amp_t_uses_dots_and_ordid_bucket_numeric_lookup() {
        let mut schema: SchemaMap = HashMap::new();
        schema.insert(
            ("dbo".into(), "Images".into()),
            vec![
                "OrdID".into(),
                "PatientOrdID".into(),
                "MountOrdID".into(),
                "Created".into(),
                "AnatomicalRegion".into(),
                "BodyPart".into(),
                "BodyView".into(),
                "SOPInstanceUID".into(),
                "IsDeleted".into(),
                "RejectedOrdID".into(),
                "FlipLeftRight".into(),
                "RotationAngle".into(),
            ],
        );
        let mut sorted: Vec<(&(String, String), &Vec<String>)> = schema.iter().collect();
        sorted.sort_by(|((_, a), _), ((_, b), _)| a.cmp(b));
        let cands = build_image_table_candidates(&sorted);
        let imgs = &cands[0];
        assert_eq!(imgs.pk_col, "OrdID");
        assert_eq!(imgs.file_col, "OrdID");
        assert_eq!(imgs.date_col.as_deref(), Some("Created"));
        assert_eq!(imgs.tooth_col.as_deref(), Some("AnatomicalRegion"));
        assert_eq!(imgs.del_col.as_deref(), Some("IsDeleted"));
        assert_eq!(imgs.rej_col.as_deref(), Some("RejectedOrdID"));

        let oid_cands = build_row_locator_candidates("2&t25&t12345&t99", "", &[], "9002");
        assert!(oid_cands.iter().any(|c| c == "2.25.12345.99"));
        assert!(!oid_cands.iter().any(|c| c.contains('\\')));

        let tmp = std::env::temp_dir().join(format!("tsix_bucket_test_{}", Uuid::new_v4()));
        let bucket_dir = tmp.join("Originals").join("0009");
        std::fs::create_dir_all(&bucket_dir).unwrap();
        for i in 0..20 {
            let _ = std::fs::write(tmp.join(format!("audlog.txt.{i}")), b"log");
        }
        let target = bucket_dir.join("IMG_00009002_org.tif");
        std::fs::write(&target, b"tif").unwrap();

        let mut cache = None;
        let resolved = resolve_row_image_path(
            &tmp,
            &["9002".into()],
            "9002",
            &["42".into()],
            &["9002".into()],
            "Smith",
            &[],
            &[],
            &mut cache,
        );
        assert_eq!(resolved, target);
        let idx = cache.unwrap();
        assert!(idx.sample_entries.iter().any(|s| s == "Originals/"));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_direct_img_tig_and_mnt_probe_and_fk_cleanup() {
        let tmp = std::env::temp_dir().join(format!("tsix_direct_ord_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();
        let tig_file = tmp.join("img99001.tig");
        let lck_file = tmp.join("img99001.lck");
        let mnt_file = tmp.join("img99002.mnt");
        std::fs::write(&tig_file, b"II*\0").unwrap();
        std::fs::write(&lck_file, b"lock").unwrap();
        std::fs::write(&mnt_file, b"<DictionaryOfInt32Rectangle/>").unwrap();

        assert_eq!(
            probe_direct_ord_file(&tmp, "99001"),
            DirectOrdProbe::ImageFile(tig_file)
        );
        assert_eq!(
            probe_direct_ord_file(&tmp, "99002"),
            DirectOrdProbe::MountContainer
        );
        assert_eq!(
            probe_direct_ord_file(&tmp, "99999"),
            DirectOrdProbe::NotFound
        );
        assert_eq!(clean_fk_id("0"), "");
        assert_eq!(clean_fk_id("-1"), "");
        assert_eq!(clean_fk_id("  "), "");
        assert_eq!(clean_fk_id(" 99002 "), "99002");

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
