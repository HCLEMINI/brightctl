use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use windui::core::{EventCtx, Widget};
use windui::event::{Event, Key, MouseButton, PointerKind};
use windui::prelude::*;
use windui::render::{Canvas, Paint};
use windui::text::TextStyle;
use windui::theme::{ButtonTheme, Metrics};
use windui::{claim_instance, InstanceRole};

use crate::engine::{Engine, Snapshot, Tone};
use crate::sys;

const APP_ID: &str = "brightctl.panel.v2";
const WIN_W: i32 = 500;
const WIN_H: i32 = 720;

const BG: Color = Color::rgb(243, 239, 231);
const SURFACE: Color = Color::rgb(255, 252, 247);
const SURFACE_HOVER: Color = Color::rgb(252, 248, 241);
const TEXT: Color = Color::rgb(35, 29, 24);
const MUTED: Color = Color::rgb(123, 113, 100);
const SUBTLE: Color = Color::rgb(158, 148, 134);
const BORDER: Color = Color::rgb(233, 224, 211);
const ACCENT: Color = Color::rgb(232, 144, 38);
const ACCENT_DEEP: Color = Color::rgb(167, 88, 9);
const AMBER_SOFT: Color = Color::rgb(255, 241, 219);

const ROW_H: i32 = 44;
const ROW_GAP: i32 = 6;
const MEM_PILL_W: i32 = 96;
const ZOOM_PILL_W: i32 = 78;
const ZOOM_MIN: f32 = 0.9;
const ZOOM_MAX: f32 = 1.5;
/// 运行时缩放档位（绝对比例）；自动模式 = 系统 DPI 比例，高分屏封顶 125%。
/// 上限 150%；默认 125% 下私有内存可控制在 10 MB 内，150% 因整窗帧缓冲增大略超 10 MB。
const ZOOM_LEVELS: [f32; 5] = [0.9, 1.0, 1.1, 1.25, 1.5];

pub struct UiOptions {
    pub tray_only: bool,
    pub args: Vec<String>,
}

#[derive(Clone, PartialEq)]
struct MonitorVm {
    title: String,
    detail: String,
    kind: &'static str,
    pct: u32,
}

#[derive(Clone, PartialEq)]
struct UiView {
    ready: bool,
    monitors: Vec<MonitorVm>,
    target: usize,
    pct: u32,
    status: String,
    tone: Tone,
    busy: bool,
    night_active: bool,
    clock: String,
}

impl UiView {
    fn from_snapshot(s: &Snapshot, target: usize, clock: String) -> Self {
        let monitors: Vec<MonitorVm> = s
            .entries
            .iter()
            .map(|e| MonitorVm {
                title: e.title(),
                detail: e.detail(),
                kind: e.kind_short(),
                pct: e.cur,
            })
            .collect();
        let target = clamp_target(target, monitors.len());
        let pct = view_target_pct(&monitors, target);
        Self {
            ready: s.ready,
            monitors,
            target,
            pct,
            status: s.status.clone(),
            tone: s.tone,
            busy: s.busy,
            night_active: s.night_active,
            clock,
        }
    }

    fn demo(clock: String) -> Self {
        let monitors = vec![
            MonitorVm {
                title: "外接显示器".to_string(),
                detail: "DDC/CI · 演示设备".to_string(),
                kind: "DDC/CI",
                pct: 72,
            },
            MonitorVm {
                title: "笔记本内屏".to_string(),
                detail: "内屏 WMI · 系统亮度接口".to_string(),
                kind: "内屏 WMI",
                pct: 56,
            },
        ];
        let pct = view_target_pct(&monitors, 0);
        Self {
            ready: true,
            monitors,
            target: 0,
            pct,
            status: "已同步 2 块显示器".to_string(),
            tone: Tone::Ok,
            busy: false,
            night_active: false,
            clock,
        }
    }

    fn target_label(&self) -> String {
        if self.monitors.is_empty() {
            return "未发现可控显示器".to_string();
        }
        if self.target == 0 {
            format!("全部屏幕 · {} 块显示器", self.monitors.len())
        } else {
            let m = &self.monitors[(self.target - 1).min(self.monitors.len() - 1)];
            format!("{} · {}", m.title, m.kind)
        }
    }

    fn all_pct(&self) -> u32 {
        if self.monitors.is_empty() {
            0
        } else {
            let sum: u32 = self.monitors.iter().map(|m| m.pct).sum();
            ((sum as f32 / self.monitors.len() as f32).round() as u32).clamp(0, 100)
        }
    }
}

fn clamp_target(target: usize, len: usize) -> usize {
    if len == 0 {
        0
    } else {
        target.min(len)
    }
}

fn view_target_pct(monitors: &[MonitorVm], target: usize) -> u32 {
    if monitors.is_empty() {
        return 0;
    }
    if target == 0 {
        let sum: u32 = monitors.iter().map(|m| m.pct).sum();
        ((sum as f32 / monitors.len() as f32).round() as u32).clamp(0, 100)
    } else {
        monitors
            .get(target - 1)
            .map(|m| m.pct)
            .unwrap_or(0)
    }
}

fn zoom_pct(scale: f32) -> u32 {
    (scale * 100.0).round().clamp(0.0, 999.0) as u32
}

fn clamp_zoom(scale: f32) -> f32 {
    scale.clamp(ZOOM_MIN, ZOOM_MAX)
}

fn next_zoom_level(cur_pct: u32, dir: i32) -> Option<f32> {
    if dir > 0 {
        ZOOM_LEVELS.iter().copied().find(|s| zoom_pct(*s) > cur_pct)
    } else {
        ZOOM_LEVELS.iter().copied().rev().find(|s| zoom_pct(*s) < cur_pct)
    }
}

fn zoom_config_path() -> Option<std::path::PathBuf> {
    std::env::var_os("APPDATA").map(|base| {
        std::path::PathBuf::from(base)
            .join("brightctl")
            .join("ui_scale.txt")
    })
}

/// 读取用户固定的缩放档位；`None` = 自动（文件缺失 / auto）。
fn load_zoom_override() -> Option<f32> {
    let raw = std::fs::read_to_string(zoom_config_path()?).ok()?;
    let v = raw.trim().parse::<f32>().ok()?;
    v.is_finite().then(|| clamp_zoom(v))
}

fn save_zoom_override(target: Option<f32>) {
    let Some(path) = zoom_config_path() else {
        return;
    };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let text = match target {
        Some(s) => format!("{:.2}", clamp_zoom(s)),
        None => "auto".to_string(),
    };
    let _ = std::fs::write(path, text);
}

fn env_zoom_override() -> Option<f32> {
    let raw = std::env::var("BRIGHTCTL_UI_SCALE").ok()?;
    let v = raw.trim().parse::<f32>().ok()?;
    v.is_finite().then(|| clamp_zoom(v))
}

fn arg_zoom_scale(args: &[String]) -> Option<f32> {
    let i = args.iter().position(|a| a == "--scale")?;
    let v = args.get(i + 1)?.parse::<f32>().ok()?;
    (v.is_finite() && v > 0.0).then(|| clamp_zoom(v))
}

#[derive(Clone)]
enum Backend {
    Real(Engine),
    Demo,
}

struct UiModel {
    target: usize,
    awaiting: bool,
    sync_seq: u64,
}

struct UiCtx {
    backend: Backend,
    view: Signal<UiView>,
    hero_pct: Signal<f32>,
    mem_tenths: Signal<u32>,
    zoom_pct: Signal<u32>,
    persist_zoom: bool,
    model: RefCell<UiModel>,
    tick: Cell<u32>,
    slider_dragging: Rc<Cell<bool>>,
    skip_next_open_refresh: Cell<bool>,
}

impl UiCtx {
    fn new(
        backend: Backend,
        view: Signal<UiView>,
        hero_pct: Signal<f32>,
        mem_tenths: Signal<u32>,
        zoom_pct: Signal<u32>,
        persist_zoom: bool,
        skip_first_refresh: bool,
    ) -> Rc<Self> {
        Rc::new(Self {
            backend,
            view,
            hero_pct,
            mem_tenths,
            zoom_pct,
            persist_zoom,
            model: RefCell::new(UiModel {
                target: 0,
                awaiting: false,
                sync_seq: 0,
            }),
            tick: Cell::new(0),
            slider_dragging: Rc::new(Cell::new(false)),
            skip_next_open_refresh: Cell::new(skip_first_refresh),
        })
    }

    fn apply_zoom(&self, target: Option<f32>, ctx: Option<&mut EventCtx>) {
        let target = target.map(clamp_zoom);
        let actual = windui::platform::win32::set_active_ui_scale(target)
            .unwrap_or_else(|| target.unwrap_or_else(windui::platform::win32::auto_ui_scale));
        let pct = zoom_pct(actual);
        if self.zoom_pct.get() != pct {
            self.zoom_pct.set(pct);
        }
        if self.persist_zoom {
            save_zoom_override(target);
        }
        let msg = match target {
            Some(_) => format!("界面缩放：{pct}%"),
            None => format!("界面缩放：自动（{pct}%）"),
        };
        self.view.update(|v| {
            v.tone = Tone::Info;
            v.status = msg;
        });
        if let Some(ctx) = ctx {
            ctx.mark_dirty_all();
        }
    }

