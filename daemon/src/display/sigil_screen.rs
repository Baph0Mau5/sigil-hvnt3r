//! Sigil-Hvnt3r's own screen for the Orbic RC400L (128x128 ST7735S on /dev/fb0).
//!
//! Only one screen UI runs at a time. Sigil-Hvnt3r's start_qt.sh keeps the stock UI
//! (`qt_daemon`) from starting at boot, except on charge-only boots. When the daemon starts it
//! shows a chooser for a few seconds. Leave it and Sigil-Hvnt3r plays its boot animation and
//! owns the screen until the next boot. Press a button and it starts the stock UI and stays off
//! the screen, still recording and streaming to Rune. Reboot to choose again.
//!
//! On its own, Sigil-Hvnt3r runs both buttons. Power: a press turns the screen on or off, a 3 s
//! hold powers the device off. Menu: a press moves to the next page (Status, Cells, Alerts), a
//! 1 s hold goes back to Status. With the screen off, either button just wakes it. The screen
//! times out after a minute. A new Stingray alert wakes the screen and takes it over, flashing,
//! for 30 s; either button dismisses it and opens the Alerts page.

use std::io::Read;
use std::time::{Duration, Instant};

use log::{error, info, warn};
use rayhunter::analysis::analyzer::EventType;
use rayhunter::cells::CellSighting;
use tokio::sync::mpsc::{self, Receiver};
use tokio_util::{sync::CancellationToken, task::TaskTracker};

use crate::display::DisplayState;
use crate::display::font;
use crate::display::generic_framebuffer::{Dimensions, render_alert};
use crate::sigil;

const FB_PATH: &str = "/dev/fb0";
/// The power button (PMIC) and the menu button (the stock UI calls it WPS).
const POWER_DEVICE: &str = "/dev/input/event0";
const MENU_DEVICE: &str = "/dev/input/event1";
const PANEL: &str = "/sys/devices/78b6000.spi/spi_master/spi1/spi1.0";
const BATTERY_LEVEL: &str = "/sys/kernel/chg_info/level";
const BATTERY_CHARGING: &str = "/sys/kernel/chg_info/chg_en";
/// Tells start_qt.sh's fallback that Sigil-Hvnt3r has decided who owns the screen.
const CLAIM: &str = "/tmp/sigil-screen";
const STOCK_UI: &str = "/etc/init.d/start_qt_daemon";
const WAKE_LOCK: &str = "sigil-screen";
/// Played full screen after the chooser when the device boots into Sigil-Hvnt3r, if present. Kept on the device
/// rather than in the binary, so it can be swapped without a rebuild.
const BOOT_ANIMATION: &str = "/data/rayhunter/sigil-boot.gif";
/// How long the last frame of the boot animation stays up.
const BOOT_HOLD: Duration = Duration::from_millis(800);

const W: u32 = 128;
const H: u32 = 128;

const TICK: Duration = Duration::from_millis(50);
const REFRESH: Duration = Duration::from_secs(1);
const DEBOUNCE: Duration = Duration::from_millis(50);
/// Holding menu this long goes back to the Status page.
const MENU_HOLD: Duration = Duration::from_secs(1);
const HOLD_HINT: Duration = Duration::from_millis(800);
const HOLD_OFF: Duration = Duration::from_secs(3);
const SCREEN_TIMEOUT: Duration = Duration::from_secs(60);
const ALERT_TAKEOVER: Duration = Duration::from_secs(30);
const CHOOSER: u64 = 5;

const KEY_POWER: u16 = 116;
const KEY_MENU: u16 = 10;

type Rgb = (u8, u8, u8);
const BLACK: Rgb = (0, 0, 0);
const WHITE: Rgb = (0xff, 0xff, 0xff);
const DIM: Rgb = (0x80, 0x80, 0x80);
const ACCENT: Rgb = (0x00, 0xd0, 0xff);
const GOOD: Rgb = (0x00, 0xe0, 0x60);
const WARN: Rgb = (0xff, 0xc0, 0x00);
const BAD: Rgb = (0xff, 0x30, 0x30);

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Page {
    Status,
    Cells,
    Alerts,
}

impl Page {
    fn next(self) -> Self {
        match self {
            Page::Status => Page::Cells,
            Page::Cells => Page::Alerts,
            Page::Alerts => Page::Status,
        }
    }

    fn number(self) -> u8 {
        match self {
            Page::Status => 1,
            Page::Cells => 2,
            Page::Alerts => 3,
        }
    }
}

/// Everything a page shows, gathered once per refresh.
pub struct View {
    pub recording: bool,
    pub warning: Option<EventType>,
    pub snap: sigil::Snapshot,
    pub rune: bool,
    /// Seconds since the last GPS fix posted to the device.
    pub gps_age: Option<i64>,
    /// Battery percent and whether it is charging.
    pub battery: Option<(u8, bool)>,
    pub now: i64,
}

