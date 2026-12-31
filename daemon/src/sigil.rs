//! Sigil-Hvnt3r: the Rune side of the daemon.
//!
//! * Cell sightings from [`rayhunter::cells::CellTracker`] (fed by the diag thread whether or not a
//!   recording is running) and Stingray alerts from the analyzers go into one [`SigilHub`].
//! * `GET /api/sigil/stream` is a never-ending NDJSON stream for Rune: an `info` line, then `cell`,
//!   `alert` and `gps` lines as they happen. It is plain HTTP over the Orbic's USB (RNDIS) or Wi-Fi
//!   network, so Rune needs no driver.
//! * `GET /api/sigil/cells` is a snapshot (serving cell, recent sightings, recent alerts) for the
//!   web UI and for anything that would rather poll.
//! * Every sighting is also appended to a CSV under `<qmdl_store>/../sigil-cells/`, so the Orbic is a
//!   wardriver on its own: the position is the last fix posted to `/api/gps` (by Rune, a phone's
//!   browser or anything else), or empty.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;

use axum::Json;
use axum::body::Body;
use axum::extract::State;
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
use axum::response::{IntoResponse, Response};
use log::{info, warn};
use rayhunter::analysis::analyzer::EventType;
use rayhunter::cells::{CellSighting, CellTracker};
use rayhunter::diag::Message;
use serde::Serialize;
use tokio::io::AsyncWriteExt;
use tokio::sync::{Mutex, broadcast};

use crate::server::ServerState;

static HUB: std::sync::RwLock<Option<Arc<SigilHub>>> = std::sync::RwLock::new(None);

/// The running daemon's hub, for code that isn't handed one (the display drivers).
pub fn global() -> Option<Arc<SigilHub>> {
    HUB.read().ok()?.clone()
}

pub fn set_global(hub: Arc<SigilHub>) {
    if let Ok(mut h) = HUB.write() {
        *h = Some(hub);
    }
}

pub const FW: &str = concat!("sigil-hvnt3r/", env!("CARGO_PKG_VERSION"));
const RECENT_CELLS: usize = 200;
const RECENT_ALERTS: usize = 50;

#[derive(Clone, Debug, Serialize)]
pub struct Alert {
    pub at: i64,
    /// "Low", "Medium" or "High".
    pub severity: EventType,
    pub message: String,
}

#[derive(Serialize)]
pub struct Snapshot {
    pub fw: &'static str,
    pub serving: Option<CellSighting>,
    pub cells: Vec<CellSighting>,
    pub alerts: Vec<Alert>,
    pub known_cells: usize,
    pub total: u64,
}

struct Inner {
    tracker: CellTracker,
    serving: Option<CellSighting>,
    recent: VecDeque<CellSighting>,
    alerts: VecDeque<Alert>,
    total: u64,
    gps: Option<(f64, f64, i64)>,
    csv: Option<tokio::fs::File>,
    csv_failed: bool,
}

pub struct SigilHub {
    inner: Mutex<Inner>,
    lines: broadcast::Sender<String>,
    cells_dir: PathBuf,
}

/// One line of the stream, in the shape Rune's board links already read (`{"t":"cell",...}`).
#[derive(Serialize)]
struct CellLine {
    t: &'static str,
    rat: &'static str,
    earfcn: u32,
    pci: u16,
    band: u16,
    mhz: f64,
    duplex: &'static str,
    serving: bool,
    /// Rune's signal field. For Sigil-Hvnt3r it is RSRP in dBm (`unit` says so), unlike
    /// sigil-scope's relative dB.
    #[serde(skip_serializing_if = "Option::is_none")]
    sig: Option<f32>,
    unit: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    rsrp: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rsrq: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rssi: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mcc: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mnc: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mncd: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tac: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ci: Option<u32>,
    at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    lat: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lon: Option<f64>,
}