    fn step_zoom(&self, dir: i32, ctx: Option<&mut EventCtx>) {
        let cur = self.zoom_pct.get();
        match next_zoom_level(cur, dir) {
            Some(level) => self.apply_zoom(Some(level), ctx),
            None => {
                let msg = if dir > 0 {
                    format!("界面缩放已是最大档 {}%", zoom_pct(ZOOM_MAX))
                } else {
                    format!("界面缩放已是最小档 {}%", zoom_pct(ZOOM_MIN))
                };
                self.view.update(|v| {
                    v.tone = Tone::Info;
                    v.status = msg;
                });
                if let Some(ctx) = ctx {
                    ctx.mark_dirty_all();
                }
            }
        }
    }

    fn notify_opened(&self) {
        if window_open("main") {
            return;
        }
        let first = self.skip_next_open_refresh.replace(false);
        if first {
            return;
        }
        if let Backend::Real(engine) = &self.backend {
            engine.refresh();
            self.view.update(|v| {
                v.busy = true;
                v.tone = Tone::Busy;
                v.status = "正在重新扫描显示器…".to_string();
            });
        }
    }

    fn pump(&self, ctx: &mut EventCtx) {
        let tick = self.tick.get().wrapping_add(1);
        self.tick.set(tick);
        if tick % 10 == 1 {
            let mem = sys::memory_tenths_mb();
            if mem != self.mem_tenths.get() {
                self.mem_tenths.set(mem);
            }
            // 自动缩放跟随 DPI；窗口拖到不同 DPI 显示器或系统改缩放时同步标题栏读数。
            if let Some(active) = windui::platform::win32::active_ui_scale() {
                let pct = zoom_pct(active);
                if self.zoom_pct.get() != pct {
                    self.zoom_pct.set(pct);
                }
            }
        }

        let clock = sys::clock_text();
        match &self.backend {
            Backend::Demo => {
                if self.view.get().clock != clock {
                    self.view.update(|v| v.clock = clock);
                    ctx.mark_dirty_all();
                }
            }
            Backend::Real(engine) => {
                let snap = engine.snapshot();
                let (target, awaiting, sync_seq) = {
                    let m = self.model.borrow();
                    (m.target, m.awaiting, m.sync_seq)
                };
                let pending = awaiting && snap.data_seq == sync_seq;
                if pending {
                    return;
                }

                let target = clamp_target(target, snap.entries.len());
                let cand = UiView::from_snapshot(&snap, target, clock);
                let cur = self.view.get();
                let mut changed = false;
                if cur != cand {
                    self.view.set(cand.clone());
                    changed = true;
                }
                if !self.slider_dragging.get()
                    && (self.hero_pct.get() - cand.pct as f32).abs() > 0.01
                {
                    self.hero_pct.set(cand.pct as f32);
                    changed = true;
                }
                {
                    let mut m = self.model.borrow_mut();
                    m.target = target;
                    m.awaiting = false;
                }
                if changed {
                    ctx.mark_dirty_all();
                }
            }
        }
    }

    fn apply_abs(&self, pct: u32, ctx: &mut EventCtx) {
        let pct = pct.min(100);
        let target = self.model.borrow().target;
        self.hero_pct.set(pct as f32);
        match &self.backend {
            Backend::Demo => {
                let label = {
                    let v = self.view.get();
                    if v.target == 0 {
                        "全部屏幕".to_string()
                    } else {
                        v.monitors
                            .get(v.target - 1)
                            .map(|m| m.title.clone())
                            .unwrap_or_else(|| "显示器".to_string())
                    }
                };
                self.view.update(|v| {
                    if v.target == 0 {
                        for m in &mut v.monitors {
                            m.pct = pct;
                        }
                    } else if let Some(m) = v.monitors.get_mut(v.target - 1) {
                        m.pct = pct;
                    }
                    v.pct = pct;
                    v.busy = false;
                    v.tone = Tone::Ok;
                    v.status = format!("{label}已设为 {pct}%");
                });
            }
            Backend::Real(engine) => {
                let label = self.view.get().target_label();
                let seq = engine.snapshot().data_seq;
                {
                    let mut m = self.model.borrow_mut();
                    m.awaiting = true;
                    m.sync_seq = seq;
                }
                engine.apply((target > 0).then(|| target - 1), pct, "控制面板");
                self.view.update(|v| {
                    v.busy = true;
                    v.tone = Tone::Busy;
                    v.status = format!("正在把 {pct}% 同步到{label}…");
                });
            }
        }
        ctx.mark_dirty_all();
    }

    fn adjust(&self, delta: i32, ctx: &mut EventCtx) {
        let cur = self.hero_pct.get().round() as i32;
        let next = (cur + delta).clamp(0, 100) as u32;
        self.apply_abs(next, ctx);
    }

    fn select(&self, sel: usize, ctx: &mut EventCtx) {
        let v = self.view.get();
        let sel = clamp_target(sel, v.monitors.len());
        self.model.borrow_mut().target = sel;
        let pct = view_target_pct(&v.monitors, sel);
        self.hero_pct.set(pct as f32);
        self.view.update(|view| {
            view.target = sel;
            view.pct = pct;
        });
        ctx.mark_dirty_all();
    }

    fn refresh(&self, ctx: &mut EventCtx) {
        match &self.backend {
            Backend::Real(engine) => {
                engine.refresh();
                self.view.update(|v| {
                    v.busy = true;
                    v.tone = Tone::Busy;
                    v.status = "正在重新扫描显示器…".to_string();
                });
            }
            Backend::Demo => {
                self.view.update(|v| {
                    v.busy = false;
                    v.tone = Tone::Info;
                    v.status = "演示模式 · 列表已刷新".to_string();
                });
            }
        }
        ctx.mark_dirty_all();
    }

    fn tray_apply(&self, pct: u32) {
        if let Backend::Real(engine) = &self.backend {
            engine.apply(None, pct, "托盘菜单");
        }
    }

    fn tray_adjust(&self, delta: i32) {
        if let Backend::Real(engine) = &self.backend {
            engine.adjust(None, delta, "托盘菜单");
        }
    }
}

fn app_icon() -> IconSource {
    WindowIcon::from_rgba(
        32,
        32,
        include_bytes!("../assets/app-icon-32.rgba").to_vec(),
    )
    .expect("embedded 32px icon")
    .into()
}

fn warm_theme() -> Theme {
    Theme {
        font_family: Some("Microsoft YaHei UI".to_string()),
        palette: Palette {
            accent: ACCENT,
            accent_hover: Color::rgb(241, 156, 53),
            accent_active: Color::rgb(208, 124, 27),
            on_accent: Color::rgb(38, 25, 8),
            accent_text: Some(ACCENT_DEEP),
            bg: BG,
            surface: SURFACE,
            surface_alt: Color::rgb(249, 245, 238),
            surface_inverse: Color::rgb(34, 29, 24),
            on_surface_inverse: Color::rgb(255, 247, 235),
            text: TEXT,
            text_muted: MUTED,
            text_subtle: SUBTLE,
            text_disabled: Color::rgb(186, 177, 164),
            border: BORDER,
            track: Color::rgb(232, 224, 212),
            placeholder: Color::rgb(174, 164, 151),
            divider: Color::rgb(235, 227, 215),
            danger: Color::rgb(204, 81, 67),
            success: Color::rgb(74, 145, 94),
            warning: Color::rgb(180, 119, 22),
            ..Palette::default()
        },
        metrics: Metrics {
            corner_md: 10.0,
            corner_lg: 16.0,
            control_h: 36,
            control_h_sm: 26,
            font_sm: 11.0,
            font_md: 13.0,
            font_lg: 15.0,
            ..Metrics::default()
        },
        button: ButtonTheme {
            corner: Some(10.0),
            ..ButtonTheme::default()
        },
        ..Theme::default()
    }
}

fn window_request(ui: &Rc<UiCtx>) -> WindowRequest {
    ui.notify_opened();
    let ui_build = ui.clone();
    let ui_keys = ui.clone();
    Window::new("brightctl", WIN_W, WIN_H)
        .single("main")
        .frameless(true)
        .resizable(false)
        .centered(true)
        .icon(app_icon())
        .on_shortcut(move |_ctx, ev| {
            if !ev.pressed || !ev.ctrl {
                return false;
            }
            match ev.key {
                Key::Other(0xBB) | Key::NumpadAdd | Key::Char('+') | Key::Char('=') => {
                    ui_keys.step_zoom(1, None);
                    true
                }
                Key::Other(0xBD) | Key::NumpadSubtract | Key::Char('-') | Key::Char('_') => {
                    ui_keys.step_zoom(-1, None);
                    true
                }
                Key::Other(0x30) | Key::Char('0') => {
                    ui_keys.apply_zoom(None, None);
                    true
                }
                _ => false,
            }
        })
        .content(move || build_root(ui_build.clone()))
}