struct Canvas {
    buf: Vec<Rgb>,
}

impl Canvas {
    fn new() -> Self {
        Canvas {
            buf: vec![BLACK; (W * H) as usize],
        }
    }

    fn fill(&mut self, x: u32, y: u32, w: u32, h: u32, c: Rgb) {
        for py in y..(y + h).min(H) {
            for px in x..(x + w).min(W) {
                self.buf[(py * W + px) as usize] = c;
            }
        }
    }

    fn text(&mut self, x: u32, y: u32, s: &str, c: Rgb) {
        font::draw_text(&mut self.buf, W, x, y, s, 1, c);
    }

    fn big(&mut self, x: u32, y: u32, s: &str, c: Rgb) {
        font::draw_text(&mut self.buf, W, x, y, s, 2, c);
    }

    fn right(&mut self, y: u32, s: &str, c: Rgb) {
        let x = W.saturating_sub(font::text_width(s, 1) + 2);
        self.text(x, y, s, c);
    }

    fn centre(&mut self, y: u32, s: &str, c: Rgb) {
        let x = W.saturating_sub(font::text_width(s, 1)) / 2;
        self.text(x, y, s, c);
    }

    /// The bar across the top: `title` on the left, `tag` on the right, black on `c`.
    fn header(&mut self, title: &str, tag: &str, c: Rgb) {
        self.fill(0, 0, W, 11, c);
        self.text(2, 2, title, BLACK);
        self.right(2, tag, BLACK);
    }

    fn footer(&mut self, page: Page) {
        self.text(2, 120, "MENU: NEXT", DIM);
        self.right(120, &format!("{}/3", page.number()), DIM);
    }
}

fn operator(mcc: u16, mnc: u16) -> Option<&'static str> {
    Some(match (mcc, mnc) {
        (310, 260) => "T-MOBILE",
        (310, 410) => "AT&T",
        (311, 480) => "VERIZON",
        (313, 340) => "DISH",
        (311, 580) => "US CELLULAR",
        // The test PLMN: lab gear and fake base stations, never a real operator.
        (1, 1) => "TEST NETWORK",
        _ => return None,
    })
}

fn severity(e: EventType) -> (&'static str, Rgb) {
    match e {
        EventType::High => ("HIGH", BAD),
        EventType::Medium => ("MEDIUM", WARN),
        EventType::Low => ("LOW", WARN),
        EventType::Informational => ("INFO", DIM),
    }
}

/// 0 to 5 bars from RSRP.
fn bars(rsrp: f32) -> u32 {
    [-125.0, -115.0, -105.0, -95.0, -85.0]
        .iter()
        .filter(|&&t| rsrp >= t)
        .count() as u32
}

fn battery_tag(b: Option<(u8, bool)>) -> String {
    match b {
        Some((pct, charging)) => format!("{pct}%{}", if charging { "+" } else { "" }),
        None => String::new(),
    }
}

fn render_status(v: &View) -> Canvas {
    let mut c = Canvas::new();
    let bar = if v.warning.is_some() {
        BAD
    } else if v.recording {
        GOOD
    } else {
        WARN
    };
    c.header("SIGIL-HVNT3R", &battery_tag(v.battery), bar);

    match v.warning {
        Some(e) => {
            let (label, col) = severity(e);
            c.text(2, 14, &format!("STINGRAY? {label}"), col);
        }
        None if matches!(v.battery, Some((p, false)) if p <= 10) => {
            c.text(2, 14, "LOW BATTERY", BAD)
        }
        None if v.recording => c.text(2, 14, "REC  WATCHING", GOOD),
        None => c.text(2, 14, "PAUSED", WARN),
    }

    match &v.snap.serving {
        Some(s) => {
            let id = s.id;
            let op = id
                .and_then(|i| operator(i.mcc, i.mnc))
                .map(str::to_string)
                .or_else(|| id.map(|i| format!("{}-{:0w$}", i.mcc, i.mnc, w = i.mncd as usize)))
                .unwrap_or_else(|| "LTE".to_string());
            c.text(2, 26, &op, WHITE);
            c.text(
                2,
                36,
                &format!("B{} {} {}", s.band, s.earfcn, s.duplex),
                ACCENT,
            );
            match id {
                Some(i) => {
                    c.text(2, 46, &format!("PCI {} TAC {}", s.pci, i.tac), WHITE);
                    c.text(2, 56, &format!("ENB {}-{}", i.ci >> 8, i.ci & 0xff), DIM);
                }
                None => {
                    c.text(2, 46, &format!("PCI {}", s.pci), WHITE);
                    c.text(2, 56, "WAITING FOR SIB1", DIM);
                }
            }
            if let Some(rsrp) = s.rsrp {
                c.big(2, 68, &format!("{rsrp:.0}"), WHITE);
                c.text(52, 75, "DBM", DIM);
                let n = bars(rsrp);
                for i in 0..5u32 {
                    let h = 4 + i * 3;
                    let col = if i < n { ACCENT } else { (0x30, 0x30, 0x30) };
                    c.fill(84 + i * 8, 84 - h, 6, h, col);
                }
            }
        }
        None => {
            c.text(2, 26, "SEARCHING FOR", WHITE);
            c.text(2, 36, "A CELL...", WHITE);
        }
    }

    let neighbours = distinct_cells(v).len();
    c.text(
        2,
        90,
        &format!("CELLS {neighbours}  SEEN {}", v.snap.total),
        WHITE,
    );
    if v.rune {
        c.text(2, 100, "RUNE LINKED", GOOD);
    } else {
        c.text(2, 100, "RUNE --", DIM);
    }
    match v.gps_age {
        Some(a) if a <= 30 => c.right(100, "GPS OK", GOOD),
        Some(_) => c.right(100, "GPS OLD", WARN),
        None => c.right(100, "GPS --", DIM),
    }
    let n = v.snap.alerts.len();
    if n == 0 {
        c.text(2, 110, "NO ALERTS", GOOD);
    } else {
        c.text(2, 110, &format!("ALERTS {n}"), BAD);
    }
    c.footer(Page::Status);
    c
}

