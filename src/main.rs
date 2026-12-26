#![cfg_attr(not(test), windows_subsystem = "windows")]

mod ddc;
mod engine;
mod sys;
mod ui;
mod wmi;

use engine::{apply_pct, bump, entries, pretty, wmi_excludes, Entry};

const HELP: &str = "\
brightctl —— Windows 屏幕亮度控制（windui 控制面板 + 托盘）

用法:
  brightctl                    打开控制面板（单实例；关闭窗口后驻留托盘）
  brightctl tray               仅托盘启动，不弹出窗口（适合开机启动）
  brightctl list               列出显示器（编号/范围/类型/名称）
  brightctl get                查询当前亮度
  brightctl 60                 全部显示器设为 60%
  brightctl +10  /  -10        全部显示器升/降 10%
  brightctl set 60             同 brightctl 60
  brightctl set 60 -m 0        只控制编号 0（编号用 list 查看）
  brightctl help               本帮助

说明:
  外接显示器走 DDC/CI，笔记本内屏走 WMI；亮度统一用百分比 0-100。
  控制面板仅允许单实例运行：重复启动会唤出已运行的窗口；-m 与 --monitor 等价。
  界面缩放：标题栏 −/百分比/+ 胶囊可调，Ctrl+= 放大、Ctrl+- 缩小、Ctrl+0 恢复自动。
  夜间计划在 00:00–08:00 自动熄屏，离开时段后恢复原亮度。";