fn build_root(ui: Rc<UiCtx>) -> Element {
    let current = ui.view.get();
    let loading_empty = current.monitors.is_empty() && !current.ready;
    let capacity = if loading_empty {
        2
    } else {
        current.monitors.len().clamp(1, 3)
    };
    let list_h = if current.monitors.is_empty() && current.ready {
        76
    } else {
        monitor_list_height(capacity + 1)
    };

    let titlebar = Element::row()
        .width_match()
        .height(48)
        .cross(Align::Center)
        .window_drag()
        .padding_edges(Insets::new(14, 0, 0, 0))
        .spacing(6)
        .child(
            Element::image_bytes(include_bytes!("../assets/app-icon-64.png"))
                .size(24, 24),
        )
        .child(
            Element::label("brightctl")
                .font_size(15.0)
                .font_weight(700)
                .fg(TEXT),
        )
        .child(
            Element::label("屏幕亮度")
                .font_size(11.0)
                .fg(MUTED)
                .padding_edges(Insets::new(2, 1, 0, 0)),
        )
        .child(Element::flex_spacer())
        .child(
            Element::leaf()
                .size(ZOOM_PILL_W, 26)
                .widget(ZoomPill {
                    pct: ui.zoom_pct,
                    on_action: {
                        let ui = ui.clone();
                        Rc::new(move |action: ZoomAction, ctx: &mut EventCtx| match action {
                            ZoomAction::Out => ui.step_zoom(-1, Some(ctx)),
                            ZoomAction::Auto => ui.apply_zoom(None, Some(ctx)),
                            ZoomAction::In => ui.step_zoom(1, Some(ctx)),
                        })
                    },
                    hover: Cell::new(0),
                }),
        )
        .child(
            Element::leaf()
                .size(MEM_PILL_W, 26)
                .widget(MemoryPill {
                    tenths: ui.mem_tenths,
                }),
        )
        .child(Element::window_button(WindowButtonKind::Minimize))
        .child(Element::window_button(WindowButtonKind::Close));

    let on_commit = {
        let ui = ui.clone();
        Rc::new(move |pct: u32, ctx: &mut EventCtx| ui.apply_abs(pct, ctx))
    };
    let hero = Element::leaf()
        .width_match()
        .height(244)
        .widget(HeroCard {
            view: ui.view,
            pct: ui.hero_pct,
            on_commit,
            dragging: ui.slider_dragging.clone(),
            track: Cell::new(SliderTrack::default()),
        });

    let on_refresh = {
        let ui = ui.clone();
        Rc::new(move |ctx: &mut EventCtx| ui.refresh(ctx))
    };
    let on_select = {
        let ui = ui.clone();
        Rc::new(move |sel: usize, ctx: &mut EventCtx| ui.select(sel, ctx))
    };

    let monitor_section = Element::col()
        .width_match()
        .spacing(8)
        .child(
            Element::leaf()
                .width_match()
                .height(22)
                .widget(SectionHeader {
                    view: ui.view,
                    on_refresh,
                    hover: Cell::new(false),
                }),
        )
        .child(
            Element::leaf()
                .width_match()
                .height(list_h)
                .widget(MonitorList {
                    view: ui.view,
                    capacity,
                    on_select,
                    hover: Cell::new(usize::MAX),
                }),
        );

    let on_abs = {
        let ui = ui.clone();
        Rc::new(move |pct: u32, ctx: &mut EventCtx| ui.apply_abs(pct, ctx))
    };
    let on_adjust = {
        let ui = ui.clone();
        Rc::new(move |delta: i32, ctx: &mut EventCtx| ui.adjust(delta, ctx))
    };
    let presets = Element::leaf()
        .width_match()
        .height(60)
        .widget(PresetBar {
            pct: ui.hero_pct,
            on_abs,
            on_adjust,
            hover: Cell::new(usize::MAX),
        });

    let night = Element::leaf()
        .width_match()
        .height(86)
        .widget(NightCard { view: ui.view });

    let statusbar = Element::leaf()
        .width_match()
        .height(26)
        .widget(StatusBar { view: ui.view });

    let content = Element::col()
        .width_match()
        .padding_edges(Insets::new(16, 6, 16, 10))
        .spacing(12)
        .child(hero)
        .child(monitor_section)
        .child(presets)
        .child(night)
        .child(statusbar);

    Element::col()
        .fill()
        .bg(BG)
        .child(titlebar)
        .child(Element::scroll().fill().child(content))
}

fn monitor_list_height(rows: usize) -> i32 {
    let rows = rows.max(1) as i32;
    rows * ROW_H + (rows - 1) * ROW_GAP
}

// ---------------------------------------------------------------------------
// 绘制辅助
// ---------------------------------------------------------------------------

fn txt(size: f32, weight: u16) -> TextStyle<'static> {
    TextStyle::new(size).with_weight(weight)
}

fn num_txt(size: f32, weight: u16) -> TextStyle<'static> {
    TextStyle {
        family: Some("Segoe UI"),
        ..TextStyle::new(size).with_weight(weight)
    }
}

fn fit_text(canvas: &mut dyn Canvas, text: &str, ts: &TextStyle<'_>, max_w: i32) -> String {
    if max_w <= 0 {
        return String::new();
    }
    if canvas.measure_text(text, ts).w <= max_w {
        return text.to_string();
    }
    let mut out = String::new();
    for ch in text.chars() {
        out.push(ch);
        if canvas.measure_text(&format!("{out}…"), ts).w > max_w {
            out.pop();
            break;
        }
    }
    out.push('…');
    out
}

fn mix(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    let m = |x: u8, y: u8| -> u8 { (x as f32 + (y as f32 - x as f32) * t).round() as u8 };
    Color::rgb(m(a.r, b.r), m(a.g, b.g), m(a.b, b.b))
}

// ---------------------------------------------------------------------------
// 标题栏：界面缩放胶囊 + 内存读数
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum ZoomAction {
    Out,
    Auto,
    In,
}

struct ZoomPill {
    pct: Signal<u32>,
    on_action: Rc<dyn Fn(ZoomAction, &mut EventCtx)>,
    /// 0 无悬停，1 缩小（−），2 当前百分比（点击恢复自动），3 放大（+）
    hover: Cell<u8>,
}

impl ZoomPill {
    fn zone(&self, bounds: Rect, px: i32, py: i32) -> u8 {
        if px < bounds.x || px >= bounds.x + bounds.w || py < bounds.y || py >= bounds.y + bounds.h
        {
            return 0;
        }
        let rel = px - bounds.x;
        if rel < 22 {
            1
        } else if rel >= bounds.w - 22 {
            3
        } else {
            2
        }
    }
}

impl Widget for ZoomPill {
    fn cursor(&self) -> CursorShape {
        CursorShape::Hand
    }

    fn focusable(&self) -> bool {
        // 必须声明为可聚焦：标题栏挂了 window_drag，windui 的 WM_NCHITTEST 会把
        // 非交互控件所在区域判成 HTCAPTION，真实鼠标点击会被拖窗吞掉，根本到不了 on_event。
        true
    }

    fn paint(
        &self,
        bounds: Rect,
        _content: Rect,
        _focused: bool,
        _enabled: bool,
        canvas: &mut dyn Canvas,
        _style: &Style,
    ) {
        let x = bounds.x as f32;
        let y = bounds.y as f32;
        let w = bounds.w as f32;
        let h = bounds.h as f32;
        canvas.fill_round_rect(x, y, w, h, 13.0, &Paint::fill(Color::rgb(235, 228, 216)));
        canvas.stroke_round_rect(
            x + 0.5,
            y + 0.5,
            w - 1.0,
            h - 1.0,
            12.5,
            1.0,
            &Paint::fill(Color::rgb(224, 214, 198)),
        );

        let hov = self.hover.get();
        if hov != 0 {
            let (zx, zw) = match hov {
                1 => (x + 2.0, 20.0),
                2 => (x + 21.0, w - 42.0),
                _ => (x + w - 22.0, 20.0),
            };
            canvas.fill_round_rect(
                zx,
                y + 2.0,
                zw,
                h - 4.0,
                10.0,
                &Paint::fill(Color::rgb(255, 236, 207)),
            );
        }

        let glyph = if hov == 1 || hov == 3 {
            ACCENT_DEEP
        } else {
            Color::rgb(73, 63, 52)
        };
        let cy = y + h / 2.0;
        // 缩小：横线
        canvas.fill_round_rect(x + 8.0, cy - 0.8, 7.0, 1.6, 0.8, &Paint::fill(glyph));
        // 放大：加号
        canvas.fill_round_rect(x + w - 15.0, cy - 0.8, 7.0, 1.6, 0.8, &Paint::fill(glyph));
        canvas.fill_round_rect(x + w - 12.8, cy - 3.5, 1.6, 7.0, 0.8, &Paint::fill(glyph));

        let label = format!("{}%", self.pct.get());
        let fg = if hov == 2 {
            ACCENT_DEEP
        } else {
            Color::rgb(73, 63, 52)
        };
        canvas.draw_text(
            &label,
            Rect::new(bounds.x + 20, bounds.y, bounds.w - 40, bounds.h),
            fg,
            Align::Center,
            &num_txt(10.3, 600),
        );
    }