/// The latest sighting of each cell seen in the last ten minutes, serving first, then strongest.
fn distinct_cells(v: &View) -> Vec<&CellSighting> {
    let mut out: Vec<&CellSighting> = Vec::new();
    for s in v.snap.cells.iter().rev() {
        if v.now - s.at > 600 {
            continue;
        }
        if !out.iter().any(|o| o.earfcn == s.earfcn && o.pci == s.pci) {
            out.push(s);
        }
    }
    out.sort_by(|a, b| {
        b.serving.cmp(&a.serving).then(
            b.rsrp
                .unwrap_or(-200.0)
                .partial_cmp(&a.rsrp.unwrap_or(-200.0))
                .unwrap_or(std::cmp::Ordering::Equal),
        )
    });
    out
}

fn render_cells(v: &View) -> Canvas {
    let mut c = Canvas::new();
    let cells = distinct_cells(v);
    c.header("CELLS NEARBY", &cells.len().to_string(), ACCENT);
    c.text(2, 14, "BND EARFC PCI  DBM", DIM);
    if cells.is_empty() {
        c.centre(50, "NO CELLS YET", WHITE);
    }
    for (i, s) in cells.iter().take(10).enumerate() {
        let rsrp = s
            .rsrp
            .map(|r| format!("{r:.0}"))
            .unwrap_or_else(|| "--".into());
        let line = format!(
            "{:<3} {:>5} {:>3} {:>4}",
            format!("B{}", s.band),
            s.earfcn,
            s.pci,
            rsrp
        );
        let y = 24 + i as u32 * 9;
        c.text(2, y, &line, if s.serving { ACCENT } else { WHITE });
        if s.serving {
            c.text(116, y, "*", ACCENT);
        }
    }
    c.footer(Page::Cells);
    c
}

fn render_alerts(v: &View) -> Canvas {
    let mut c = Canvas::new();
    let alerts = &v.snap.alerts;
    let col = if alerts.is_empty() { GOOD } else { BAD };
    c.header("ALERTS", &alerts.len().to_string(), col);
    if alerts.is_empty() {
        c.centre(44, "NO ALERTS", GOOD);
        c.centre(56, "ALL CLEAR", WHITE);
        c.centre(76, "ANALYZERS WATCHING", DIM);
    }
    let mut y = 14;
    for a in alerts.iter() {
        if y > 100 {
            break;
        }
        let (label, col) = severity(a.severity);
        let time = chrono::DateTime::from_timestamp(a.at, 0)
            .map(|t| t.format("%H:%MZ").to_string())
            .unwrap_or_default();
        c.text(2, y, &format!("{time} {label}"), col);
        y += 9;
        for line in font::wrap(&a.message, 21, 3) {
            c.text(2, y, &line, WHITE);
            y += 8;
        }
        y += 4;
    }
    c.footer(Page::Alerts);
    c
}

/// The page as RGB pixels, row by row.
pub fn render(page: Page, v: &View) -> Vec<Rgb> {
    match page {
        Page::Status => render_status(v),
        Page::Cells => render_cells(v),
        Page::Alerts => render_alerts(v),
    }
    .buf
}

fn rgb565(buf: &[Rgb]) -> Vec<u8> {
    let mut raw = Vec::with_capacity(buf.len() * 2);
    for &(r, g, b) in buf {
        let v = ((r as u16 & 0xf8) << 8) | ((g as u16 & 0xfc) << 3) | (b as u16 >> 3);
        raw.extend(v.to_le_bytes());
    }
    raw
}

