//! 笔记本内屏：经 WMI（ROOT\WMI 命名空间）读写亮度
//! 查询类：WmiMonitorBrightness（CurrentBrightness 即百分比）
//! 设置方法：WmiMonitorBrightnessMethods.WmiSetBrightness(Timeout, Brightness)

use windows::core::{BSTR, VARIANT};
use windows::Win32::Security::PSECURITY_DESCRIPTOR;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoInitializeSecurity, CLSCTX_INPROC_SERVER,
    COINIT_MULTITHREADED, EOAC_NONE, RPC_C_AUTHN_LEVEL_DEFAULT, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Wmi::{
    IWbemClassObject, IWbemLocator, IWbemServices, WBEM_FLAG_FORWARD_ONLY, WBEM_GENERIC_FLAG_TYPE, WbemLocator,
};

// VARIANT 的类型标记（VARENUM），本地定义以免引入额外 feature
const VT_I2: u16 = 2;
const VT_I4: u16 = 3;
const VT_BSTR: u16 = 8;
const VT_UI1: u16 = 17;
const VT_UI2: u16 = 18;
const VT_UI4: u16 = 19;

pub struct Panel {
    pub instance: String,
    pub cur: u32,
}

struct PanelOpt {
    instance: String,
    cur: Option<u32>,
}

fn com_init() {
    unsafe {
        // 已初始化为其他 COM 模式时直接沿用
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            let _ = CoInitializeSecurity(
                PSECURITY_DESCRIPTOR(std::ptr::null_mut()),
                -1, // 用默认认证服务
                None,
                None,
                RPC_C_AUTHN_LEVEL_DEFAULT,
                RPC_C_IMP_LEVEL_IMPERSONATE,
                None,
                EOAC_NONE,
                None,
            );
        });
    }
}

fn connect() -> Result<IWbemServices, String> {
    com_init();
    unsafe {
        let locator: IWbemLocator =
            CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| format!("WMI COM 初始化失败：{e}"))?;
        locator
            .ConnectServer(
                &BSTR::from("ROOT\\WMI"),
                &BSTR::new(),
                &BSTR::new(),
                &BSTR::new(),
                0,
                &BSTR::new(),
                None,
            )
            .map_err(|e| format!("连接 WMI 命名空间 ROOT\\WMI 失败：{e}"))
    }
}

/// 直接按 VARIANT 原始内存读数值。
/// 不用 windows-core 的 TryFrom 转换：那些函数住在 propsys.dll，
/// 系统 propsys 的加载绑定有问题，绕开它。
unsafe fn variant_u32_opt(v: &VARIANT) -> Option<u32> {
    let inner = &v.as_raw().Anonymous.Anonymous;
    Some(match inner.vt {
        VT_I4 => inner.Anonymous.lVal as u32,
        VT_UI1 => inner.Anonymous.bVal as u32,
        VT_I2 => inner.Anonymous.iVal as u32,
        VT_UI2 => inner.Anonymous.uiVal as u32,
        VT_UI4 => inner.Anonymous.ulVal,
        _ => return None,
    })
}

/// 读 VARIANT 里的 BSTR（只读不接管所有权）
unsafe fn variant_bstr(v: &VARIANT) -> String {
    let inner = &v.as_raw().Anonymous.Anonymous;
    if inner.vt != VT_BSTR {
        return String::new();
    }
    let p = inner.Anonymous.bstrVal;
    if p.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    while *p.add(len) != 0 {
        len += 1;
    }
    String::from_utf16_lossy(std::slice::from_raw_parts(p, len))
}

fn read_u32_prop(obj: &IWbemClassObject, name: &str) -> Result<Option<u32>, String> {
    unsafe {
        let mut v = VARIANT::new();
        obj.Get(&BSTR::from(name), 0, &mut v, None, None)
            .map_err(|e| format!("读属性 {name} 失败：{e}"))?;
        Ok(variant_u32_opt(&v))
    }
}