    fn on_event(&mut self, ctx: &mut EventCtx, ev: &Event) -> bool {
        let Event::Pointer(p) = ev else {
            return false;
        };
        let b = ctx.bounds();
        match p.kind {
            PointerKind::Move => {
                let z = self.zone(b, p.pos.x, p.pos.y);
                if z != self.hover.get() {
                    self.hover.set(z);
                    ctx.mark_dirty();
                }
                false
            }
            PointerKind::Leave => {
                if self.hover.replace(0) != 0 {
                    ctx.mark_dirty();
                }
                false
            }
            PointerKind::Down if p.button == MouseButton::Left => {
                match self.zone(b, p.pos.x, p.pos.y) {
                    1 => {
                        (self.on_action)(ZoomAction::Out, ctx);
                        true
                    }
                    2 => {
                        (self.on_action)(ZoomAction::Auto, ctx);
                        true
                    }
                    3 => {
                        (self.on_action)(ZoomAction::In, ctx);
                        true
                    }
                    _ => false,
                }
            }
            _ => false,
        }
    }
}

struct MemoryPill {
    tenths: Signal<u32>,
}

impl Widget for MemoryPill {
    fn paint(
        &self,
        bounds: Rect,
        _content: Rect,
        _focused: bool,
        _enabled: bool,
        canvas: &mut dyn Canvas,
        _style: &Style,
    ) {
        let x = bounds.x as f32;
        let y = bounds.y as f32;
        let w = bounds.w as f32;
        let h = bounds.h as f32;
        canvas.fill_round_rect(x, y, w, h, 13.0, &Paint::fill(Color::rgb(235, 228, 216)));
        canvas.stroke_round_rect(
            x + 0.5,
            y + 0.5,
            w - 1.0,
            h - 1.0,
            12.5,
            1.0,
            &Paint::fill(Color::rgb(224, 214, 198)),
        );
        canvas.fill_circle(x + 12.0, y + h / 2.0, 3.0, &Paint::fill(ACCENT));
        let label = format!("内存 {:.1} MB", self.tenths.get() as f32 / 10.0);
        canvas.draw_text(
            &label,
            Rect::new(bounds.x + 19, bounds.y, bounds.w - 24, bounds.h),
            Color::rgb(73, 63, 52),
            Align::Start,
            &txt(10.3, 600),
        );
    }
}

// ---------------------------------------------------------------------------
// 主卡片：大数字 + 弧形刻度 + 自绘滑块
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Default)]
struct SliderTrack {
    x: i32,
    w: i32,
    cy: i32,
}

struct HeroCard {
    view: Signal<UiView>,
    pct: Signal<f32>,
    on_commit: Rc<dyn Fn(u32, &mut EventCtx)>,
    dragging: Rc<Cell<bool>>,
    track: Cell<SliderTrack>,
}

impl HeroCard {
    fn hit_slider(&self, px: i32, py: i32) -> bool {
        let t = self.track.get();
        t.w > 0
            && px >= t.x - 16
            && px <= t.x + t.w + 16
            && py >= t.cy - 20
            && py <= t.cy + 24
    }

    fn set_from_x(&self, px: i32) {
        let t = self.track.get();
        if t.w <= 0 {
            return;
        }
        let frac = ((px - t.x) as f32 / t.w as f32).clamp(0.0, 1.0);
        let val = (frac * 100.0).round();
        if (self.pct.get() - val).abs() > 0.01 {
            self.pct.set(val);
        }
    }
}

impl Widget for HeroCard {
    fn cursor(&self) -> CursorShape {
        CursorShape::SizeWE
    }

    fn paint(
        &self,
        bounds: Rect,
        _content: Rect,
        _focused: bool,
        _enabled: bool,
        canvas: &mut dyn Canvas,
        _style: &Style,
    ) {
        let bx = bounds.x;
        let by = bounds.y;
        let bw = bounds.w;
        let bh = bounds.h;
        let x = bx as f32;
        let y = by as f32;
        let w = bw as f32;
        let h = bh as f32;

        canvas.draw_shadow(
            bx as f32,
            (by + 3) as f32,
            bw as f32,
            bh as f32,
            22.0,
            14.0,
            Color::rgba(76, 52, 24, 34),
        );
        canvas.fill_round_rect(
            x,
            y,
            w,
            h,
            22.0,
            &Paint::gradient(Gradient::linear(
                (0.0, 0.0),
                (1.0, 1.0),
                vec![
                    (0.0, Color::rgb(41, 34, 28)),
                    (0.55, Color::rgb(27, 23, 19)),
                    (1.0, Color::rgb(45, 32, 19)),
                ],
            )),
        );
        canvas.fill_round_rect(
            x,
            y,
            w,
            h,
            22.0,
            &Paint::gradient(Gradient::radial(
                (0.86, 0.22),
                1.05,
                vec![
                    (0.0, Color::rgba(255, 184, 74, 58)),
                    (0.45, Color::rgba(255, 156, 46, 18)),
                    (1.0, Color::rgba(255, 150, 40, 0)),
                ],
            )),
        );
        canvas.stroke_round_rect(
            x + 0.5,
            y + 0.5,
            w - 1.0,
            h - 1.0,
            21.5,
            1.0,
            &Paint::fill(Color::rgba(255, 230, 188, 34)),
        );

        // 顶部标签
        canvas.draw_text(
            "当前亮度",
            Rect::new(bx + 22, by + 17, 120, 18),
            Color::rgba(255, 244, 226, 178),
            Align::Start,
            &txt(11.0, 500),
        );
        let tag_x = bx + bw - 108;
        let tag_y = by + 16;
        canvas.fill_round_rect(
            tag_x as f32,
            tag_y as f32,
            86.0,
            22.0,
            11.0,
            &Paint::fill(Color::rgba(255, 255, 255, 20)),
        );
        canvas.fill_circle(tag_x as f32 + 14.0, tag_y as f32 + 11.0, 3.0, &Paint::fill(Color::rgb(255, 190, 92)));
        canvas.draw_text(
            "本地控制",
            Rect::new(tag_x + 22, tag_y, 58, 22),
            Color::rgba(255, 236, 206, 208),
            Align::Start,
            &txt(10.0, 500),
        );

        // 大数字
        let val = self.pct.get().clamp(0.0, 100.0);
        let pct_i = val.round() as u32;
        let val_str = pct_i.to_string();
        let ts_num = num_txt(66.0, 700);
        canvas.draw_text(
            &val_str,
            Rect::new(bx + 22, by + 39, 196, 76),
            Color::rgb(255, 249, 239),
            Align::Start,
            &ts_num,
        );
        let nw = canvas.measure_text(&val_str, &ts_num).w;
        canvas.draw_text(
            "%",
            Rect::new(bx + 22 + nw + 4, by + 71, 40, 30),
            Color::rgb(255, 182, 76),
            Align::Start,
            &num_txt(21.0, 600),
        );

        // 目标 & 提示
        let tgt = self.view.get().target_label();
        let ts_target = txt(12.0, 500);
        let tgt_text = fit_text(canvas, &tgt, &ts_target, bw - 44 - 112);
        canvas.draw_text(
            &tgt_text,
            Rect::new(bx + 22, by + 121, bw - 130, 20),
            Color::rgb(255, 232, 198),
            Align::Start,
            &ts_target,
        );
        canvas.draw_text(
            "拖动滑块或点击预设 · 支持逐屏调节",
            Rect::new(bx + 22, by + 145, bw - 44, 16),
            Color::rgba(255, 236, 208, 118),
            Align::Start,
            &txt(10.2, 400),
        );

        // 右侧太阳刻度盘
        let cx = bx as f32 + bw as f32 - 82.0;
        let cy = by as f32 + 84.0;
        let radius = 40.0f32;
        let n = 29;
        let a0 = 140.0f32.to_radians();
        let a1 = 400.0f32.to_radians();
        let frac = val / 100.0;
        for i in 0..n {
            let t = i as f32 / (n - 1) as f32;
            let ang = a0 + (a1 - a0) * t;
            let (ux, uy) = (ang.cos(), ang.sin());
            let active = t <= frac + 0.001;
            let r0 = if active { radius - 4.0 } else { radius - 2.0 };
            let r1 = radius + 6.0;
            let color = if active {
                Color::rgb(255, 194, 92)
            } else {
                Color::rgba(255, 255, 255, 32)
            };
            let width = if active { 3.2 } else { 2.4 };
            canvas.draw_line(
                cx + ux * r0,
                cy + uy * r0,
                cx + ux * r1,
                cy + uy * r1,
                width,
                &Paint::fill(color),
            );
        }
        let glow_a = (10.0 + frac * 18.0) as u8;
        let halo_a = (24.0 + frac * 38.0) as u8;
        let hi_a = (28.0 + frac * 58.0) as u8;
        canvas.fill_circle(cx, cy, 31.0 + frac * 5.0, &Paint::fill(Color::rgba(255, 177, 62, glow_a)));
        canvas.fill_circle(cx, cy, 24.0, &Paint::fill(Color::rgba(255, 184, 76, halo_a)));
        let orb = mix(Color::rgb(94, 78, 58), Color::rgb(255, 180, 66), 0.2 + frac * 0.8);
        canvas.fill_circle(cx, cy, 18.0, &Paint::fill(orb));
        canvas.fill_circle(
            cx - 4.0,
            cy - 5.0,
            8.0,
            &Paint::fill(Color::rgba(255, 244, 206, hi_a)),
        );

        // 滑块
        let tx0 = bx + 22;
        let tw = bw - 44;
        let ty = by + bh - 41;
        self.track.set(SliderTrack { x: tx0, w: tw, cy: ty });
        let txf = tx0 as f32;
        let tyf = ty as f32;
        let twf = tw as f32;
        canvas.fill_round_rect(txf, tyf - 4.0, twf, 8.0, 4.0, &Paint::fill(Color::rgba(255, 255, 255, 28)));
        let fill_w = twf * frac;
        if fill_w > 0.5 {
            canvas.fill_round_rect(
                txf,
                tyf - 4.0,
                fill_w.min(twf),
                8.0,
                4.0,
                &Paint::fill(Color::rgb(255, 177, 58)),
            );
        }
        let thumb_x = txf + fill_w;
        canvas.fill_circle(thumb_x, tyf, 12.5, &Paint::fill(Color::rgba(255, 181, 62, 42)));
        canvas.fill_circle(thumb_x, tyf, 9.0, &Paint::fill(Color::rgb(255, 250, 240)));
        canvas.fill_circle(thumb_x, tyf, 3.4, &Paint::fill(Color::rgb(235, 142, 32)));

        let ts_end = num_txt(10.0, 500);
        canvas.draw_text(
            "0",
            Rect::new(bx + 22, by + bh - 23, 28, 14),
            Color::rgba(255, 244, 226, 122),
            Align::Start,
            &ts_end,
        );
        canvas.draw_text(
            "100",
            Rect::new(bx + bw - 22 - 36, by + bh - 23, 36, 14),
            Color::rgba(255, 244, 226, 122),
            Align::End,
            &ts_end,
        );
    }