fn render_chooser(left: u64) -> Vec<Rgb> {
    let mut c = Canvas::new();
    c.header("SIGIL-HVNT3R", "", ACCENT);
    c.centre(22, "STARTING SIGIL IN", WHITE);
    let n = left.to_string();
    let x = W.saturating_sub(font::text_width(&n, 3)) / 2;
    font::draw_text(&mut c.buf, W, x, 36, &n, 3, ACCENT);
    c.centre(70, "PRESS A BUTTON FOR", WHITE);
    c.centre(80, "THE STOCK MENUS", WHITE);
    c.centre(104, "REBOOT TO CHOOSE", DIM);
    c.centre(113, "AGAIN", DIM);
    c.buf
}

fn render_power(held: Duration) -> Vec<Rgb> {
    let mut c = Canvas::new();
    if held >= HOLD_OFF {
        c.centre(56, "POWERING OFF", BAD);
        return c.buf;
    }
    c.centre(44, "KEEP HOLDING", WHITE);
    c.centre(54, "TO POWER OFF", WHITE);
    let frac = held.as_millis() as u32 * 100 / HOLD_OFF.as_millis() as u32;
    c.fill(14, 72, 100, 8, (0x30, 0x30, 0x30));
    c.fill(14, 72, frac.min(100), 8, BAD);
    c.buf
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Key {
    Power,
    Menu,
}

/// What a button event means, given the screen state. Pure, for the tests.
#[derive(Debug, PartialEq)]
enum Action {
    None,
    Wake,
    ToggleOff,
    NextPage,
    Home,
    HoldProgress(Duration),
    PowerOff,
}

#[derive(Default)]
struct Button {
    last_event: Option<Instant>,
    down_at: Option<Instant>,
    /// This press woke the screen (or dismissed an alert): its release does nothing else.
    swallow: bool,
}

impl Button {
    /// Debounced key-down/up; returns the hold time on a release that counts.
    fn event(&mut self, down: bool, at: Instant, wake: bool) -> Option<Result<(), Duration>> {
        // The Orbic's buttons bounce: drop events that come too close together.
        if let Some(prev) = self.last_event.replace(at)
            && at.duration_since(prev) < DEBOUNCE
        {
            return None;
        }
        if down {
            self.down_at = Some(at);
            self.swallow = wake;
            return wake.then_some(Ok(()));
        }
        let down_at = self.down_at.take()?;
        if std::mem::take(&mut self.swallow) {
            return None;
        }
        Some(Err(at.duration_since(down_at)))
    }
}

#[derive(Default)]
struct Buttons {
    power: Button,
    menu: Button,
    powering_off: bool,
}

impl Buttons {
    fn event(&mut self, key: Key, down: bool, at: Instant, screen_on: bool, alert: bool) -> Action {
        let wake = !screen_on || alert;
        let button = match key {
            Key::Power => &mut self.power,
            Key::Menu => &mut self.menu,
        };
        match (key, button.event(down, at, wake)) {
            (_, None) => Action::None,
            (_, Some(Ok(()))) => Action::Wake,
            (Key::Power, Some(Err(held))) if held < HOLD_HINT => Action::ToggleOff,
            (Key::Power, Some(Err(_))) => Action::None,
            (Key::Menu, Some(Err(held))) if held >= MENU_HOLD => Action::Home,
            (Key::Menu, Some(Err(_))) => Action::NextPage,
        }
    }

    fn holding_power(&self) -> bool {
        self.power.down_at.is_some() && !self.power.swallow
    }

    fn tick(&mut self, now: Instant) -> Action {
        let Some(down_at) = self.power.down_at.filter(|_| !self.power.swallow) else {
            return Action::None;
        };
        let held = now.duration_since(down_at);
        if held >= HOLD_OFF && !self.powering_off {
            self.powering_off = true;
            return Action::PowerOff;
        }
        if held >= HOLD_HINT {
            return Action::HoldProgress(held);
        }
        Action::None
    }
}

/// Read one button's events on a thread (blocking reads) and pass them on: (key, down, when).
fn spawn_key_reader(
    device: &'static str,
    code: u16,
    key: Key,
    tx: mpsc::Sender<(Key, bool, Instant)>,
) {
    std::thread::spawn(move || {
        let mut f = match std::fs::File::open(device) {
            Ok(f) => f,
            Err(e) => {
                warn!("sigil screen: can't open {device}: {e}");
                return;
            }
        };
        // struct input_event on 32-bit ARM: timeval (8), type u16, code u16, value i32.
        let mut b = [0u8; 16];
        while f.read_exact(&mut b).is_ok() {
            let kind = u16::from_le_bytes([b[8], b[9]]);
            let c = u16::from_le_bytes([b[10], b[11]]);
            let value = i32::from_le_bytes([b[12], b[13], b[14], b[15]]);
            if kind == 1
                && c == code
                && value != 2
                && tx.blocking_send((key, value == 1, Instant::now())).is_err()
            {
                return;
            }
        }
        warn!("sigil screen: key reader for {device} stopped");
    });
}

async fn write_node(path: &str, v: &str) {
    if let Err(e) = tokio::fs::write(path, v).await {
        warn!("sigil screen: can't write {path}: {e}");
    }
}

/// Panel and backlight, the way the stock UI drives them; a wake lock while the screen is on.
async fn set_screen(on: bool) {
    if on {
        write_node("/sys/power/wake_lock", WAKE_LOCK).await;
        write_node(&format!("{PANEL}/sleep_mode"), "1").await;
        write_node(&format!("{PANEL}/display_on"), "1").await;
        write_node(&format!("{PANEL}/bl_gpio"), "1").await;
    } else {
        write_node(&format!("{PANEL}/bl_gpio"), "0").await;
        write_node(&format!("{PANEL}/sleep_mode"), "0").await;
        write_node("/sys/power/wake_unlock", WAKE_LOCK).await;
    }
}

async fn draw(buf: &[Rgb]) {
    if let Err(e) = tokio::fs::write(FB_PATH, rgb565(buf)).await {
        warn!("sigil screen: can't write {FB_PATH}: {e}");
    }
}

async fn battery() -> Option<(u8, bool)> {
    let level = tokio::fs::read_to_string(BATTERY_LEVEL).await.ok()?;
    let pct = match level.trim() {
        "1" => 10,
        "2" => 25,
        "3" => 50,
        "4" => 75,
        "5" => 100,
        _ => return None,
    };
    let charging = tokio::fs::read_to_string(BATTERY_CHARGING)
        .await
        .map(|s| s.trim() == "1")
        .unwrap_or(false);
    Some((pct, charging))
}

async fn gather(recording: bool, warning: Option<EventType>) -> Option<View> {
    let hub = sigil::global()?;
    let now = rayhunter::clock::get_adjusted_now().timestamp();
    Some(View {
        recording,
        warning,
        snap: hub.snapshot().await,
        rune: hub.stream_clients() > 0,
        gps_age: hub.gps_fix().await.map(|g| now - g.2),
        battery: battery().await,
        now,
    })
}

/// Is the stock UI (or its watchdog loop) running?
fn stock_ui_running() -> bool {
    let Ok(dir) = std::fs::read_dir("/proc") else {
        return false;
    };
    dir.flatten().any(|e| {
        std::fs::read_to_string(e.path().join("comm"))
            .map(|c| matches!(c.trim(), "qt_daemon" | "start_qt_daemon"))
            .unwrap_or(false)
    })
}

/// Let start_qt.sh's fallback know the screen has an owner.
fn claim() {
    if let Err(e) = std::fs::write(CLAIM, b"1") {
        warn!("sigil screen: can't write {CLAIM}: {e}");
    }
}

/// Start the stock UI (its watchdog loop, as boot does) unless it is already running.
pub async fn start_stock_ui() {
    claim();
    if stock_ui_running() {
        return;
    }
    info!("sigil screen: starting the stock UI");
    let status = tokio::process::Command::new("/bin/sh")
        .arg("-c")
        .arg(format!(
            "mkdir -p /var/volatile/tmp; {STOCK_UI} start </dev/null >/dev/null 2>&1 &"
        ))
        .process_group(0)
        .status()
        .await;
    if let Err(e) = status {
        error!("sigil screen: can't start the stock UI: {e}");
    }
}

async fn power_off() {
    info!("sigil screen: powering off");
    let _ = tokio::process::Command::new("sync").status().await;
    for cmd in ["/sbin/sys_shutdown", "/sbin/poweroff"] {
        match tokio::process::Command::new(cmd).status().await {
            Ok(s) if s.success() => return,
            r => warn!("sigil screen: {cmd}: {r:?}"),
        }
    }
}

/// A GIF as full-screen RGB565 frames with their delays, composited over black.
fn decode_gif(bytes: &[u8]) -> Option<Vec<(Vec<u8>, Duration)>> {
    use image::AnimationDecoder;
    let decoder = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(bytes)).ok()?;
    let frames = decoder.into_frames().collect_frames().ok()?;
    let out = frames
        .into_iter()
        .map(|frame| {
            let (num, den) = frame.delay().numer_denom_ms();
            let delay = Duration::from_millis((num / den.max(1)).max(20) as u64);
            let mut img = frame.into_buffer();
            if img.dimensions() != (W, H) {
                img = image::imageops::resize(&img, W, H, image::imageops::FilterType::Triangle);
            }
            let px: Vec<Rgb> = img
                .pixels()
                .map(|p| {
                    let [r, g, b, a] = p.0;
                    let over = |c: u8| (c as u16 * a as u16 / 255) as u8;
                    (over(r), over(g), over(b))
                })
                .collect();
            (rgb565(&px), delay)
        })
        .collect::<Vec<_>>();
    (!out.is_empty()).then_some(out)
}

