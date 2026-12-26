//! 外接显示器：经 dxva2 显示器配置接口走 DDC/CI（VCP 0x10 亮度）
//! 高级接口 GetMonitorBrightness 不可用时，用低阶 VCP 0x10 查询兜底

use windows::core::PCWSTR;
use windows::Win32::Devices::Display::{
    DestroyPhysicalMonitors, GetMonitorBrightness, GetNumberOfPhysicalMonitorsFromHMONITOR,
    GetPhysicalMonitorsFromHMONITOR, GetVCPFeatureAndVCPFeatureReply, SetMonitorBrightness,
    SetVCPFeature, MC_VCP_CODE_TYPE, PHYSICAL_MONITOR,
};
use windows::Win32::Foundation::{GetLastError, BOOL, HANDLE, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayDevicesW, EnumDisplayMonitors, GetMonitorInfoW, DISPLAY_DEVICEW, HDC, HMONITOR,
    MONITORINFO, MONITORINFOEXW,
};

const VCP_LUMINANCE: u8 = 0x10;

/// 单台物理显示器的 DDC 能力
#[derive(Clone, Debug)]
pub enum State {
    Capable {
        min: u32,
        max: u32,
        cur: u32,
        /// true = 走低阶 VCP 0x10；false = 走高级亮度接口
        lowlevel: bool,
    },
    Unavailable(String),
}

pub struct Info {
    pub name: String,
    pub state: State,
}

pub struct Snap {
    pub name: String,
    pub min: u32,
    pub max: u32,
    pub cur: u32,
}

unsafe extern "system" fn enum_cb(hmon: HMONITOR, _hdc: HDC, _rect: *mut RECT, lparam: LPARAM) -> BOOL {
    let list = &mut *(lparam.0 as *mut Vec<HMONITOR>);
    list.push(hmon);
    BOOL(1)
}

fn collect_handles() -> Vec<HMONITOR> {
    let mut v: Vec<HMONITOR> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(HDC::default(), None, Some(enum_cb), LPARAM(&mut v as *mut _ as isize));
    }
    v
}

fn destroy_all(arr: &[PHYSICAL_MONITOR]) {
    unsafe {
        if !arr.is_empty() {
            let _ = DestroyPhysicalMonitors(arr);
        }
    }
}

fn utf16z(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

/// 用显示适配器名 + 显示器型号给屏幕起可辨识的名字。
/// dxva2 给的描述常是「Generic PnP Monitor」，多屏时无法区分；
/// 型号从显示器设备 ID（形如 MONITOR\AOC2710\...）里取
fn display_label(hmon: HMONITOR) -> Option<String> {
    unsafe {
        let mut mi: MONITORINFOEXW = std::mem::zeroed();
        mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if !GetMonitorInfoW(hmon, &mut mi.monitorInfo as *mut MONITORINFO).as_bool() {
            return None;
        }
        let dev = utf16z(&mi.szDevice);
        let dev_wide: Vec<u16> = dev.encode_utf16().chain([0]).collect();
        let mut dd: DISPLAY_DEVICEW = std::mem::zeroed();
        dd.cb = std::mem::size_of::<DISPLAY_DEVICEW>() as u32;
        if !EnumDisplayDevicesW(PCWSTR::from_raw(dev_wide.as_ptr()), 0, &mut dd, 0).as_bool() {
            return None;
        }
        let id = utf16z(&dd.DeviceID);
        let model = id.split('\\').nth(1).filter(|s| !s.is_empty());
        let name = model.map(|s| s.to_string()).unwrap_or_else(|| utf16z(&dd.DeviceString));
        Some(format!("{name}（{dev}）"))
    }
}

/// 遍历全部物理显示器（顺序稳定）。op 返回 Some 时提前结束并返回该值
fn walk_monitors<T>(mut op: impl FnMut(HANDLE, &str, State) -> Option<T>) -> Option<T> {
    for hmon in collect_handles() {
        unsafe {
            let mut count = 0u32;
            if GetNumberOfPhysicalMonitorsFromHMONITOR(hmon, &mut count).is_err() || count == 0 {
                continue;
            }
            let mut arr: Vec<PHYSICAL_MONITOR> = vec![std::mem::zeroed(); count as usize];
            if GetPhysicalMonitorsFromHMONITOR(hmon, &mut arr).is_err() {
                continue;
            }
            let label = display_label(hmon).unwrap_or_else(|| "显示器".to_string());
            let mut result = None;
            for pm in &arr {
                let pm = *pm;
                let state = probe(pm.hPhysicalMonitor);
                if let Some(v) = op(pm.hPhysicalMonitor, &label, state) {
                    result = Some(v);
                    break;
                }
            }
            destroy_all(&arr);
            if result.is_some() {
                return result;
            }
        }
    }
    None
}

/// 探测一台显示器的亮度控制能力，失败时带上错误码便于判断原因。
/// ★ dxva2 的显示器配置接口返回的是 BOOL（非零=成功），不是 HRESULT（0=成功），
///   和同库的枚举接口（HRESULT）约定相反，别混
unsafe fn probe(h: HANDLE) -> State {
    let mut min = 0u32;
    let mut cur = 0u32;
    let mut max = 0u32;
    // 范围 0~0 是假能力（如部分核驱模拟项），不算
    let ok_hi = GetMonitorBrightness(h, &mut min, &mut cur, &mut max) != 0;
    if ok_hi && max > min {
        return State::Capable { min, max, cur, lowlevel: false };
    }
    let err_hi = if ok_hi { 0 } else { GetLastError().0 };
    let mut ty = MC_VCP_CODE_TYPE(0);
    let mut vcur = 0u32;
    let mut vmax = 0u32;
    let ok_vcp = GetVCPFeatureAndVCPFeatureReply(h, VCP_LUMINANCE, Some(&mut ty), &mut vcur, Some(&mut vmax)) != 0;
    if ok_vcp {
        let max = if vmax > 0 { vmax } else { 100 };
        return State::Capable { min: 0, max, cur: vcur.min(max), lowlevel: true };
    }
    let err_vcp = GetLastError().0;
    State::Unavailable(format!(
        "DDC/CI 不通（高级接口错误 {err_hi}，VCP 0x10 错误 {err_vcp}）。{}",
        ddc_hint(err_hi, err_vcp)
    ))
}

/// 按错误码给排查提示
fn ddc_hint(err_hi: u32, err_vcp: u32) -> &'static str {
    const ERROR_INVALID_FUNCTION: u32 = 1;
    const ERROR_NOT_SUPPORTED: u32 = 50;
    const ERROR_TIMEOUT: u32 = 1460;
    const ERROR_GEN_FAILURE: u32 = 31;
    const ERROR_ACCESS_DENIED: u32 = 5;
    match (err_hi, err_vcp) {
        (_, ERROR_TIMEOUT) => "显示器无应答：常见于坞站/转接头不透传 DDC、显示器处于锁定亮度的画面模式、或系统开着 HDR",
        (ERROR_INVALID_FUNCTION, _) | (_, ERROR_INVALID_FUNCTION) => {
            "驱动或显示器不支持该调用：检查 OSD 的 DDC/CI 是否真的开启、显示器固件、显卡驱动版本"
        }
        (ERROR_NOT_SUPPORTED, _) | (_, ERROR_NOT_SUPPORTED) => {
            "此输出通道不支持 DDC/CI：核显输出经转接/坞站时常见"
        }
        (ERROR_GEN_FAILURE, _) | (_, ERROR_GEN_FAILURE) => {
            "DDC/CI 通信被拒：显示器可能在游戏模式/HDR 下锁定亮度，退出游戏或关 HDR 后再试"
        }
        (ERROR_ACCESS_DENIED, _) | (_, ERROR_ACCESS_DENIED) => "访问被拒：DDC/CI 被显示器或驱动禁用",
        _ => "检查 OSD 的 DDC/CI 开关、连接方式与显示器画面模式",
    }
}