    fn on_event(&mut self, ctx: &mut EventCtx, ev: &Event) -> bool {
        let Event::Pointer(p) = ev else {
            return false;
        };
        match p.kind {
            PointerKind::Down if p.button == MouseButton::Left => {
                if self.hit_slider(p.pos.x, p.pos.y) {
                    self.dragging.set(true);
                    ctx.capture();
                    self.set_from_x(p.pos.x);
                    ctx.mark_dirty();
                    true
                } else {
                    false
                }
            }
            PointerKind::Move if self.dragging.get() => {
                self.set_from_x(p.pos.x);
                ctx.mark_dirty();
                true
            }
            PointerKind::Up if self.dragging.get() && p.button == MouseButton::Left => {
                self.set_from_x(p.pos.x);
                self.dragging.set(false);
                ctx.release_capture();
                ctx.mark_dirty();
                let pct = self.pct.get().round().clamp(0.0, 100.0) as u32;
                let cb = self.on_commit.clone();
                cb(pct, ctx);
                true
            }
            _ => false,
        }
    }
}

// ---------------------------------------------------------------------------
// 区段标题 + 刷新按钮
// ---------------------------------------------------------------------------

struct SectionHeader {
    view: Signal<UiView>,
    on_refresh: Rc<dyn Fn(&mut EventCtx)>,
    hover: Cell<bool>,
}

impl SectionHeader {
    fn hit(&self, bounds: Rect, px: i32, py: i32) -> bool {
        let pill_w = 66;
        let px0 = bounds.x + bounds.w - pill_w;
        px >= px0 && px <= px0 + pill_w && py >= bounds.y && py <= bounds.y + bounds.h
    }
}

impl Widget for SectionHeader {
    fn cursor(&self) -> CursorShape {
        CursorShape::Hand
    }

    fn paint(
        &self,
        bounds: Rect,
        _content: Rect,
        _focused: bool,
        _enabled: bool,
        canvas: &mut dyn Canvas,
        _style: &Style,
    ) {
        let v = self.view.get();
        canvas.draw_text(
            "显示器",
            Rect::new(bounds.x + 2, bounds.y, 54, bounds.h),
            Color::rgb(77, 67, 55),
            Align::Start,
            &txt(12.5, 700),
        );
        if !v.monitors.is_empty() {
            let count = format!("{} 块可控", v.monitors.len());
            canvas.draw_text(
                &count,
                Rect::new(bounds.x + 52, bounds.y, 120, bounds.h),
                SUBTLE,
                Align::Start,
                &txt(10.7, 500),
            );
        }
        let pill_w = 66;
        let px = bounds.x + bounds.w - pill_w;
        let py = bounds.y;
        let hov = self.hover.get();
        let (bg, border, fg) = if hov {
            (Color::rgb(246, 234, 214), Color::rgb(226, 196, 150), ACCENT_DEEP)
        } else {
            (Color::rgb(251, 248, 242), Color::rgb(228, 217, 201), Color::rgb(102, 91, 78))
        };
        canvas.fill_round_rect(px as f32, py as f32, pill_w as f32, bounds.h as f32, 11.0, &Paint::fill(bg));
        canvas.stroke_round_rect(
            px as f32 + 0.5,
            py as f32 + 0.5,
            pill_w as f32 - 1.0,
            bounds.h as f32 - 1.0,
            10.5,
            1.0,
            &Paint::fill(border),
        );
        canvas.draw_text(
            if v.busy { "扫描中" } else { "刷新列表" },
            Rect::new(px, py, pill_w, bounds.h),
            fg,
            Align::Center,
            &txt(10.2, 600),
        );
    }

    fn on_event(&mut self, ctx: &mut EventCtx, ev: &Event) -> bool {
        let Event::Pointer(p) = ev else {
            return false;
        };
        let b = ctx.bounds();
        match p.kind {
            PointerKind::Move => {
                let h = self.hit(b, p.pos.x, p.pos.y);
                if h != self.hover.get() {
                    self.hover.set(h);
                    ctx.mark_dirty();
                }
                false
            }
            PointerKind::Leave => {
                if self.hover.replace(false) {
                    ctx.mark_dirty();
                }
                false
            }
            PointerKind::Down if p.button == MouseButton::Left => {
                if self.hit(b, p.pos.x, p.pos.y) {
                    let cb = self.on_refresh.clone();
                    cb(ctx);
                    true
                } else {
                    false
                }
            }
            _ => false,
        }
    }
}

// ---------------------------------------------------------------------------
// 显示器列表（全部 + 各屏）
// ---------------------------------------------------------------------------

struct MonitorList {
    view: Signal<UiView>,
    capacity: usize,
    on_select: Rc<dyn Fn(usize, &mut EventCtx)>,
    hover: Cell<usize>,
}

impl MonitorList {
    fn hit_row(&self, bounds: Rect, px: i32, py: i32, v: &UiView) -> Option<usize> {
        if v.monitors.is_empty() {
            return None;
        }
        if px < bounds.x || px > bounds.x + bounds.w {
            return None;
        }
        let visible = v.monitors.len().min(self.capacity);
        for row in 0..=visible {
            let y0 = bounds.y + row as i32 * (ROW_H + ROW_GAP);
            if py >= y0 && py <= y0 + ROW_H {
                return Some(row);
            }
        }
        None
    }
}

impl Widget for MonitorList {
    fn cursor(&self) -> CursorShape {
        if self.view.get().monitors.is_empty() {
            CursorShape::Arrow
        } else {
            CursorShape::Hand
        }
    }