fn read_str_prop(obj: &IWbemClassObject, name: &str) -> Result<String, String> {
    unsafe {
        let mut v = VARIANT::new();
        obj.Get(&BSTR::from(name), 0, &mut v, None, None)
            .map_err(|e| format!("读属性 {name} 失败：{e}"))?;
        Ok(variant_bstr(&v))
    }
}

/// 读 uint16 数组属性（如 WmiMonitorID.UserFriendlyName）
unsafe fn read_u16_array_prop(obj: &IWbemClassObject, name: &str) -> Result<Vec<u16>, String> {
    use windows::Win32::System::Ole::{SafeArrayGetElement, SafeArrayGetLBound, SafeArrayGetUBound};
    let mut v = VARIANT::new();
    obj.Get(&BSTR::from(name), 0, &mut v, None, None)
        .map_err(|e| format!("读属性 {name} 失败：{e}"))?;
    let inner = &v.as_raw().Anonymous.Anonymous;
    const VT_ARRAY: u16 = 0x2000;
    if inner.vt & VT_ARRAY == 0 {
        return Ok(vec![]);
    }
    let psa = inner.Anonymous.parray;
    if psa.is_null() {
        return Ok(vec![]);
    }
    let lb = SafeArrayGetLBound(psa.cast(), 1).unwrap_or(0);
    let ub = SafeArrayGetUBound(psa.cast(), 1).unwrap_or(-1);
    let mut out = Vec::new();
    for i in lb..=ub {
        let mut val: u16 = 0;
        if SafeArrayGetElement(psa.cast(), &i, &mut val as *mut u16 as *mut _).is_ok() {
            out.push(val);
        }
    }
    Ok(out)
}

/// WmiMonitorID：面板型号代码 → 厂商标注名（例如面板代码 → 可读的显示器名称）
pub fn friendly_names() -> Vec<(String, String)> {
    let Ok(svcs) = connect() else {
        return vec![];
    };
    unsafe {
        let Ok(enumr) = svcs.ExecQuery(
            &BSTR::from("WQL"),
            &BSTR::from("SELECT * FROM WmiMonitorID"),
            WBEM_GENERIC_FLAG_TYPE(WBEM_FLAG_FORWARD_ONLY.0),
            None,
        ) else {
            return vec![];
        };
        let mut out = Vec::new();
        loop {
            let mut objs: [Option<IWbemClassObject>; 1] = [None];
            let mut returned = 0u32;
            if enumr.Next(3000, &mut objs, &mut returned).is_err() || returned == 0 {
                break;
            }
            let Some(obj) = objs[0].take() else {
                break;
            };
            let instance = read_str_prop(&obj, "InstanceName").unwrap_or_default();
            let model = instance.split('\\').nth(1).unwrap_or("").to_string();
            let friendly: String = read_u16_array_prop(&obj, "UserFriendlyName")
                .unwrap_or_default()
                .into_iter()
                .filter(|&c| c != 0)
                .map(|c| char::from_u32(c as u32).unwrap_or('?'))
                .collect();
            if !model.is_empty() && !friendly.trim().is_empty() {
                out.push((model, friendly.trim().to_string()));
            }
        }
        out
    }
}

/// 内屏面板列表（顺序在两次调用之间保持稳定）
pub fn panels() -> Result<Vec<Panel>, String> {
    let svcs = connect()?;
    panels_with(&svcs)
}

fn panels_with(svcs: &IWbemServices) -> Result<Vec<Panel>, String> {
    // CurrentBrightness 偶发为空（VT_NULL）：空值一律不当 0 用，
    // 重试几轮，仍空则报错，避免拿 0 当真值去做增量计算
    for _ in 0..10 {
        let once = query_panels_once(svcs)?;
        if once.iter().all(|p| p.cur.is_some()) {
            return Ok(once
                .into_iter()
                .map(|p| Panel { instance: p.instance, cur: p.cur.unwrap() })
                .collect());
        }
        std::thread::sleep(std::time::Duration::from_millis(60));
    }
    Err("内屏亮度读数暂未就绪（CurrentBrightness 为空），稍后再试".into())
}