async fn play_boot_animation() {
    let Ok(bytes) = tokio::fs::read(BOOT_ANIMATION).await else {
        return;
    };
    let frames = match tokio::task::spawn_blocking(move || decode_gif(&bytes)).await {
        Ok(Some(frames)) => frames,
        _ => {
            warn!("sigil screen: can't decode {BOOT_ANIMATION}");
            return;
        }
    };
    let mut due = Instant::now();
    for (frame, delay) in &frames {
        if let Err(e) = tokio::fs::write(FB_PATH, frame).await {
            warn!("sigil screen: can't write {FB_PATH}: {e}");
            return;
        }
        due += *delay;
        tokio::time::sleep_until(due.into()).await;
    }
    tokio::time::sleep(BOOT_HOLD).await;
}

/// Stock mode: stay off the screen, but keep taking the display updates the daemon sends.
async fn stay_headless(
    shutdown_token: CancellationToken,
    mut ui_update_rx: Receiver<DisplayState>,
) {
    loop {
        tokio::select! {
            _ = shutdown_token.cancelled() => break,
            _ = ui_update_rx.recv() => {}
        }
    }
}

pub fn update_ui(
    task_tracker: &TaskTracker,
    shutdown_token: CancellationToken,
    mut ui_update_rx: Receiver<DisplayState>,
) {
    task_tracker.spawn(async move {
        if stock_ui_running() {
            // A charge-only boot, the old start_qt.sh, or a daemon restart after choosing stock.
            info!("sigil screen: the stock UI is running, staying off the screen");
            claim();
            return stay_headless(shutdown_token, ui_update_rx).await;
        }
        claim();
        let (key_tx, mut key_rx) = mpsc::channel(32);
        spawn_key_reader(POWER_DEVICE, KEY_POWER, Key::Power, key_tx.clone());
        spawn_key_reader(MENU_DEVICE, KEY_MENU, Key::Menu, key_tx);

        set_screen(true).await;

        // The chooser: any press in the first few seconds hands the screen to the stock UI.
        let start = Instant::now();
        let mut shown = u64::MAX;
        loop {
            let left = CHOOSER.saturating_sub(start.elapsed().as_secs());
            if left == 0 {
                break;
            }
            if left != shown {
                draw(&render_chooser(left)).await;
                shown = left;
            }
            if let Ok((_, true, _)) = key_rx.try_recv() {
                draw(&vec![BLACK; (W * H) as usize]).await;
                start_stock_ui().await;
                return stay_headless(shutdown_token, ui_update_rx).await;
            }
            tokio::time::sleep(TICK).await;
        }
        info!("sigil screen: Sigil-Hvnt3r owns the screen");
        play_boot_animation().await;
        // Presses during the animation don't count.
        while key_rx.try_recv().is_ok() {}

        let mut page = Page::Status;
        let mut recording = true;
        let mut warning: Option<EventType> = None;
        let mut takeover: Option<Instant> = None;
        let mut buttons = Buttons::default();
        let mut on = true;
        let mut activity = Instant::now();
        let mut rendered: Option<Instant> = None;
        let mut holding = false;

        loop {
            tokio::select! {
                _ = shutdown_token.cancelled() => {
                    info!("received UI shutdown");
                    break;
                }
                _ = tokio::time::sleep(TICK) => {}
            }
            let now = Instant::now();

            while let Ok(state) = ui_update_rx.try_recv() {
                match state {
                    DisplayState::WarningDetected { event_type }
                        if event_type > EventType::Informational =>
                    {
                        if warning.is_none_or(|w| event_type > w) {
                            warning = Some(event_type);
                            takeover = Some(now);
                            activity = now;
                            rendered = None;
                            if !on {
                                on = true;
                                set_screen(true).await;
                            }
                        }
                    }
                    DisplayState::WarningDetected { .. } | DisplayState::Recording => {
                        recording = true;
                        warning = None;
                        takeover = None;
                    }
                    DisplayState::Paused => {
                        recording = false;
                        warning = None;
                        takeover = None;
                    }
                }
            }

            let mut actions = Vec::new();
            while let Ok((key, down, at)) = key_rx.try_recv() {
                actions.push(buttons.event(key, down, at, on, takeover.is_some()));
            }
            actions.push(buttons.tick(now));
            for action in actions {
                if action != Action::None {
                    activity = now;
                }
                match action {
                    Action::None => {}
                    Action::Wake => {
                        if takeover.take().is_some() {
                            page = Page::Alerts;
                        }
                        if !on {
                            on = true;
                            set_screen(true).await;
                        }
                        rendered = None;
                    }
                    Action::ToggleOff => {
                        on = false;
                        set_screen(false).await;
                    }
                    Action::NextPage => {
                        page = page.next();
                        rendered = None;
                    }
                    Action::Home => {
                        page = Page::Status;
                        rendered = None;
                    }
                    Action::HoldProgress(held) => {
                        holding = true;
                        draw(&render_power(held)).await;
                    }
                    Action::PowerOff => {
                        draw(&render_power(HOLD_OFF)).await;
                        power_off().await;
                    }
                }
            }
            if holding && !buttons.holding_power() {
                // Let go before 3 s: back to the page.
                holding = false;
                rendered = None;
            }

            if takeover.is_some_and(|t| now.duration_since(t) >= ALERT_TAKEOVER) {
                takeover = None;
                rendered = None;
            }
            if on
                && takeover.is_none()
                && !holding
                && now.duration_since(activity) >= SCREEN_TIMEOUT
            {
                on = false;
                set_screen(false).await;
            }
            if !on || holding {
                continue;
            }

            if rendered.is_none_or(|t| now.duration_since(t) >= REFRESH) {
                let buf = match (takeover, warning) {
                    (Some(since), Some(event_type)) => {
                        let message = match sigil::global() {
                            Some(hub) => hub.worst_alert().await.map(|a| a.message),
                            None => None,
                        }
                        .unwrap_or_default();
                        let invert = now.duration_since(since).as_secs() % 2 == 1;
                        let dims = Dimensions {
                            width: W,
                            height: H,
                        };
                        Some(render_alert(dims, event_type, &message, true, invert))
                    }
                    _ => gather(recording, warning).await.map(|v| render(page, &v)),
                };
                if let Some(buf) = buf {
                    draw(&buf).await;
                }
                rendered = Some(now);
            }
        }
    });
}