    fn paint(
        &self,
        bounds: Rect,
        _content: Rect,
        _focused: bool,
        _enabled: bool,
        canvas: &mut dyn Canvas,
        _style: &Style,
    ) {
        let v = self.view.get();
        let bx = bounds.x;
        let by = bounds.y;
        let bw = bounds.w;

        if v.monitors.is_empty() {
            let card_h = 76;
            canvas.fill_round_rect(bx as f32, by as f32, bw as f32, card_h as f32, 16.0, &Paint::fill(SURFACE));
            canvas.stroke_round_rect(
                bx as f32 + 0.5,
                by as f32 + 0.5,
                bw as f32 - 1.0,
                card_h as f32 - 1.0,
                15.5,
                1.0,
                &Paint::fill(BORDER),
            );
            let icx = bx as f32 + 34.0;
            let icy = by as f32 + card_h as f32 / 2.0;
            canvas.fill_circle(icx, icy, 18.0, &Paint::fill(AMBER_SOFT));
            canvas.draw_text(
                if v.ready { "!" } else { "…" },
                Rect::new(bx + 22, by + 28, 24, 20),
                ACCENT_DEEP,
                Align::Center,
                &num_txt(15.0, 700),
            );
            let (t1, t2): (&str, String) = if !v.ready {
                ("正在扫描显示器…", "正在读取 DDC/CI 与 WMI 亮度接口".to_string())
            } else if v.tone == Tone::Err {
                ("未发现可控显示器", v.status.clone())
            } else {
                (
                    "未发现可控显示器",
                    "确认显示器支持 DDC/CI，然后点击右上角刷新列表".to_string(),
                )
            };
            let tw = bw - 64 - 18;
            let ts1 = txt(12.5, 600);
            let t1f = fit_text(canvas, t1, &ts1, tw);
            canvas.draw_text(&t1f, Rect::new(bx + 64, by + 17, tw, 18), TEXT, Align::Start, &ts1);
            let ts2 = txt(10.4, 400);
            let t2f = fit_text(canvas, &t2, &ts2, tw);
            canvas.draw_text(&t2f, Rect::new(bx + 64, by + 38, tw, 17), MUTED, Align::Start, &ts2);
            return;
        }

        let all_sel = v.target == 0;
        let all_hover = self.hover.get() == 0;
        let all_pct = v.all_pct();
        let all_detail = format!("同步控制 {} 块显示器 · 统一调节", v.monitors.len());
        paint_row(
            canvas,
            bx,
            by,
            bw,
            true,
            all_sel,
            all_hover,
            "全部屏幕",
            &all_detail,
            all_pct,
        );

        let visible = v.monitors.len().min(self.capacity);
        for i in 0..visible {
            let m = &v.monitors[i];
            let sel = v.target == i + 1;
            let hov = self.hover.get() == i + 1;
            let y = by + (i as i32 + 1) * (ROW_H + ROW_GAP);
            paint_row(
                canvas,
                bx,
                y,
                bw,
                false,
                sel,
                hov,
                &m.title,
                &m.detail,
                m.pct,
            );
        }
    }