fn query_panels_once(svcs: &IWbemServices) -> Result<Vec<PanelOpt>, String> {
    unsafe {
        // 用同步查询，属性值取全后再返回
        let enumr = svcs
            .ExecQuery(
                &BSTR::from("WQL"),
                &BSTR::from("SELECT * FROM WmiMonitorBrightness"),
                WBEM_GENERIC_FLAG_TYPE(WBEM_FLAG_FORWARD_ONLY.0),
                None,
            )
            .map_err(|e| format!("查询 WmiMonitorBrightness 失败：{e}"))?;

        let mut out = Vec::new();
        loop {
            let mut objs: [Option<IWbemClassObject>; 1] = [None];
            let mut returned = 0u32;
            enumr
                .Next(3000, &mut objs, &mut returned)
                .ok()
                .map_err(|e| format!("枚举亮度实例失败：{e}"))?;
            if returned == 0 {
                break;
            }
            let obj = objs[0].take().ok_or_else(|| "枚举返回了空对象".to_string())?;
            let cur = read_u32_prop(&obj, "CurrentBrightness")?;
            let instance = read_str_prop(&obj, "InstanceName").unwrap_or_else(|_| "内屏".into());
            out.push(PanelOpt { instance, cur });
        }
        Ok(out)
    }
}

/// 把第 target 块内屏设为 pct%。
/// WmiSetBrightness 必须按实例路径调用（见函数内注释），target 用于选中对应实例。
pub fn set_pct(target: usize, pct: u32) -> Result<u32, String> {
    let pct = pct.clamp(0, 100);
    let svcs = connect()?;
    let existing = panels_with(&svcs)?;
    if target >= existing.len() {
        return Err(format!("内屏 WMI 目标编号 {target} 不存在"));
    }
    let instance = existing[target].instance.clone();
    unsafe {
        let mut cls_obj: Option<IWbemClassObject> = None;
        svcs
            .GetObject(
                &BSTR::from("WmiMonitorBrightnessMethods"),
                WBEM_GENERIC_FLAG_TYPE(0),
                None,
                Some(&mut cls_obj),
                None,
            )
            .map_err(|e| format!("取 WmiMonitorBrightnessMethods 失败：{e}"))?;
        let cls = cls_obj.ok_or_else(|| "GetObject 没返回类对象".to_string())?;

        let mut in_def: Option<IWbemClassObject> = None;
        let mut out_def: Option<IWbemClassObject> = None;
        cls.GetMethod(
            &BSTR::from("WmiSetBrightness"),
            0,
            &mut in_def,
            &mut out_def,
        )
        .map_err(|e| format!("取 WmiSetBrightness 定义失败：{e}"))?;
        let def = in_def
            .as_ref()
            .ok_or_else(|| "拿不到 WmiSetBrightness 输入参数定义".to_string())?;
        let inst = def
            .SpawnInstance(0)
            .map_err(|e| format!("SpawnInstance 失败：{e}"))?;

        inst.Put(&BSTR::from("Timeout"), 0, &VARIANT::from(0i32), 0)
            .map_err(|e| format!("写 Timeout 参数失败：{e}"))?;
        inst.Put(&BSTR::from("Brightness"), 0, &VARIANT::from(pct as u8), 0)
            .map_err(|e| format!("写 Brightness 参数失败：{e}"))?;

        // 必须按实例路径调用：WmiMonitorBrightnessMethods 带 InstanceName 键，
        // 类路径与 "=@" 单例路径分别报 WBEM_E_INVALID_METHOD_PARAMETERS /
        // WBEM_E_INVALID_OBJECT_PATH。键值里的反斜杠要转义成双反斜杠
        let obj_path = format!(
            "WmiMonitorBrightnessMethods.InstanceName=\"{}\"",
            instance.replace('\\', "\\\\")
        );
        svcs.ExecMethod(
            &BSTR::from(obj_path.as_str()),
            &BSTR::from("WmiSetBrightness"),
            WBEM_GENERIC_FLAG_TYPE(0),
            None,
            &inst,
            None,
            None,
        )
        .map_err(|e| format!("执行 WmiSetBrightness 失败：{e}"))?;
    }
    Ok(pct)
}
