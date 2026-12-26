use std::fs;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::{ddc, sys, wmi};

pub const KIND_DDC: &str = "DDC/CI";
pub const KIND_WMI: &str = "内屏WMI";
pub const NIGHT_START_HOUR: u32 = 0;
pub const NIGHT_END_HOUR: u32 = 8;

/// 可控亮度目标：每台显示器一条。
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub idx: usize,
    pub name: String,
    pub kind: &'static str,
    pub cur: u32,
    pub min: u32,
    pub max: u32,
}

impl Entry {
    pub fn is_wmi(&self) -> bool {
        self.kind == KIND_WMI
    }

    /// 界面标题：外接屏用厂商名，内屏取 WMI InstanceName 的型号段。
    pub fn title(&self) -> String {
        if self.is_wmi() {
            let model = self.name.split('\\').nth(1).unwrap_or("");
            if model.is_empty() {
                "内屏".to_string()
            } else {
                format!("内屏 {model}")
            }
        } else {
            let head = self.name.split('（').next().unwrap_or("").trim();
            if head.is_empty() {
                "外接显示器".to_string()
            } else {
                head.to_string()
            }
        }
    }

    /// 一行说明：协议 + 设备标识。
    pub fn detail(&self) -> String {
        if self.is_wmi() {
            "内屏 WMI · 系统亮度接口".to_string()
        } else if let Some(rest) = self.name.split_once('（') {
            let dev = rest.1.trim_end_matches('）').trim();
            if dev.is_empty() {
                "DDC/CI · 外接显示器".to_string()
            } else {
                format!("DDC/CI · {dev}")
            }
        } else {
            format!("DDC/CI · {}", self.name)
        }
    }

    pub fn kind_short(&self) -> &'static str {
        if self.is_wmi() {
            "内屏 WMI"
        } else {
            "DDC/CI"
        }
    }
}

/// WMI 管着的内屏型号代码。核显会给内屏再模拟一个 DDC 条目（读数是假的 0），
/// DDC 里同型号的条目跳过，避免同一块屏出现两次。
pub fn wmi_excludes(ps: &[wmi::Panel]) -> Vec<String> {
    ps.iter()
        .filter_map(|p| p.instance.split('\\').nth(1).map(String::from))
        .filter(|m| !m.is_empty())
        .collect()
}

/// 用厂商标注名替换型号码（例如面板代码 → 厂商显示名），没有对应名就原样返回。
pub fn pretty(label: &str, names: &[(String, String)]) -> String {
    for (model, friendly) in names {
        if label.starts_with(model.as_str()) {
            return label.replacen(model.as_str(), friendly, 1);
        }
    }
    label.to_string()
}

/// 枚举所有可控亮度的显示器：先 DDC/CI（外接屏），后 WMI（内屏）。
pub fn entries() -> Result<Vec<Entry>, String> {
    let names = wmi::friendly_names();
    let wmi_res = wmi::panels();
    let exclude = match &wmi_res {
        Ok(ps) => wmi_excludes(ps),
        Err(_) => Vec::new(),
    };
    let mut v: Vec<Entry> = Vec::new();
    for s in ddc::snapshot_all(&exclude) {
        let cur = ddc::pct_of_raw(s.min, s.cur, s.max);
        v.push(Entry {
            idx: v.len(),
            name: pretty(&s.name, &names),
            kind: KIND_DDC,
            cur,
            min: s.min,
            max: s.max,
        });
    }
    let ddc_n = v.len();
    match wmi_res {
        Ok(list) => {
            for p in list {
                v.push(Entry {
                    idx: v.len(),
                    name: p.instance,
                    kind: KIND_WMI,
                    cur: p.cur,
                    min: 0,
                    max: 100,
                });
            }
        }
        Err(e) => {
            if ddc_n == 0 {
                return Err(format!("DDC/CI 没有找到可用显示器，内屏 WMI 也失败：{e}"));
            }
        }
    }
    if v.is_empty() {
        return Err("没有找到可控制亮度的显示器".into());
    }
    Ok(v)
}

pub fn targets_of(es: &[Entry], only: Option<usize>) -> Result<Vec<usize>, String> {
    match only {
        Some(i) => {
            if i >= es.len() {
                Err(format!(
                    "编号 {i} 不存在（用 brightctl list 查看，共 {} 个）",
                    es.len()
                ))
            } else {
                Ok(vec![i])
            }
        }
        None => Ok((0..es.len()).collect()),
    }
}

