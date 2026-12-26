use std::mem::{size_of, zeroed};
use windows_sys::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// 当前进程的私有提交内存（MB，保留一位小数）。与交接文档状态栏口径一致。
pub fn private_commit_mb() -> f64 {
    unsafe {
        let mut pmc: PROCESS_MEMORY_COUNTERS = zeroed();
        pmc.cb = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        if GetProcessMemoryInfo(GetCurrentProcess(), &mut pmc, pmc.cb) == 0 {
            return 0.0;
        }
        pmc.PagefileUsage as f64 / (1024.0 * 1024.0)
    }
}

/// 以 0.1 MB 为单位的私有提交内存，供界面零浮点比较与刷新。
pub fn memory_tenths_mb() -> u32 {
    (private_commit_mb() * 10.0).round().max(0.0) as u32
}

/// 本地时间：(中文星期, 小时, 分钟)。
pub fn local_now() -> (&'static str, u32, u32) {
    let st: windows_sys::Win32::Foundation::SYSTEMTIME = unsafe {
        let mut st = zeroed();
        windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut st);
        st
    };
    let week = match st.wDayOfWeek {
        0 => "周日",
        1 => "周一",
        2 => "周二",
        3 => "周三",
        4 => "周四",
        5 => "周五",
        _ => "周六",
    };
    (week, st.wHour as u32, st.wMinute as u32)
}

pub fn clock_text() -> String {
    let (_, h, m) = local_now();
    format!("{h:02}:{m:02}")
}