    fn on_event(&mut self, ctx: &mut EventCtx, ev: &Event) -> bool {
        let Event::Pointer(p) = ev else {
            return false;
        };
        let b = ctx.bounds();
        match p.kind {
            PointerKind::Move => {
                let v = self.view.get();
                let h = self.hit_row(b, p.pos.x, p.pos.y, &v).unwrap_or(usize::MAX);
                if h != self.hover.get() {
                    self.hover.set(h);
                    ctx.mark_dirty();
                }
                false
            }
            PointerKind::Leave => {
                if self.hover.replace(usize::MAX) != usize::MAX {
                    ctx.mark_dirty();
                }
                false
            }
            PointerKind::Down if p.button == MouseButton::Left => {
                let v = self.view.get();
                if let Some(sel) = self.hit_row(b, p.pos.x, p.pos.y, &v) {
                    let cb = self.on_select.clone();
                    cb(sel, ctx);
                    true
                } else {
                    false
                }
            }
            _ => false,
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_row(
    canvas: &mut dyn Canvas,
    x: i32,
    y: i32,
    w: i32,
    is_all: bool,
    selected: bool,
    hovered: bool,
    title: &str,
    detail: &str,
    pct: u32,
) {
    let (bg, border, bw) = if selected {
        (Color::rgb(255, 243, 222), Color::rgb(241, 184, 96), 1.4)
    } else if hovered {
        (SURFACE_HOVER, Color::rgb(228, 216, 198), 1.0)
    } else {
        (Color::rgb(255, 253, 249), BORDER, 1.0)
    };
    canvas.fill_round_rect(x as f32, y as f32, w as f32, ROW_H as f32, 14.0, &Paint::fill(bg));
    canvas.stroke_round_rect(
        x as f32 + bw * 0.5,
        y as f32 + bw * 0.5,
        w as f32 - bw,
        ROW_H as f32 - bw,
        14.0 - bw * 0.5,
        bw,
        &Paint::fill(border),
    );
    if selected {
        canvas.fill_round_rect(
            x as f32 + 1.0,
            y as f32 + 11.0,
            3.0,
            ROW_H as f32 - 22.0,
            1.5,
            &Paint::fill(ACCENT),
        );
    }

    // 图标圆底 + 显示器图标
    let icx = x as f32 + 25.0;
    let icy = y as f32 + ROW_H as f32 / 2.0;
    let icon_bg = if selected {
        Color::rgb(255, 231, 195)
    } else {
        Color::rgb(243, 237, 228)
    };
    canvas.fill_circle(icx, icy, 15.0, &Paint::fill(icon_bg));
    let ink = if selected {
        Color::rgb(166, 87, 8)
    } else {
        Color::rgb(103, 92, 80)
    };
    let ink_soft = if selected {
        Color::rgba(166, 87, 8, 110)
    } else {
        Color::rgba(103, 92, 80, 74)
    };
    let p_ink = Paint::fill(ink);
    if is_all {
        canvas.stroke_round_rect(icx - 10.0, icy - 8.0, 14.0, 10.0, 2.6, 1.4, &Paint::fill(ink_soft));
        canvas.fill_round_rect(icx - 5.0, icy - 4.0, 14.0, 10.0, 2.4, &Paint::fill(icon_bg));
        canvas.stroke_round_rect(icx - 5.0, icy - 4.0, 14.0, 10.0, 2.4, 1.5, &p_ink);
        canvas.draw_line(icx + 2.0, icy + 6.0, icx + 2.0, icy + 8.0, 1.5, &p_ink);
        canvas.draw_line(icx - 1.0, icy + 8.0, icx + 5.0, icy + 8.0, 1.5, &p_ink);
    } else {
        canvas.stroke_round_rect(icx - 8.0, icy - 7.0, 16.0, 11.0, 2.4, 1.5, &p_ink);
        canvas.draw_line(icx, icy + 4.0, icx, icy + 7.5, 1.5, &p_ink);
        canvas.draw_line(icx - 4.0, icy + 7.5, icx + 4.0, icy + 7.5, 1.5, &p_ink);
    }

    // 文本
    let title_w = w - 46 - 100;
    let ts_title = txt(12.6, 600);
    let title_f = fit_text(canvas, title, &ts_title, title_w);
    canvas.draw_text(
        &title_f,
        Rect::new(x + 46, y + 6, title_w, 18),
        if selected { Color::rgb(58, 41, 18) } else { TEXT },
        Align::Start,
        &ts_title,
    );
    let ts_detail = txt(10.2, 400);
    let detail_f = fit_text(canvas, detail, &ts_detail, title_w);
    canvas.draw_text(
        &detail_f,
        Rect::new(x + 46, y + 23, title_w, 16),
        if selected { Color::rgb(139, 103, 58) } else { Color::rgb(138, 127, 114) },
        Align::Start,
        &ts_detail,
    );

    // 右侧百分比 + 选中对勾
    let ts_pct = num_txt(15.0, 700);
    canvas.draw_text(
        &format!("{pct}%"),
        Rect::new(x + w - 90, y, 48, ROW_H),
        if selected { ACCENT_DEEP } else { Color::rgb(63, 53, 43) },
        Align::End,
        &ts_pct,
    );
    if selected {
        let cx = x as f32 + w as f32 - 23.0;
        let cy = y as f32 + ROW_H as f32 / 2.0;
        canvas.fill_circle(cx, cy, 9.0, &Paint::fill(Color::rgb(241, 162, 56)));
        let p = Paint::fill(Color::rgb(58, 35, 5));
        canvas.draw_line(cx - 4.0, cy + 0.2, cx - 1.2, cy + 3.0, 1.9, &p);
        canvas.draw_line(cx - 1.2, cy + 3.0, cx + 4.0, cy - 3.0, 1.9, &p);
    }
}

// ---------------------------------------------------------------------------
// 快捷预设
// ---------------------------------------------------------------------------

const PRESET_LABELS: [&str; 6] = ["−10%", "25%", "50%", "75%", "100%", "+10%"];
const PRESET_VALUES: [u32; 4] = [25, 50, 75, 100];

struct PresetBar {
    pct: Signal<f32>,
    on_abs: Rc<dyn Fn(u32, &mut EventCtx)>,
    on_adjust: Rc<dyn Fn(i32, &mut EventCtx)>,
    hover: Cell<usize>,
}

impl PresetBar {
    fn chip_geom(&self, bounds: Rect, idx: usize) -> (i32, i32, i32, i32) {
        let pad = 10;
        let gap = 6;
        let total_w = bounds.w - pad * 2 - gap * 5;
        let chip_w = total_w as f32 / 6.0;
        let x0 = bounds.x + pad;
        let x = x0 + ((chip_w + gap as f32) * idx as f32).round() as i32;
        let x1 = x0 + ((chip_w + gap as f32) * (idx as f32 + 1.0)).round() as i32 - gap;
        (x, bounds.y + 10, (x1 - x).max(1), 40)
    }

    fn hit(&self, bounds: Rect, px: i32, py: i32) -> Option<usize> {
        if py < bounds.y + 10 || py > bounds.y + 50 {
            return None;
        }
        (0..6).find(|&i| {
            let (x, _, w, _) = self.chip_geom(bounds, i);
            px >= x && px <= x + w
        })
    }
}

impl Widget for PresetBar {
    fn cursor(&self) -> CursorShape {
        CursorShape::Hand
    }

    fn paint(
        &self,
        bounds: Rect,
        _content: Rect,
        _focused: bool,
        _enabled: bool,
        canvas: &mut dyn Canvas,
        _style: &Style,
    ) {
        canv_card(canvas, bounds, 16.0);
        let cur = self.pct.get().round().clamp(0.0, 100.0) as u32;
        for i in 0..6 {
            let (x, y, w, h) = self.chip_geom(bounds, i);
            let hovered = self.hover.get() == i;
            let is_adjust = i == 0 || i == 5;
            let is_preset = (1..=4).contains(&i);
            let active_preset = is_preset && cur == PRESET_VALUES[i - 1];
            let (bg, border, fg) = if hovered {
                (Color::rgb(255, 241, 220), Color::rgb(240, 190, 118), ACCENT_DEEP)
            } else if active_preset {
                (Color::rgb(255, 239, 211), Color::rgb(240, 186, 106), ACCENT_DEEP)
            } else if is_adjust {
                (Color::rgb(255, 248, 236), Color::rgb(239, 223, 198), Color::rgb(153, 91, 21))
            } else {
                (Color::rgb(248, 244, 237), Color::rgb(235, 227, 215), Color::rgb(87, 76, 64))
            };
            canvas.fill_round_rect(x as f32, y as f32, w as f32, h as f32, 11.0, &Paint::fill(bg));
            canvas.stroke_round_rect(
                x as f32 + 0.5,
                y as f32 + 0.5,
                w as f32 - 1.0,
                h as f32 - 1.0,
                10.5,
                1.0,
                &Paint::fill(border),
            );
            canvas.draw_text(
                PRESET_LABELS[i],
                Rect::new(x, y, w, h),
                fg,
                Align::Center,
                &txt(11.4, 600),
            );
        }
    }

    fn on_event(&mut self, ctx: &mut EventCtx, ev: &Event) -> bool {
        let Event::Pointer(p) = ev else {
            return false;
        };
        let b = ctx.bounds();
        match p.kind {
            PointerKind::Move => {
                let h = self.hit(b, p.pos.x, p.pos.y).unwrap_or(usize::MAX);
                if h != self.hover.get() {
                    self.hover.set(h);
                    ctx.mark_dirty();
                }
                false
            }
            PointerKind::Leave => {
                if self.hover.replace(usize::MAX) != usize::MAX {
                    ctx.mark_dirty();
                }
                false
            }
            PointerKind::Down if p.button == MouseButton::Left => {
                if let Some(i) = self.hit(b, p.pos.x, p.pos.y) {
                    match i {
                        0 => (self.on_adjust)(-10, ctx),
                        1 => (self.on_abs)(25, ctx),
                        2 => (self.on_abs)(50, ctx),
                        3 => (self.on_abs)(75, ctx),
                        4 => (self.on_abs)(100, ctx),
                        5 => (self.on_adjust)(10, ctx),
                        _ => {}
                    }
                    true
                } else {
                    false
                }
            }
            _ => false,
        }
    }
}

fn canv_card(canvas: &mut dyn Canvas, bounds: Rect, radius: f32) {
    canvas.draw_shadow(
        bounds.x as f32,
        (bounds.y + 2) as f32,
        bounds.w as f32,
        bounds.h as f32,
        radius,
        8.0,
        Color::rgba(72, 49, 22, 16),
    );
    canvas.fill_round_rect(
        bounds.x as f32,
        bounds.y as f32,
        bounds.w as f32,
        bounds.h as f32,
        radius,
        &Paint::fill(SURFACE),
    );
    canvas.stroke_round_rect(
        bounds.x as f32 + 0.5,
        bounds.y as f32 + 0.5,
        bounds.w as f32 - 1.0,
        bounds.h as f32 - 1.0,
        radius - 0.5,
        1.0,
        &Paint::fill(BORDER),
    );
}

// ---------------------------------------------------------------------------
// 夜间计划卡片
// ---------------------------------------------------------------------------

struct NightCard {
    view: Signal<UiView>,
}

impl Widget for NightCard {
    fn paint(
        &self,
        bounds: Rect,
        _content: Rect,
        _focused: bool,
        _enabled: bool,
        canvas: &mut dyn Canvas,
        _style: &Style,
    ) {
        let v = self.view.get();
        let active = v.night_active;
        let (bg, border) = if active {
            (Color::rgb(255, 251, 242), Color::rgb(240, 200, 134))
        } else {
            (SURFACE, BORDER)
        };
        canvas.draw_shadow(
            bounds.x as f32,
            (bounds.y + 2) as f32,
            bounds.w as f32,
            bounds.h as f32,
            16.0,
            8.0,
            Color::rgba(72, 49, 22, 14),
        );
        canvas.fill_round_rect(
            bounds.x as f32,
            bounds.y as f32,
            bounds.w as f32,
            bounds.h as f32,
            16.0,
            &Paint::fill(bg),
        );
        canvas.stroke_round_rect(
            bounds.x as f32 + 0.5,
            bounds.y as f32 + 0.5,
            bounds.w as f32 - 1.0,
            bounds.h as f32 - 1.0,
            15.5,
            1.0,
            &Paint::fill(border),
        );

        // 月亮徽章
        let ix = bounds.x as f32 + 14.0;
        let iy = bounds.y as f32 + (bounds.h as f32 - 40.0) / 2.0;
        canvas.fill_round_rect(
            ix,
            iy,
            40.0,
            40.0,
            13.0,
            &Paint::gradient(Gradient::linear(
                (0.0, 0.0),
                (1.0, 1.0),
                vec![(0.0, Color::rgb(56, 52, 96)), (1.0, Color::rgb(31, 29, 52))],
            )),
        );
        let mx = ix + 20.0;
        let my = iy + 20.0;
        canvas.fill_circle(mx - 1.5, my, 11.0, &Paint::fill(Color::rgb(255, 223, 150)));
        canvas.fill_circle(mx + 4.0, my - 3.5, 9.6, &Paint::fill(Color::rgb(48, 44, 79)));
        canvas.fill_circle(mx + 11.0, my - 10.5, 1.5, &Paint::fill(Color::rgb(255, 231, 174)));
        canvas.fill_circle(mx + 13.5, my + 2.0, 1.0, &Paint::fill(Color::rgba(255, 231, 174, 190)));

        canvas.draw_text(
            "夜间计划",
            Rect::new(bounds.x + 68, bounds.y + 14, 64, 21),
            Color::rgb(39, 31, 25),
            Align::Start,
            &txt(13.0, 700),
        );
        let pill_x = bounds.x + 68 + 58;
        let pill_y = bounds.y + 16;
        canvas.fill_round_rect(
            pill_x as f32,
            pill_y as f32,
            94.0,
            19.0,
            9.5,
            &Paint::fill(Color::rgb(243, 238, 228)),
        );
        canvas.draw_text(
            "00:00 – 08:00",
            Rect::new(pill_x, pill_y, 94, 19),
            Color::rgb(108, 97, 84),
            Align::Center,
            &num_txt(10.2, 600),
        );

        // 右上状态胶囊
        let sp_w = 66;
        let sp_x = bounds.x + bounds.w - 14 - sp_w;
        let sp_y = bounds.y + 15;
        let (sp_bg, sp_fg, dot_c, sp_text) = if active {
            (Color::rgb(255, 233, 199), Color::rgb(150, 84, 7), Color::rgb(224, 138, 30), "生效中")
        } else {
            (Color::rgb(238, 245, 235), Color::rgb(74, 121, 77), Color::rgb(91, 155, 98), "待命")
        };
        canvas.fill_round_rect(sp_x as f32, sp_y as f32, sp_w as f32, 24.0, 12.0, &Paint::fill(sp_bg));
        canvas.fill_circle(sp_x as f32 + 13.0, sp_y as f32 + 12.0, 3.2, &Paint::fill(dot_c));
        canvas.draw_text(
            sp_text,
            Rect::new(sp_x + 20, sp_y, 40, 24),
            sp_fg,
            Align::Center,
            &txt(10.2, 600),
        );

        let sub = if active {
            "夜间时段生效中 · 屏幕已降至 0%，08:00 自动恢复".to_string()
        } else {
            format!("当前 {} · 进入时段自动熄屏，离开后恢复原亮度", v.clock)
        };
        let ts = txt(10.6, 400);
        let max_w = bounds.w - 68 - 16;
        let fitted = fit_text(canvas, &sub, &ts, max_w);
        canvas.draw_text(
            &fitted,
            Rect::new(bounds.x + 68, bounds.y + 41, max_w, 18),
            Color::rgb(128, 117, 103),
            Align::Start,
            &ts,
        );
    }
}

// ---------------------------------------------------------------------------
// 底部状态栏
// ---------------------------------------------------------------------------

struct StatusBar {
    view: Signal<UiView>,
}

impl Widget for StatusBar {
    fn paint(
        &self,
        bounds: Rect,
        _content: Rect,
        _focused: bool,
        _enabled: bool,
        canvas: &mut dyn Canvas,
        _style: &Style,
    ) {
        let v = self.view.get();
        let dot = match v.tone {
            Tone::Ok => Color::rgb(78, 150, 96),
            Tone::Err => Color::rgb(204, 81, 67),
            Tone::Busy => Color::rgb(228, 154, 48),
            Tone::Info => Color::rgb(122, 138, 154),
        };
        let cy = bounds.y as f32 + bounds.h as f32 / 2.0;
        canvas.fill_circle(bounds.x as f32 + 4.0, cy, 3.4, &Paint::fill(dot));
        canvas.fill_circle(bounds.x as f32 + 4.0, cy, 6.0, &Paint::fill(Color::rgba(dot.r, dot.g, dot.b, 28)));

        let right = "单实例 · 本地控制";
        let ts_r = txt(10.0, 500);
        let rw = canvas.measure_text(right, &ts_r).w.max(0);
        canvas.draw_text(
            right,
            Rect::new(bounds.x + bounds.w - rw - 2, bounds.y, rw + 2, bounds.h),
            Color::rgb(153, 142, 127),
            Align::End,
            &ts_r,
        );
        let max_w = bounds.w - 15 - rw - 18;
        let ts = txt(10.5, 500);
        let fitted = fit_text(canvas, &v.status, &ts, max_w);
        canvas.draw_text(
            &fitted,
            Rect::new(bounds.x + 15, bounds.y, max_w, bounds.h),
            Color::rgb(115, 104, 91),
            Align::Start,
            &ts,
        );
    }
}

// ---------------------------------------------------------------------------
// 托盘 / 应用启动
// ---------------------------------------------------------------------------

fn build_tray(ui: &Rc<UiCtx>) -> Tray {
    let mut items = Vec::new();
    {
        let ui = ui.clone();
        items.push(TrayMenuItem::item("打开控制面板", move |ctx| {
            ctx.open_window(window_request(&ui));
        }));
    }
    items.push(TrayMenuItem::separator());
    for (label, pct) in [
        ("全部屏幕 · 25%", 25u32),
        ("全部屏幕 · 50%", 50),
        ("全部屏幕 · 75%", 75),
        ("全部屏幕 · 100%", 100),
    ] {
        let ui = ui.clone();
        items.push(TrayMenuItem::item(label, move |_ctx| {
            ui.tray_apply(pct);
        }));
    }
    items.push(TrayMenuItem::separator());
    {
        let ui = ui.clone();
        items.push(TrayMenuItem::item("全部屏幕 −10%", move |_ctx| {
            ui.tray_adjust(-10);
        }));
    }
    {
        let ui = ui.clone();
        items.push(TrayMenuItem::item("全部屏幕 +10%", move |_ctx| {
            ui.tray_adjust(10);
        }));
    }
    items.push(TrayMenuItem::separator());
    items.push(TrayMenuItem::item("退出 brightctl", |ctx| ctx.quit()));

    let left_ui = ui.clone();
    let double_ui = ui.clone();
    Tray::new()
        .tooltip("brightctl · 屏幕亮度控制")
        .icon_rgba(32, 32, include_bytes!("../assets/app-icon-32.rgba"))
        .on_left_click(move |ctx| {
            if window_open("main") {
                ctx.close_window("main");
            } else {
                ctx.open_window(window_request(&left_ui));
            }
        })
        .on_double_click(move |ctx| {
            if !window_open("main") {
                ctx.open_window(window_request(&double_ui));
            }
        })
        .menu(items)
}

pub fn run(options: UiOptions) -> i32 {
    let screenshot_mode = options.args.iter().any(|a| a == "--screenshot");
    let demo_env = std::env::var("BRIGHTCTL_UI_DEMO").ok();
    let demo = match demo_env.as_deref() {
        Some("1") => true,
        Some("0") => false,
        _ => screenshot_mode,
    };

    // 界面缩放：建窗前写入覆盖值；运行中的按钮 / 快捷键走 set_active_ui_scale。
    // 截图模式不读用户配置，默认让标题栏读数与 --scale 一致（未给 --scale 即 100%）。
    let zoom_override = if screenshot_mode {
        env_zoom_override().or(Some(arg_zoom_scale(&options.args).unwrap_or(1.0)))
    } else {
        env_zoom_override().or_else(load_zoom_override)
    };
    windui::platform::win32::set_ui_scale_cap(1.25);
    windui::platform::win32::set_ui_scale_override(zoom_override);
    let initial_zoom = zoom_override.unwrap_or_else(windui::platform::win32::auto_ui_scale);

    if !screenshot_mode {
        match claim_instance(APP_ID) {
            InstanceRole::Handoff => return 0,
            InstanceRole::First => {}
        }
    }

    let backend = if demo {
        Backend::Demo
    } else {
        Backend::Real(Engine::start())
    };

    let initial = match &backend {
        Backend::Demo => UiView::demo(sys::clock_text()),
        Backend::Real(engine) => {
            let snap = if options.tray_only {
                engine.snapshot()
            } else {
                engine.wait_ready(Duration::from_millis(3000))
            };
            UiView::from_snapshot(&snap, 0, sys::clock_text())
        }
    };
    let view = signal(initial.clone());
    let hero_pct = signal(initial.pct as f32);
    let mem_tenths = signal(sys::memory_tenths_mb());
    let zoom_pct_sig = signal(zoom_pct(initial_zoom));
    let ui = UiCtx::new(
        backend,
        view,
        hero_pct,
        mem_tenths,
        zoom_pct_sig,
        !screenshot_mode,
        !options.tray_only && !demo,
    );

    let tray = build_tray(&ui);
    let mut app = App::new("brightctl", WIN_W, WIN_H)
        .theme(warm_theme())
        .icon(app_icon())
        .tray(tray)
        .on_interval(Duration::from_millis(200), {
            let ui = ui.clone();
            move |ctx| ui.pump(ctx)
        });
    if screenshot_mode {
        app = app.screenshot_from_args();
    }

    let mut keep_tx = None;
    if !screenshot_mode {
        let wake = ui.clone();
        let tx = app.channel::<()>(move |ctx, _| {
            ctx.open_window(window_request(&wake));
        });
        let tx2 = tx.clone();
        app = app.single_instance(APP_ID, move |_argv| {
            let _ = tx2.send(());
        });
        keep_tx = Some(tx);
    }

    let tray_only = options.tray_only && !screenshot_mode;
    if !tray_only {
        app = app.start_window(window_request(&ui));
    }
    let ok = app.run_resident();
    drop(keep_tx);
    if ok {
        0
    } else {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_target_handles_empty_and_out_of_range() {
        assert_eq!(clamp_target(3, 0), 0);
        assert_eq!(clamp_target(3, 2), 2);
        assert_eq!(clamp_target(0, 2), 0);
    }

    #[test]
    fn view_target_pct_uses_average_for_all_and_exact_for_single() {
        let v = UiView::demo("12:00".to_string());
        assert_eq!(v.monitors.len(), 2);
        assert_eq!(view_target_pct(&v.monitors, 0), 64);
        assert_eq!(view_target_pct(&v.monitors, 1), 72);
        assert_eq!(view_target_pct(&v.monitors, 2), 56);
        assert_eq!(view_target_pct(&[], 0), 0);
    }

    #[test]
    fn target_label_matches_selection() {
        let mut v = UiView::demo("12:00".to_string());
        assert_eq!(v.target_label(), "全部屏幕 · 2 块显示器");
        v.target = 1;
        assert_eq!(v.target_label(), "外接显示器 · DDC/CI");
        v.target = 2;
        assert_eq!(v.target_label(), "笔记本内屏 · 内屏 WMI");
        v.monitors.clear();
        v.target = 0;
        assert_eq!(v.target_label(), "未发现可控显示器");
    }

    #[test]
    fn demo_view_is_self_consistent() {
        let v = UiView::demo("12:00".to_string());
        assert!(v.ready);
        assert_eq!(v.tone, Tone::Ok);
        assert_eq!(v.pct, v.all_pct());
        assert_eq!(v.all_pct(), 64);
    }

    #[test]
    fn zoom_levels_step_between_presets_and_clamp_ends() {
        assert_eq!(zoom_pct(1.25), 125);
        assert_eq!(zoom_pct(1.5), 150);
        assert_eq!(next_zoom_level(125, 1), Some(1.5));
        assert_eq!(next_zoom_level(125, -1), Some(1.1));
        assert_eq!(next_zoom_level(120, 1), Some(1.25));
        assert_eq!(next_zoom_level(120, -1), Some(1.1));
        assert_eq!(next_zoom_level(150, 1), None);
        assert_eq!(next_zoom_level(90, -1), None);
        assert_eq!(next_zoom_level(100, -1), Some(0.9));
        assert_eq!(next_zoom_level(100, 1), Some(1.1));
    }
}