fn cell_line(s: &CellSighting, gps: Option<(f64, f64, i64)>) -> String {
    // Only stamp a position the device itself was given recently; otherwise Rune uses its own fix.
    let pos = gps.filter(|g| (s.at - g.2).abs() <= 30);
    let line = CellLine {
        t: "cell",
        rat: "lte",
        earfcn: s.earfcn,
        pci: s.pci,
        band: s.band,
        mhz: s.mhz,
        duplex: s.duplex,
        serving: s.serving,
        sig: s.rsrp,
        unit: "dbm",
        rsrp: s.rsrp,
        rsrq: s.rsrq,
        rssi: s.rssi,
        mcc: s.id.map(|i| i.mcc),
        mnc: s.id.map(|i| i.mnc),
        mncd: s.id.map(|i| i.mncd),
        tac: s.id.map(|i| i.tac),
        ci: s.id.map(|i| i.ci),
        at: s.at,
        lat: pos.map(|p| p.0),
        lon: pos.map(|p| p.1),
    };
    serde_json::to_string(&line).unwrap()
}

const CSV_HEADER: &str = "time_utc,lat,lon,rat,earfcn,pci,band,mhz,duplex,serving,rsrp_dbm,rsrq_db,rssi_dbm,mcc,mnc,tac,cell_id\n";