#[cfg(test)]
mod test {
    use super::*;
    use rayhunter::cells::CellIdentity;

    fn sighting(earfcn: u32, pci: u16, band: u16, rsrp: f32, serving: bool) -> CellSighting {
        CellSighting {
            at: 1_000,
            earfcn,
            pci,
            band,
            mhz: 1972.5,
            duplex: "FDD",
            serving,
            rsrp: Some(rsrp),
            rsrq: Some(-10.0),
            rssi: Some(-70.0),
            id: serving.then_some(CellIdentity {
                mcc: 311,
                mnc: 480,
                mncd: 3,
                tac: 8452,
                ci: 85297954,
            }),
        }
    }

    fn view(alerts: bool) -> View {
        let serving = sighting(1025, 236, 2, -101.0, true);
        View {
            recording: true,
            warning: alerts.then_some(EventType::High),
            snap: sigil::Snapshot {
                fw: sigil::FW,
                serving: Some(serving.clone()),
                cells: vec![
                    sighting(1025, 352, 2, -112.0, false),
                    sighting(66786, 101, 66, -95.0, false),
                    sighting(5230, 77, 13, -88.0, false),
                    serving,
                ],
                alerts: if alerts {
                    vec![sigil::Alert {
                        at: 1_000,
                        severity: EventType::High,
                        message: "Identity (IMSI or IMEI) requested in suspicious manner".into(),
                    }]
                } else {
                    vec![]
                },
                known_cells: 4,
                total: 128,
            },
            rune: true,
            gps_age: Some(3),
            battery: Some((75, true)),
            now: 1_010,
        }
    }