fn finish(r: Result<Vec<(usize, u32, &'static str)>, String>) -> i32 {
    match r {
        Ok(list) => {
            for (i, cur, kind) in list {
                println!("[{i}] {kind} → {cur}%");
            }
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

fn print_entries(es: &[Entry], with_range: bool) {
    for e in es {
        if with_range {
            println!(
                "[{}] {:>3}%   范围 {}~{}   {:<7} {}",
                e.idx, e.cur, e.min, e.max, e.kind, e.name
            );
        } else {
            println!("[{}] {:>3}%   {}", e.idx, e.cur, e.name);
        }
    }
}

/// 列出不可控的显示器及原因（让用户看得到第二块屏为什么调不了）。
/// 已由 WMI 控制的内屏不在这里重复出现。
fn print_unavailable() {
    let names = wmi::friendly_names();
    let skip = wmi_excludes(&wmi::panels().unwrap_or_default());
    for info in ddc::enumerate() {
        if let ddc::State::Unavailable(why) = &info.state {
            if skip.iter().any(|m| info.name.starts_with(m.as_str())) {
                continue;
            }
            println!("  不可控  {}  {}", pretty(&info.name, &names), why);
        }
    }
}

fn run_cli(args: &[String]) -> i32 {
    let mut only: Option<usize> = None;
    let mut rest: Vec<&String> = Vec::new();
    let mut iter = args.iter();
    while let Some(a) = iter.next() {
        if a == "-m" || a == "--monitor" {
            match iter.next().and_then(|s| s.parse::<usize>().ok()) {
                Some(i) => only = Some(i),
                None => {
                    eprintln!("-m/--monitor 需要跟显示器编号（用 brightctl list 查看）");
                    return 2;
                }
            }
        } else {
            rest.push(a);
        }
    }

    if rest.is_empty() {
        return match entries() {
            Ok(es) => {
                println!("当前亮度：");
                print_entries(&es, true);
                println!("提示：直接运行 brightctl 打开控制面板；brightctl help 查看全部用法");
                0
            }
            Err(e) => {
                eprintln!("{e}");
                1
            }
        };
    }

    let cmd = rest[0].as_str();
    match cmd {
        "list" | "ls" => {
            let mut code = 0;
            match entries() {
                Ok(es) => print_entries(&es, true),
                Err(e) => {
                    eprintln!("{e}");
                    code = 1;
                }
            }
            print_unavailable();
            code
        }
        "get" => match entries() {
            Ok(es) => {
                print_entries(&es, false);
                0
            }
            Err(e) => {
                eprintln!("{e}");
                1
            }
        },
        "set" => match rest.get(1).and_then(|s| s.parse::<u32>().ok()) {
            Some(v) if v <= 100 => finish(apply_pct(v, only)),
            _ => {
                eprintln!("set 后面要 0-100 的数字，例如 brightctl set 60");
                2
            }
        },
        "help" | "-h" | "--help" => {
            println!("{HELP}");
            0
        }
        s => match s.parse::<i32>().ok() {
            Some(v) if (-100..=100).contains(&v) => {
                // 带 +/- 号的是增量（+5 升 5%），纯数字是绝对值（60 设为 60%）
                let r = if s.starts_with('+') || s.starts_with('-') {
                    bump(v, only)
                } else {
                    apply_pct(v as u32, only)
                };
                finish(r)
            }
            _ => {
                eprintln!("不认识的参数：{s}");
                println!("{HELP}");
                2
            }
        },
    }
}

fn is_gui_invocation(args: &[String]) -> bool {
    if args.is_empty() {
        return true;
    }
    matches!(
        args[0].as_str(),
        "tray" | "--tray" | "--gui" | "--screenshot"
    ) || args.iter().any(|a| {
        matches!(
            a.as_str(),
            "--scale" | "--size" | "--renderer" | "--click" | "--rclick" | "--drag"
                | "--hover" | "--anim-at"
        )
    })
}

/// 给一次性 CLI 命令复用调用方已有的终端，不创建新控制台窗口。
/// exe 是 windows 子系统：双击/开机启动时不会弹终端；从终端调用 `list/get/set`
/// 时附着到父进程控制台并输出，重定向到文件或管道时保持原有句柄不变。
fn prepare_cli_console() {
    use windows::core::w;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, GetFileType, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE,
        FILE_TYPE_UNKNOWN, OPEN_EXISTING,
    };
    use windows::Win32::System::Console::{
        AttachConsole, GetStdHandle, SetConsoleOutputCP, SetStdHandle, ATTACH_PARENT_PROCESS,
        STD_ERROR_HANDLE, STD_HANDLE, STD_OUTPUT_HANDLE,
    };

    unsafe fn usable(nstd: STD_HANDLE) -> Option<HANDLE> {
        GetStdHandle(nstd)
            .ok()
            .filter(|h| !h.is_invalid() && unsafe { GetFileType(*h) } != FILE_TYPE_UNKNOWN)
    }

    unsafe fn bind_console(nstd: STD_HANDLE, path: windows::core::PCWSTR) {
        if let Ok(h) = unsafe {
            CreateFileW(
                path,
                0xC000_0000, // GENERIC_READ | GENERIC_WRITE
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                HANDLE(std::ptr::null_mut()),
            )
        } {
            let _ = unsafe { SetStdHandle(nstd, h) };
        }
    }

    unsafe {
        // 先保存已重定向的 stdout/stderr（管道、文件），避免 AttachConsole 覆盖。
        let out = usable(STD_OUTPUT_HANDLE);
        let err = usable(STD_ERROR_HANDLE);
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        let _ = SetConsoleOutputCP(65001);

        match out {
            Some(h) => {
                let _ = SetStdHandle(STD_OUTPUT_HANDLE, h);
            }
            None => {
                if usable(STD_OUTPUT_HANDLE).is_none() {
                    bind_console(STD_OUTPUT_HANDLE, w!("CONOUT$"));
                }
            }
        }
        match err {
            Some(h) => {
                let _ = SetStdHandle(STD_ERROR_HANDLE, h);
            }
            None => {
                if usable(STD_ERROR_HANDLE).is_none() {
                    bind_console(STD_ERROR_HANDLE, w!("CONOUT$"));
                }
            }
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();

    if is_gui_invocation(&args) {
        std::panic::set_hook(Box::new(|info| engine::log_line(&format!("panic: {info}"))));
        engine::log_line(&format!(
            "启动 brightctl v{}：{:?}",
            env!("CARGO_PKG_VERSION"),
            args
        ));
        let tray_only = matches!(args.first().map(String::as_str), Some("tray") | Some("--tray"));
        let code = ui::run(ui::UiOptions {
            tray_only,
            args: args.clone(),
        });
        std::process::exit(code);
    }

    prepare_cli_console();
    let code = run_cli(&args);
    std::process::exit(code);
}