pub fn ddc_count(es: &[Entry]) -> usize {
    es.iter().filter(|e| e.kind == KIND_DDC).count()
}

fn apply_entry_pcts(
    es: &[Entry],
    updates: &[(usize, u32)],
) -> Result<Vec<(usize, u32, &'static str)>, String> {
    let ddc_n = ddc_count(es);
    // 与 entries() 保持同一套排除规则，保证编号对得上。
    let exclude = wmi_excludes(&wmi::panels().unwrap_or_default());
    let mut out = Vec::new();
    for &(i, pct) in updates {
        let e = es.get(i).ok_or_else(|| format!("编号 {i} 不存在"))?;
        let pct = pct.clamp(0, 100);
        let cur = if e.kind == KIND_DDC {
            ddc::set_pct(i, pct, &exclude)?
        } else {
            wmi::set_pct(i - ddc_n, pct)?
        };
        out.push((i, cur, e.kind));
    }
    Ok(out)
}

pub fn apply_pct(pct: u32, only: Option<usize>) -> Result<Vec<(usize, u32, &'static str)>, String> {
    let es = entries()?;
    let targets = targets_of(&es, only)?;
    let pct = pct.clamp(0, 100);
    let updates: Vec<(usize, u32)> = targets.into_iter().map(|i| (i, pct)).collect();
    apply_entry_pcts(&es, &updates)
}

pub fn bump(delta: i32, only: Option<usize>) -> Result<Vec<(usize, u32, &'static str)>, String> {
    let es = entries()?;
    let targets = targets_of(&es, only)?;
    let updates: Vec<(usize, u32)> = targets
        .into_iter()
        .map(|i| (i, (es[i].cur as i32 + delta).clamp(0, 100) as u32))
        .collect();
    apply_entry_pcts(&es, &updates)
}

// ---------------------------------------------------------------------------
// 夜间计划（00:00–08:00）
// ---------------------------------------------------------------------------

pub fn in_night_window_at(hour: u32) -> bool {
    let h = hour % 24;
    if NIGHT_START_HOUR <= NIGHT_END_HOUR {
        h >= NIGHT_START_HOUR && h < NIGHT_END_HOUR
    } else {
        h >= NIGHT_START_HOUR || h < NIGHT_END_HOUR
    }
}

fn night_path() -> Option<PathBuf> {
    // 保持与旧版托盘一致的路径：%APPDATA%\brightctl\night_saved.txt
    let base = std::env::var_os("APPDATA")?;
    let dir = PathBuf::from(base).join("brightctl");
    fs::create_dir_all(&dir).ok()?;
    Some(dir.join("night_saved.txt"))
}

fn load_night() -> Option<Vec<u32>> {
    let path = night_path()?;
    let raw = fs::read_to_string(path).ok()?;
    let vals: Vec<u32> = raw
        .split_whitespace()
        .filter_map(|s| s.parse::<u32>().ok())
        .map(|v| v.min(100))
        .collect();
    if vals.is_empty() {
        None
    } else {
        Some(vals)
    }
}

fn save_night(vals: &[u32]) {
    let Some(path) = night_path() else {
        return;
    };
    let text = vals
        .iter()
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join(" ");
    if let Err(e) = fs::write(path, text) {
        log_line(&format!("保存夜间亮度失败：{e}"));
    }
}

fn clear_night() {
    if let Some(path) = night_path() {
        let _ = fs::remove_file(path);
    }
}

struct NightState {
    started: bool,
    in_window: bool,
    saved: Option<Vec<u32>>,
}

impl Default for NightState {
    fn default() -> Self {
        Self {
            started: false,
            in_window: false,
            saved: None,
        }
    }
}

// ---------------------------------------------------------------------------
// 后台引擎
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Info,
    Ok,
    Busy,
    Err,
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub ready: bool,
    pub data_seq: u64,
    pub entries: Vec<Entry>,
    pub status: String,
    pub tone: Tone,
    pub busy: bool,
    pub night_active: bool,
    pub night_saved: bool,
}