    #[test]
    fn buttons() {
        let t = Instant::now();
        let ms = |n: u64| t + Duration::from_millis(n);
        let (p, m) = (Key::Power, Key::Menu);
        let mut b = Buttons::default();
        // Screen off: either button wakes it, and its release does nothing more.
        assert_eq!(b.event(m, true, ms(0), false, false), Action::Wake);
        assert_eq!(b.event(m, false, ms(100), true, false), Action::None);
        assert_eq!(b.event(p, true, ms(1000), false, false), Action::Wake);
        assert_eq!(b.event(p, false, ms(1100), true, false), Action::None);
        assert_eq!(b.tick(ms(2000)), Action::None);
        // Screen on: menu pages, a long menu hold goes home, power turns the screen off.
        assert_eq!(b.event(m, true, ms(3000), true, false), Action::None);
        assert_eq!(b.event(m, false, ms(3100), true, false), Action::NextPage);
        assert_eq!(b.event(m, true, ms(4000), true, false), Action::None);
        assert_eq!(b.event(m, false, ms(5200), true, false), Action::Home);
        assert_eq!(b.event(p, true, ms(6000), true, false), Action::None);
        assert_eq!(b.event(p, false, ms(6100), true, false), Action::ToggleOff);
        // Bounce is ignored.
        assert_eq!(b.event(m, true, ms(7000), true, false), Action::None);
        assert_eq!(b.event(m, false, ms(7010), true, false), Action::None);
        // Hold power: progress, then power off once.
        let mut b = Buttons::default();
        assert_eq!(b.event(p, true, ms(0), true, false), Action::None);
        assert_eq!(b.tick(ms(500)), Action::None);
        assert!(matches!(b.tick(ms(1000)), Action::HoldProgress(_)));
        assert_eq!(b.tick(ms(3000)), Action::PowerOff);
        assert!(matches!(b.tick(ms(3100)), Action::HoldProgress(_)));
        // Let go after the hint but before 3 s: nothing.
        let mut b = Buttons::default();
        assert_eq!(b.event(p, true, ms(0), true, false), Action::None);
        assert_eq!(b.event(p, false, ms(1500), true, false), Action::None);
        // Either button during an alert dismisses it.
        let mut b = Buttons::default();
        assert_eq!(b.event(m, true, ms(0), true, true), Action::Wake);
        assert_eq!(b.event(m, false, ms(100), true, false), Action::None);
        assert!(!b.holding_power());
    }