fn csv_row(s: &CellSighting, gps: Option<(f64, f64, i64)>) -> String {
    let pos = gps.filter(|g| (s.at - g.2).abs() <= 30);
    let time = chrono::DateTime::from_timestamp(s.at, 0)
        .map(|t| t.format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_default();
    let f = |v: Option<f32>| v.map(|x| format!("{x:.1}")).unwrap_or_default();
    let (mcc, mnc, tac, ci) = match s.id {
        Some(i) => (
            i.mcc.to_string(),
            format!("{:0w$}", i.mnc, w = i.mncd as usize),
            i.tac.to_string(),
            i.ci.to_string(),
        ),
        None => Default::default(),
    };
    format!(
        "{time},{},{},lte,{},{},{},{:.1},{},{},{},{},{},{mcc},{mnc},{tac},{ci}\n",
        pos.map(|p| format!("{:.6}", p.0)).unwrap_or_default(),
        pos.map(|p| format!("{:.6}", p.1)).unwrap_or_default(),
        s.earfcn,
        s.pci,
        s.band,
        s.mhz,
        s.duplex,
        s.serving as u8,
        f(s.rsrp),
        f(s.rsrq),
        f(s.rssi),
    )
}

fn now() -> i64 {
    rayhunter::clock::get_adjusted_now().timestamp()
}

impl SigilHub {
    pub fn new(qmdl_store_path: &std::path::Path) -> Arc<Self> {
        let cells_dir = qmdl_store_path
            .parent()
            .map(|p| p.join("sigil-cells"))
            .unwrap_or_else(|| PathBuf::from("/data/rayhunter/sigil-cells"));
        Arc::new(Self {
            inner: Mutex::new(Inner {
                tracker: CellTracker::new(),
                serving: None,
                recent: VecDeque::new(),
                alerts: VecDeque::new(),
                total: 0,
                gps: None,
                csv: None,
                csv_failed: false,
            }),
            lines: broadcast::channel(256).0,
            cells_dir,
        })
    }

    pub fn info_line(&self) -> String {
        serde_json::json!({ "t": "info", "fw": FW, "rat": ["lte"], "unit": "dbm" }).to_string()
    }

    /// Feed every parsed diag message (the diag thread calls this for each container).
    pub async fn process_messages(&self, messages: &[Message]) {
        let at = now();
        let mut inner = self.inner.lock().await;
        let mut rows = String::new();
        for msg in messages {
            for s in inner.tracker.process(msg, at) {
                let gps = inner.gps;
                let _ = self.lines.send(cell_line(&s, gps));
                rows.push_str(&csv_row(&s, gps));
                if s.serving {
                    inner.serving = Some(s.clone());
                }
                inner.total += 1;
                inner.recent.push_front(s);
                inner.recent.truncate(RECENT_CELLS);
            }
        }
        if !rows.is_empty() {
            self.append_csv(&mut inner, rows).await;
        }
    }

    async fn append_csv(&self, inner: &mut Inner, rows: String) {
        if inner.csv_failed {
            return;
        }
        if inner.csv.is_none() {
            let name = chrono::Utc::now()
                .format("cells_%Y-%m-%d_%H-%M-%S.csv")
                .to_string();
            let path = self.cells_dir.join(name);
            let opened = async {
                tokio::fs::create_dir_all(&self.cells_dir).await?;
                let mut f = tokio::fs::File::create(&path).await?;
                f.write_all(CSV_HEADER.as_bytes()).await?;
                Ok::<_, std::io::Error>(f)
            }
            .await;
            match opened {
                Ok(f) => {
                    info!("sigil: logging cells to {}", path.display());
                    inner.csv = Some(f);
                }
                Err(e) => {
                    warn!("sigil: can't open cell log {}: {e}", path.display());
                    inner.csv_failed = true;
                    return;
                }
            }
        }
        if let Some(f) = inner.csv.as_mut()
            && let Err(e) = f.write_all(rows.as_bytes()).await
        {
            warn!("sigil: cell log write failed, logging stopped: {e}");
            inner.csv = None;
            inner.csv_failed = true;
        }
    }

    /// A heuristic fired (anything above Informational).
    pub async fn alert(&self, severity: EventType, message: String) {
        let a = Alert {
            at: now(),
            severity,
            message,
        };
        let line = serde_json::json!({
            "t": "alert", "kind": "stingray", "severity": a.severity, "msg": a.message, "at": a.at,
        })
        .to_string();
        let _ = self.lines.send(line);
        let mut inner = self.inner.lock().await;
        inner.alerts.push_front(a);
        inner.alerts.truncate(RECENT_ALERTS);
    }

    /// Whether the serving cell's full identity (from its SIB1) is known.
    pub async fn serving_identity(&self) -> Option<bool> {
        let inner = self.inner.lock().await;
        inner.tracker.serving().map(|s| s.2.is_some())
    }

    pub async fn gps(&self, lat: f64, lon: f64) {
        let at = now();
        self.inner.lock().await.gps = Some((lat, lon, at));
        let _ = self
            .lines
            .send(serde_json::json!({ "t": "gps", "lat": lat, "lon": lon, "at": at }).to_string());
    }

    pub async fn snapshot(&self) -> Snapshot {
        let inner = self.inner.lock().await;
        Snapshot {
            fw: FW,
            serving: inner.serving.clone(),
            cells: inner.recent.iter().cloned().collect(),
            alerts: inner.alerts.iter().cloned().collect(),
            known_cells: inner.tracker.known_cells(),
            total: inner.total,
        }
    }

    /// How many clients (Rune) are reading the stream right now.
    pub fn stream_clients(&self) -> usize {
        self.lines.receiver_count()
    }

    /// The last GPS fix posted to /api/gps: (lat, lon, unix seconds).
    pub async fn gps_fix(&self) -> Option<(f64, f64, i64)> {
        self.inner.lock().await.gps
    }

    /// The most severe alert seen since the daemon started, for the screen.
    pub async fn worst_alert(&self) -> Option<Alert> {
        let inner = self.inner.lock().await;
        inner.alerts.iter().max_by_key(|a| a.severity).cloned()
    }
}

pub async fn get_sigil_cells(State(state): State<Arc<ServerState>>) -> Json<Snapshot> {
    Json(state.sigil.snapshot().await)
}

pub async fn get_sigil_stream(State(state): State<Arc<ServerState>>) -> Response {
    let hub = state.sigil.clone();
    let rx = hub.lines.subscribe();
    let mut first = vec![hub.info_line()];
    {
        // Start the stream with what is already known, so Rune shows something right away.
        let snap = hub.snapshot().await;
        let gps = hub.inner.lock().await.gps;
        if let Some(s) = &snap.serving {
            first.push(cell_line(s, gps));
        }
        for a in snap.alerts.iter().rev() {
            first.push(
                serde_json::json!({
                    "t": "alert", "kind": "stingray", "severity": a.severity, "msg": a.message,
                    "at": a.at, "old": true,
                })
                .to_string(),
            );
        }
    }
    let head = futures::stream::iter(
        first
            .into_iter()
            .map(|l| Ok::<_, std::io::Error>(format!("{l}\n"))),
    );
    let live = futures::stream::unfold(rx, |mut rx| async move {
        loop {
            // Keep the connection visibly alive: a ping line every 15 s with nothing else to say.
            match tokio::time::timeout(std::time::Duration::from_secs(15), rx.recv()).await {
                Ok(Ok(line)) => return Some((Ok(format!("{line}\n")), rx)),
                Ok(Err(broadcast::error::RecvError::Lagged(n))) => {
                    warn!("sigil: stream client lagged, dropped {n} lines");
                    continue;
                }
                Ok(Err(broadcast::error::RecvError::Closed)) => return None,
                Err(_) => {
                    return Some((Ok(format!("{{\"t\":\"ping\",\"at\":{}}}\n", now())), rx));
                }
            }
        }
    });
    use futures::StreamExt;
    (
        [
            (CONTENT_TYPE, "application/x-ndjson"),
            (CACHE_CONTROL, "no-cache"),
        ],
        Body::from_stream(head.chain(live)),
    )
        .into_response()
}

#[cfg(test)]
mod test {
    use super::*;
    use rayhunter::cells::CellIdentity;

    fn sighting() -> CellSighting {
        CellSighting {
            at: 1_800_000_000,
            earfcn: 2300,
            pci: 298,
            band: 4,
            mhz: 2145.0,
            duplex: "FDD",
            serving: true,
            rsrp: Some(-97.5),
            rsrq: Some(-11.0),
            rssi: None,
            id: Some(CellIdentity {
                mcc: 310,
                mnc: 260,
                mncd: 3,
                tac: 15172,
                ci: 20665602,
            }),
        }
    }

    #[test]
    fn test_cell_line() {
        let v: serde_json::Value =
            serde_json::from_str(&cell_line(&sighting(), Some((33.8, -116.5, 1_800_000_010))))
                .unwrap();
        assert_eq!(v["t"], "cell");
        assert_eq!(v["sig"], -97.5);
        assert_eq!(v["unit"], "dbm");
        assert_eq!(v["mnc"], 260);
        assert_eq!(v["ci"], 20665602);
        assert_eq!(v["lat"], 33.8);
        assert!(v.get("rssi").is_none());
        // A fix older than 30 s isn't stamped.
        let v: serde_json::Value =
            serde_json::from_str(&cell_line(&sighting(), Some((33.8, -116.5, 1_700_000_000))))
                .unwrap();
        assert!(v.get("lat").is_none());
    }

    #[test]
    fn test_csv_row() {
        assert_eq!(
            csv_row(&sighting(), None),
            "2027-01-15 08:00:00,,,lte,2300,298,4,2145.0,FDD,1,-97.5,-11.0,,310,260,15172,20665602\n"
        );
    }
}

/// AT port of the Orbic's modem (the one Rayhunter reads the SIM on).
const AT_PORT: &str = "/dev/smd7";
const ID_WAIT: std::time::Duration = std::time::Duration::from_secs(90);

/// Once per boot: if the modem is camped on a cell whose SIB1 Rayhunter never saw (it attached before
/// diag logging started), so the cell has no MCC/MNC/TAC/cell id, detach and re-attach so it reads the
/// SIB1 again. On a drive every new cell brings its SIB1; this only fills in the first one.
pub async fn refresh_serving_identity(hub: Arc<SigilHub>) {
    tokio::time::sleep(ID_WAIT).await;
    match hub.serving_identity().await {
        Some(true) => return,
        None => {
            info!("sigil: no serving cell yet, no re-attach");
            return;
        }
        Some(false) => {}
    }
    info!("sigil: serving cell has no identity yet: re-attaching once so the modem reads its SIB1");
    let at = |cmd: &'static str| async move {
        match rayhunter::sim::generic_at::send_at_command(AT_PORT, cmd).await {
            Ok(r) if r.lines().any(|l| l.trim() == "OK") => true,
            Ok(r) => {
                warn!("sigil: {cmd} answered {:?}", r.trim());
                false
            }
            Err(e) => {
                warn!("sigil: {cmd} failed: {e}");
                false
            }
        }
    };
    if !at("AT+CFUN=4").await {
        return;
    }
    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
    // Radio back on whatever happens: never leave the modem off.
    for _ in 0..5 {
        if at("AT+CFUN=1").await {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    }
    for _ in 0..60 {
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        if hub.serving_identity().await == Some(true) {
            info!("sigil: serving cell identity learned");
            return;
        }
    }
    info!("sigil: still no serving cell identity after re-attaching");
}