fn set_one(h: HANDLE, state: &State, pct: u32) -> Result<(), String> {
    match state {
        State::Capable { min, max, lowlevel, .. } => {
            let abs = min + (pct.clamp(0, 100) * (max - min) + 50) / 100;
            unsafe {
                // 同样是 BOOL：非零=成功
                let ok = if *lowlevel {
                    SetVCPFeature(h, VCP_LUMINANCE, abs) != 0
                } else {
                    SetMonitorBrightness(h, abs) != 0
                };
                if ok {
                    Ok(())
                } else {
                    let err = GetLastError().0;
                    Err(format!("DDC/CI 设置失败（错误 {err}）"))
                }
            }
        }
        State::Unavailable(e) => Err(e.clone()),
    }
}

/// 绝对值 → 百分比。DDC 显示器的亮度范围可能不是 0~100，统一折算
pub fn pct_of_raw(min: u32, cur: u32, max: u32) -> u32 {
    let span = max.saturating_sub(min);
    if span == 0 {
        return 0;
    }
    ((cur.saturating_sub(min) * 100 + span / 2) / span).min(100)
}

/// 全部物理显示器及能力（含不可控的，供 list 展示）
pub fn enumerate() -> Vec<Info> {
    let mut out = Vec::new();
    walk_monitors(|_h, name, state| -> Option<()> {
        out.push(Info { name: name.to_string(), state });
        None
    });
    out
}

/// label 是否属于排除清单（同型号已由 WMI 控制的 DDC 模拟条目）
fn excluded(label: &str, exclude: &[String]) -> bool {
    exclude.iter().any(|m| !m.is_empty() && label.starts_with(m.as_str()))
}

/// 可控显示器的快照（编号只数可控且未被排除的）
pub fn snapshot_all(exclude: &[String]) -> Vec<Snap> {
    let mut out = Vec::new();
    walk_monitors(|_h, label, state| -> Option<()> {
        if let State::Capable { min, max, cur, .. } = state {
            if !excluded(label, exclude) {
                out.push(Snap { name: label.to_string(), min, max, cur });
            }
        }
        None
    });
    out
}

/// 把编号为 target（只数可控且未被排除的）的 DDC 显示器设为 pct%，返回实际生效的百分比。
/// 设置必须在遍历回调内部完成：遍历函数返回前会销毁物理显示器句柄
pub fn set_pct(target: usize, pct: u32, exclude: &[String]) -> Result<u32, String> {
    let mut seq = 0usize;
    let applied: Option<Result<(), String>> = walk_monitors(|h, label, state| {
        if !matches!(state, State::Capable { .. }) || excluded(label, exclude) {
            return None;
        }
        if seq != target {
            seq += 1;
            return None;
        }
        Some(set_one(h, &state, pct))
    });
    applied.ok_or_else(|| format!("DDC/CI 目标编号 {target} 不存在"))??;

    // 重新枚举读回实际值（句柄已销毁，按同样编号定位）
    let mut seq2 = 0usize;
    let read = walk_monitors(|_h2, label2, st| {
        if !matches!(st, State::Capable { .. }) || excluded(label2, exclude) {
            return None;
        }
        if seq2 != target {
            seq2 += 1;
            return None;
        }
        match st {
            State::Capable { min, max, cur, .. } => Some((min, cur, max)),
            _ => None,
        }
    });
    Ok(match read {
        Some((min, cur, max)) => pct_of_raw(min, cur, max),
        None => pct.clamp(0, 100),
    })
}