    #[test]
    fn gif_frames() {
        // A 2-frame 1x1 GIF, scaled up to the screen.
        let gif = {
            let mut out = Vec::new();
            {
                let mut enc = image::codecs::gif::GifEncoder::new(&mut out);
                for c in [[255u8, 0, 0, 255], [0, 0, 255, 255]] {
                    let img = image::RgbaImage::from_pixel(1, 1, image::Rgba(c));
                    let delay = image::Delay::from_numer_denom_ms(80, 1);
                    enc.encode_frame(image::Frame::from_parts(img, 0, 0, delay))
                        .unwrap();
                }
            }
            out
        };
        let frames = decode_gif(&gif).unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].0.len(), (W * H * 2) as usize);
        assert_eq!(frames[0].1, Duration::from_millis(80));
        assert_eq!(&frames[0].0[..2], &0xf800u16.to_le_bytes());
        assert!(decode_gif(b"not a gif").is_none());
        // `SIGIL_GIF=file.gif SIGIL_PREVIEW=dir`: decode a real animation, save a few frames.
        if let (Ok(path), Ok(dir)) = (std::env::var("SIGIL_GIF"), std::env::var("SIGIL_PREVIEW")) {
            let frames = decode_gif(&std::fs::read(path).unwrap()).unwrap();
            let total: Duration = frames.iter().map(|f| f.1).sum();
            println!("{} frames, {total:?}", frames.len());
            for i in [10, 30, 49, 60] {
                let Some((raw, _)) = frames.get(i) else {
                    continue;
                };
                let mut img = image::RgbImage::new(W, H);
                for (j, px) in raw.chunks(2).enumerate() {
                    let v = u16::from_le_bytes([px[0], px[1]]);
                    let rgb = [
                        ((v >> 11) << 3) as u8,
                        (((v >> 5) & 63) << 2) as u8,
                        ((v & 31) << 3) as u8,
                    ];
                    img.put_pixel(j as u32 % W, j as u32 / W, image::Rgb(rgb));
                }
                img.save(format!("{dir}/gif_{i}.png")).unwrap();
            }
        }
    }

    #[test]
    fn cells_sorted() {
        let v = view(false);
        let cells = distinct_cells(&v);
        assert_eq!(cells.len(), 4);
        assert!(cells[0].serving);
        assert_eq!(cells[1].pci, 77);
        assert_eq!(bars(-101.0), 3);
        assert_eq!(bars(-130.0), 0);
    }

    /// `SIGIL_PREVIEW=dir cargo test -p rayhunter-daemon screen_preview` writes the pages as PNGs.
    #[test]
    fn screen_preview() {
        let extra = [
            ("chooser", render_chooser(5)),
            ("power", render_power(Duration::from_millis(1800))),
        ];
        for (name, buf) in extra {
            let Ok(dir) = std::env::var("SIGIL_PREVIEW") else {
                break;
            };
            let mut img = image::RgbImage::new(W, H);
            for (i, (r, g, b)) in buf.into_iter().enumerate() {
                img.put_pixel(i as u32 % W, i as u32 / W, image::Rgb([r, g, b]));
            }
            image::DynamicImage::ImageRgb8(img)
                .resize(W * 3, H * 3, image::imageops::FilterType::Nearest)
                .save(format!("{dir}/{name}.png"))
                .unwrap();
        }
        for (name, page, alerts) in [
            ("page_status", Page::Status, false),
            ("page_status_alert", Page::Status, true),
            ("page_cells", Page::Cells, false),
            ("page_alerts", Page::Alerts, true),
            ("page_alerts_none", Page::Alerts, false),
        ] {
            let buf = render(page, &view(alerts));
            assert_eq!(buf.len(), (W * H) as usize);
            assert_eq!(rgb565(&buf).len(), (W * H * 2) as usize);
            let Ok(dir) = std::env::var("SIGIL_PREVIEW") else {
                continue;
            };
            let mut img = image::RgbImage::new(W, H);
            for (i, (r, g, b)) in buf.into_iter().enumerate() {
                img.put_pixel(i as u32 % W, i as u32 / W, image::Rgb([r, g, b]));
            }
            image::DynamicImage::ImageRgb8(img)
                .resize(W * 3, H * 3, image::imageops::FilterType::Nearest)
                .save(format!("{dir}/{name}.png"))
                .unwrap();
        }
    }
}