impl Snapshot {
    fn initial() -> Self {
        let hour = sys::local_now().1;
        Self {
            ready: false,
            data_seq: 0,
            entries: Vec::new(),
            status: "正在读取显示器…".to_string(),
            tone: Tone::Busy,
            busy: true,
            night_active: in_night_window_at(hour),
            night_saved: false,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Cmd {
    Refresh,
    Apply {
        target: Option<usize>,
        pct: u32,
        source: &'static str,
    },
    Adjust {
        target: Option<usize>,
        delta: i32,
        source: &'static str,
    },
}

#[derive(Clone)]
pub struct Engine {
    tx: mpsc::Sender<Cmd>,
    snapshot: Arc<Mutex<Snapshot>>,
}

impl Engine {
    pub fn start() -> Self {
        let (tx, rx) = mpsc::channel();
        let snapshot = Arc::new(Mutex::new(Snapshot::initial()));
        let snap_worker = snapshot.clone();
        let _ = thread::Builder::new()
            .name("brightctl-engine".to_string())
            .spawn(move || worker_loop(rx, snap_worker));
        Self { tx, snapshot }
    }

    pub fn apply(&self, target: Option<usize>, pct: u32, source: &'static str) {
        let _ = self.tx.send(Cmd::Apply {
            target,
            pct: pct.clamp(0, 100),
            source,
        });
    }

    pub fn adjust(&self, target: Option<usize>, delta: i32, source: &'static str) {
        let _ = self.tx.send(Cmd::Adjust {
            target,
            delta,
            source,
        });
    }

    pub fn refresh(&self) {
        let _ = self.tx.send(Cmd::Refresh);
    }

    pub fn snapshot(&self) -> Snapshot {
        self.snapshot
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn wait_ready(&self, timeout: Duration) -> Snapshot {
        let start = Instant::now();
        loop {
            let snap = self.snapshot();
            if snap.ready || start.elapsed() >= timeout {
                return snap;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
}

fn update<F: FnOnce(&mut Snapshot)>(snap: &Arc<Mutex<Snapshot>>, f: F) {
    let mut s = snap.lock().unwrap_or_else(|e| e.into_inner());
    f(&mut s);
}

fn worker_loop(rx: Receiver<Cmd>, snap: Arc<Mutex<Snapshot>>) {
    do_refresh(&snap, true);
    let mut night = NightState::default();
    night_tick(&mut night, &snap, sys::local_now().1);
    let mut last_night = Instant::now();

    loop {
        match rx.recv_timeout(Duration::from_secs(2)) {
            Ok(cmd) => match cmd {
                Cmd::Refresh => {
                    update(&snap, |s| {
                        s.busy = true;
                        s.status = "正在重新扫描显示器…".to_string();
                        s.tone = Tone::Busy;
                    });
                    do_refresh(&snap, false);
                }
                Cmd::Apply {
                    target,
                    pct,
                    source,
                } => do_apply(&snap, target, pct, source),
                Cmd::Adjust {
                    target,
                    delta,
                    source,
                } => do_adjust(&snap, target, delta, source),
            },
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        if last_night.elapsed() >= Duration::from_secs(5) {
            night_tick(&mut night, &snap, sys::local_now().1);
            last_night = Instant::now();
        }
    }
}

fn do_refresh(snap: &Arc<Mutex<Snapshot>>, initial: bool) {
    match entries() {
        Ok(es) => {
            let n = es.len();
            update(snap, |s| {
                s.entries = es;
                s.ready = true;
                s.busy = false;
                s.data_seq = s.data_seq.wrapping_add(1);
                s.status = if initial {
                    format!("已同步 {n} 块显示器")
                } else {
                    format!("已重新扫描到 {n} 块显示器")
                };
                s.tone = Tone::Ok;
            });
            log_line(&format!("刷新完成：{n} 块可控显示器"));
        }
        Err(e) => {
            update(snap, |s| {
                s.entries.clear();
                s.ready = true;
                s.busy = false;
                s.data_seq = s.data_seq.wrapping_add(1);
                s.status = format!("扫描失败：{e}");
                s.tone = Tone::Err;
            });
            log_line(&format!("刷新失败：{e}"));
        }
    }
}

fn update_entries_after_apply(snap: &mut Snapshot, result: &[(usize, u32, &'static str)]) {
    match entries() {
        Ok(es) => snap.entries = es,
        Err(_) => {
            for (i, cur, _) in result {
                if let Some(e) = snap.entries.get_mut(*i) {
                    e.cur = *cur;
                }
            }
        }
    }
}

fn target_desc(snap: &Snapshot, target: Option<usize>) -> String {
    match target {
        None => "全部屏幕".to_string(),
        Some(i) => snap
            .entries
            .get(i)
            .map(|e| e.title())
            .unwrap_or_else(|| format!("显示器 {}", i + 1)),
    }
}

fn do_apply(snap: &Arc<Mutex<Snapshot>>, target: Option<usize>, pct: u32, source: &'static str) {
    let pct = pct.clamp(0, 100);
    let label = {
        let s = snap.lock().unwrap_or_else(|e| e.into_inner());
        target_desc(&s, target)
    };
    update(snap, |s| {
        s.busy = true;
        s.status = format!("正在把 {pct}% 同步到{label}…");
        s.tone = Tone::Busy;
    });
    let result = apply_pct(pct, target);
    update(snap, |s| {
        s.busy = false;
        s.data_seq = s.data_seq.wrapping_add(1);
        match result {
            Ok(ref done) => {
                update_entries_after_apply(s, done);
                s.status = format!("{label}已设为 {pct}%");
                s.tone = Tone::Ok;
            }
            Err(ref e) => {
                s.status = format!("设置失败：{e}");
                s.tone = Tone::Err;
            }
        }
    });
    match result {
        Ok(_) => log_line(&format!("{source}：{label} → {pct}%")),
        Err(e) => log_line(&format!("{source}：{label} → {pct}% 失败：{e}")),
    }
}

fn do_adjust(snap: &Arc<Mutex<Snapshot>>, target: Option<usize>, delta: i32, source: &'static str) {
    let label = {
        let s = snap.lock().unwrap_or_else(|e| e.into_inner());
        target_desc(&s, target)
    };
    update(snap, |s| {
        s.busy = true;
        s.status = format!("正在调整{label}…");
        s.tone = Tone::Busy;
    });
    let result: Result<(Vec<(usize, u32, &'static str)>, u32), String> = (|| {
        let es = entries()?;
        let targets = targets_of(&es, target)?;
        let mut updates = Vec::new();
        let mut shown = 0u32;
        for (n, i) in targets.into_iter().enumerate() {
            let v = (es[i].cur as i32 + delta).clamp(0, 100) as u32;
            if n == 0 {
                shown = v;
            }
            updates.push((i, v));
        }
        let done = apply_entry_pcts(&es, &updates)?;
        Ok((done, shown))
    })();
    update(snap, |s| {
        s.busy = false;
        s.data_seq = s.data_seq.wrapping_add(1);
        match result {
            Ok((ref done, shown)) => {
                update_entries_after_apply(s, done);
                let verb = if delta >= 0 { "调高" } else { "调低" };
                s.status = format!("{label}已{verb}至 {shown}%");
                s.tone = Tone::Ok;
            }
            Err(ref e) => {
                s.status = format!("调整失败：{e}");
                s.tone = Tone::Err;
            }
        }
    });
    match result {
        Ok((_, shown)) => log_line(&format!("{source}：{label} {delta:+} → {shown}%")),
        Err(e) => log_line(&format!("{source}：{label} {delta:+} 失败：{e}")),
    }
}

fn restore_values(snap: &Arc<Mutex<Snapshot>>, vals: &[u32], why: &str) -> bool {
    let mut errors = Vec::new();
    for (i, &v) in vals.iter().enumerate() {
        if let Err(e) = apply_pct(v, Some(i)) {
            errors.push(e);
        }
    }
    let ok = errors.is_empty();
    update(snap, |s| {
        s.night_active = false;
        s.night_saved = false;
        s.data_seq = s.data_seq.wrapping_add(1);
        match entries() {
            Ok(es) => s.entries = es,
            Err(e) => {
                if ok {
                    s.status = format!("{why}，但刷新列表失败：{e}");
                    s.tone = Tone::Err;
                    return;
                }
            }
        }
        if ok {
            s.status = why.to_string();
            s.tone = Tone::Ok;
        } else {
            s.status = format!("{why}，部分屏幕失败：{}", errors.join("；"));
            s.tone = Tone::Err;
        }
    });
    log_line(why);
    ok
}

fn night_tick(state: &mut NightState, snap: &Arc<Mutex<Snapshot>>, hour: u32) {
    let now_in = in_night_window_at(hour);
    if !state.started {
        state.started = true;
        state.in_window = now_in;
        if !now_in {
            if let Some(saved) = load_night() {
                restore_values(snap, &saved, "已恢复上次夜间保存的亮度");
                clear_night();
            } else {
                update(snap, |s| s.night_active = false);
            }
        }
    }

    if now_in != state.in_window {
        if now_in {
            let current: Vec<u32> = entries().map(|es| es.iter().map(|e| e.cur).collect()).unwrap_or_default();
            let saved = load_night().unwrap_or_else(|| current.clone());
            save_night(&saved);
            state.saved = Some(saved);
            state.in_window = true;
            match apply_pct(0, None) {
                Ok(_) => {
                    let refreshed = entries();
                    update(snap, |s| {
                        if let Ok(es) = refreshed {
                            s.entries = es;
                        }
                        s.night_active = true;
                        s.night_saved = true;
                        s.busy = false;
                        s.data_seq = s.data_seq.wrapping_add(1);
                        s.status = "夜间计划生效：已自动熄屏，08:00 恢复原亮度".to_string();
                        s.tone = Tone::Ok;
                    });
                    log_line("夜间计划：进入时段，已保存亮度并调至 0%");
                }
                Err(e) => {
                    update(snap, |s| {
                        s.night_active = true;
                        s.night_saved = true;
                        s.data_seq = s.data_seq.wrapping_add(1);
                        s.status = format!("夜间计划熄屏失败：{e}");
                        s.tone = Tone::Err;
                    });
                    log_line(&format!("夜间计划熄屏失败：{e}"));
                }
            }
        } else {
            let saved = state.saved.take().or_else(load_night);
            state.in_window = false;
            clear_night();
            if let Some(vals) = saved {
                restore_values(snap, &vals, "夜间计划结束：已恢复原亮度");
            } else {
                update(snap, |s| {
                    s.night_active = false;
                    s.night_saved = false;
                    s.data_seq = s.data_seq.wrapping_add(1);
                    s.status = "夜间计划结束".to_string();
                    s.tone = Tone::Ok;
                });
                log_line("夜间计划：离开时段（无保存值）");
            }
        }
    }
}

/// 调试/托盘模式日志：写入 %TEMP%\\brightctl.log。
pub fn log_line(msg: &str) {
    let log = std::env::temp_dir().join("brightctl.log");
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&log) {
        use std::io::Write as _;
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let _ = writeln!(f, "[{ts}] {msg}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(idx: usize, cur: u32, kind: &'static str, name: &str) -> Entry {
        Entry {
            idx,
            name: name.to_string(),
            kind,
            cur,
            min: 0,
            max: 100,
        }
    }

    #[test]
    fn night_window_boundaries() {
        assert!(in_night_window_at(0));
        assert!(in_night_window_at(7));
        assert!(!in_night_window_at(8));
        assert!(!in_night_window_at(23));
        assert!(in_night_window_at(24));
    }

    #[test]
    fn display_titles_are_human_readable() {
        let ddc_entry = entry(0, 80, KIND_DDC, "DemoView（\\\\.\\DISPLAY1）");
        assert_eq!(ddc_entry.title(), "DemoView");
        assert_eq!(ddc_entry.detail(), "DDC/CI · \\\\.\\DISPLAY1");
        let wmi_entry = entry(1, 60, KIND_WMI, "DISPLAY\\PANEL0001\\4&0&0&0000");
        assert_eq!(wmi_entry.title(), "内屏 PANEL0001");
        assert_eq!(wmi_entry.detail(), "内屏 WMI · 系统亮度接口");
        let odd = entry(2, 50, KIND_WMI, "BROKEN");
        assert_eq!(odd.title(), "内屏");
        let odd_ddc = entry(3, 50, KIND_DDC, "Generic Monitor");
        assert_eq!(odd_ddc.title(), "Generic Monitor");
        assert_eq!(odd_ddc.detail(), "DDC/CI · Generic Monitor");
    }

    #[test]
    fn targets_validate_monitor_index() {
        let es = vec![entry(0, 72, KIND_DDC, "A"), entry(1, 55, KIND_WMI, "B")];
        assert_eq!(targets_of(&es, None).unwrap(), vec![0, 1]);
        assert!(targets_of(&es, Some(1)).is_ok());
        assert!(targets_of(&es, Some(2)).is_err());
    }
}