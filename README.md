# brightctl

Windows 屏幕亮度控制：**Rust + windui 0.40** 低内存控制面板，托盘常驻，单实例运行。
外接屏走 DDC/CI，笔记本内屏走 WMI，亮度统一用 0–100%。

![brightctl 控制面板](assets/screenshot-main.png)

> 截图由内置演示模式生成（使用匿名演示设备名），不读取真实硬件，不包含个人路径、真实显示器型号或硬件标识；
> 演示模式不启动真实硬件后端，因此标题栏内存读数（约 1.6 MB）低于正常运行的 7.2–7.8 MB。

## 特性

- **现代控制面板**：500×720 固定小窗（高 DPI 下自动缩放封顶 125%），暖色日光视觉；
  大号亮度读数、弧形日光刻度、自绘滑块、逐屏列表与快捷预设一体。
- **界面缩放**：标题栏自带 `− 125% +` 缩放胶囊，可在 90% / 100% / 110% / 125% / 150%
  之间实时切换；点中间百分比恢复自动（跟随系统 DPI，封顶 125%）。支持
  `Ctrl + =` / `Ctrl + +` 放大、`Ctrl + -` 缩小、`Ctrl + 0` 复位，选择自动保存到
  `%APPDATA%\brightctl\ui_scale.txt`；也可以用环境变量 `BRIGHTCTL_UI_SCALE=150`
  （或 `1.5`）临时覆盖启动缩放。
- **逐屏 / 全部控制**：默认「全部屏幕」，也可点选任意一块屏单独调节；滑块松手或点击预设后
  交给后台线程串行执行，不阻塞界面。
- **托盘常驻**：关闭窗口即销毁界面回到托盘；左键切换面板显示，双击/菜单可唤出面板；
  右键菜单提供 25% / 50% / 75% / 100% 与 ±10% 快捷调节及退出。
- **严格单实例**：无参数启动与 `brightctl tray` 共用 windui 单实例锁（命名互斥量 + 窗口消息转交）。
  重复启动会在约 0.2 秒内把参数转交给首实例并自行退出，首实例负责唤出/激活已有窗口；
  即使首实例当前仅驻留托盘，也会立即打开控制面板。不会出现第二个托盘图标或第二个进程。
- **内存用量显示**：标题栏胶囊每 2 秒刷新一次当前进程私有提交内存
  （`GetProcessMemoryInfo.PagefileUsage`，0.1 MB 精度），不是静态文案。
- **夜间计划**：每天 00:00–08:00 自动熄屏，离开时段后恢复原亮度；界面实时显示当前时钟与
  「待命 / 生效中」状态，时段内手动调节不会再被覆盖。
- **保留 CLI**：`list / get / set / ±N / -m` 等原有查询与设置命令继续可用，适合脚本调用。
- **无终端窗口**：exe 为 Windows GUI 子系统，双击、快捷方式或开机启动 `tray` 不再弹出黑色终端；
  一次性 CLI 命令会自动附着到调用它的终端输出。
- **无运行时依赖**：单个 `brightctl.exe`；图标与 manifest 内嵌进 exe。

## 构建

```powershell
cargo build --release
```

- 产物：`target\release\brightctl.exe`（如设置了 `CARGO_TARGET_DIR`，则位于对应缓存目录的
  `release\brightctl.exe`）。
- `build.rs` 会把 `assets/app.ico` 复制到 ASCII 的 `OUT_DIR` 再调用资源编译器，避开非 ASCII 工程路径；
  依次查找 `RC` 环境变量、Windows Kits 的 `rc.exe` 以及 `PATH` 中的 `llvm-rc.exe` / `rc.exe`。
- manifest 声明 `PerMonitorV2`、`asInvoker`、Common Controls v6 与长路径支持。
- `src/main.rs` 使用 `#![cfg_attr(not(test), windows_subsystem = "windows")]`（测试构建除外），
  PE Subsystem 为 GUI（2），启动不分配控制台窗口；CLI 路径通过 `AttachConsole(ATTACH_PARENT_PROCESS)`
  复用父终端。`list` / `get` 等一次性命令在 PowerShell 管道或 CMD 重定向下同样能拿到输出。
- windui 0.40.0 已 vendored 在 `vendor/windui`（含软件光栅单缓冲、UI 缩放封顶、运行时 UI 缩放
  以及副屏不同 DPI 下首次开窗尺寸修正补丁），构建不需要联网拉取该依赖。
- 图标可由 `python tools/gen_icon.py` 重新生成（需要 Pillow）。

## 运行

| 命令 | 作用 |
|---|---|
| `brightctl` | 打开控制面板；关闭窗口后驻留托盘；单实例 |
| `brightctl tray` | 仅托盘启动、不弹窗，适合开机启动快捷方式；单实例 |
| `brightctl list` / `ls` | 列出显示器（编号 / 范围 / 类型 / 名称），并列出不可控屏及原因 |
| `brightctl get` | 查询各显示器当前亮度 |
| `brightctl 60` | 全部显示器设为 60% |
| `brightctl +10` / `-10` | 全部升 / 降 10%（带符号是增量，纯数字是绝对值） |
| `brightctl set 60 -m 0` | 只控制编号 0（编号用 `list` 查看） |
| `brightctl help` | 帮助 |

- `list / get / set / ±N / help` 是**一次性 CLI**：执行完立即退出，不创建托盘或窗口；
  单实例约束针对常驻 GUI/托盘进程。
- 因为主程序是 GUI 子系统（这样启动才不弹终端），PowerShell 中脚本捕获 CLI 输出时请接管道，
  例如 `brightctl get | Out-File out.txt` 或 `brightctl get | Out-String`；
  `Start-Process -Wait -RedirectStandardOutput` 与 CMD 重定向也可正常使用。
- 退出码：0 成功；1 执行失败（如编号不存在、无可控显示器）；2 参数错误。
- 错误、操作与 panic 写入 `%TEMP%\brightctl.log`。

### 界面截图模式（开发 / 回归）

```powershell
# 默认使用演示数据，跳过单实例锁与真实硬件写操作
brightctl.exe --screenshot shot.png --size 500 720 --scale 1.25

# 支持 windui 交互回放参数
brightctl.exe --screenshot shot.png --size 500 720 --scale 1.25 --click 250 412 --click 212 526
```

- 默认截图模式自动启用 `BRIGHTCTL_UI_DEMO=1`；设 `BRIGHTCTL_UI_DEMO=0` 可让截图读取真实硬件。
- 仓库中的 README 截图即由该模式以演示数据生成，避免泄露真实显示器型号。
- 截图模式只用于视觉回归，不参与正常单实例判定。

### 界面缩放

![150% 缩放效果](assets/screenshot-zoom-150.png)

- 标题栏缩放胶囊：左侧 `−` 缩小一档，右侧 `+` 放大一档，中间当前百分比点击恢复自动；
  档位为 90% / 100% / 110% / 125% / 150%（`ZOOM_LEVELS`，限制在 90%–150%）。
- 快捷键（窗口聚焦时）：`Ctrl + =`（主键盘 `=` / `+` 或小键盘 `+`）放大，
  `Ctrl + -`（主键盘 `-` / `_` 或小键盘 `-`）缩小，`Ctrl + 0` 恢复自动。
- 自动模式按所在显示器的 DPI 缩放并封顶 125%；换挡后窗口按「逻辑尺寸 500×720 × 缩放」
  重排并在当前显示器工作区内居中，跨不同 DPI 显示器也保持同样逻辑尺寸。
- 持久化：固定档位写入 `%APPDATA%\brightctl\ui_scale.txt`（例如 `1.50`），自动模式写入
  `auto`；文件不存在等同自动。启动时 `BRIGHTCTL_UI_SCALE` 环境变量优先于配置文件，
  例如 `BRIGHTCTL_UI_SCALE=1.25 brightctl.exe`；截图模式的 `--scale` 不读写该文件。
- 内存取舍：缩放会按整窗物理像素重新分配 RGBA 帧缓冲（125% 为 625×900，150% 为 750×1080）。
  默认 125% 冷启动约 7.2–7.8 MB；切到 150% 后约 10.8 MB，缩回 125% 后约 9.8 MB
  （Windows 进程堆不会立即把旧缓冲页还给系统）。若长期使用 150%，可把
  `src/ui.rs` 的 `ZOOM_MAX` / `ZOOM_LEVELS` 收紧到 125% 以内以尽量维持全档位低于 10 MB。

## 单实例与内存

- 单实例：启动时先 `claim_instance`，重复进程直接把 argv 转交首实例并退出；
  首实例通过 app 级通道 `open_window` 打开或聚焦 `single("main")` 窗口。
- 内存优化：windui 关闭 GPU/D2D，软件光栅单缓冲；固定 500×720 小窗，125% 缩放封顶；
  关闭窗口即销毁渲染缓冲与字体缓存，仅保留轻量引擎与消息循环。

参考实测（Windows 11 双屏环境：1 块外接 DDC/CI 屏 + 1 块内屏 WMI）：

| 场景 | 私有提交内存（PagefileUsage） | 峰值私有提交 | 备注 |
|---|---:|---:|---|
| 仅托盘常驻（`brightctl tray`） | 2.6–2.7 MB | 2.6–2.7 MB | 无窗口、无渲染缓冲 |
| 控制面板打开、默认 125% 空闲 | 7.2–7.8 MB | 约 9.4 MB | 标题栏读数同步显示 |
| 关闭窗口回到托盘（未缩放） | 约 6.3 MB | 约 9.4 MB | 进程仍驻留托盘与夜间计划 |
| 运行中切到 150% | 约 10.8 MB | 约 13.7 MB | 750×1080 帧缓冲更大，超过 10 MB |
| 150% 缩回 125% 后 | 约 9.8 MB | 约 13.7 MB | 旧帧缓冲的堆页未立即归还 |
| 冷启动固定 150% | 约 9.2 MB | 约 12.3 MB | 直接按 150% 建窗，省去换挡峰值 |

> 标题栏显示的是与交接文档一致的私有提交内存；任务管理器里的「内存（专用工作集）」
> 因包含字体与渲染缓冲会高于该数值。150% 档位是给高分辨率屏的应急放大，默认 125%
> 才是低内存档位；需要全档位严格低于 10 MB 时应收紧最大缩放档。

## 夜间计划（00:00–08:00）

- 进入时段：把所有屏幕降到 0%，并把各屏原亮度保存到
  `%APPDATA%\brightctl\night_saved.txt`（沿用旧版路径，升级后可直接恢复）。
- 时段内：手动调亮度不会再被自动覆盖；界面状态胶囊显示「生效中」。
- 离开时段：按保存的百分比逐屏恢复，成功后删除保存文件。
- 时段内重启：沿用已有保存值，不会把当时的 0 当作原亮度。
- 时段内被关闭、时段外重新启动：启动时若发现保存值仍在，会补恢复一次。
- 时段定义在 `src/engine.rs` 的 `NIGHT_START_HOUR` / `NIGHT_END_HOUR`（本地时间，24 小时制，
  支持跨午夜写法如 22 和 6），修改后重新编译即可。

## 项目结构

```
brightctl/
├─ src/
│  ├─ main.rs      入口、参数分派、CLI
│  ├─ engine.rs    DDC/WMI 枚举与设置、后台工作线程、快照、夜间计划、日志
│  ├─ ui.rs        windui 控制面板、自绘控件、托盘、单实例、内存采样
│  ├─ sys.rs       进程内存、本地时间
│  ├─ ddc.rs       DDC/CI（dxva2 / VCP 0x10）
│  └─ wmi.rs       内屏 WMI（WmiMonitorBrightness / WmiSetBrightness）
├─ assets/         多尺寸图标、托盘 RGBA、README 截图
├─ tools/          图标生成脚本
├─ vendor/windui/  vendored windui 0.40.0
├─ app.manifest     PerMonitorV2 / Common Controls v6 / asInvoker
├─ app.rc           图标 + manifest（备用资源脚本）
├─ build.rs         复制 ico 到 ASCII 目录、rc 编译、manifest 链接
├─ LICENSE          MIT License
└─ README.md
```

## 已知边界

- 外接屏需在 OSD 菜单里开启 DDC/CI；`brightctl list` 会单独列出不可控屏与原因。
- 核显会给内屏模拟读数为 0 的假 DDC 条目，与 WMI 型号相同的条目会自动跳过。
- 台式机无内屏 WMI 且显示器未开 DDC/CI 时不可控。
- 多块内屏时 WMI 按实例路径逐块设置。
- 控制面板当前最多完整展示前 3 块可控屏；更多屏幕时「全部屏幕」仍统一控制所有屏，
  逐屏列表只显示前 3 块（可用 `brightctl list` 查看完整编号）。
- 150% 缩放需要 750×1080 的整窗 RGBA 缓冲，私有提交内存约 10–11 MB，属于缩放功能的
  正常代价；默认 125% 档仍保持在 10 MB 以下。
- 窗口建在高 DPI 副屏时已按封顶后的 125% 物理尺寸 625×900 开窗并居中；
  `vendor/windui` 中修正了「初始 frameless 客户区尚未铺满整窗就触发 WM_DPICHANGED」导致的
  尺寸缩小问题。

## 发布版本

预编译的 `brightctl.exe` 发布在 [GitHub Releases](https://github.com/HCLEMINI/brightctl/releases)。

## 开发说明

- **Harness 框架**：本项目在豆包办公模式（Doubao Work）的 Agent Harness 中开发完成。由单一主 Agent 驱动本地工具调用循环，使用文件读写、PowerShell 命令执行、Cargo 构建与单元测试、界面截图验证等能力；构建和测试均在本地 Windows 环境执行。
- **使用模型**：DeepSeek V4.1 FLASH 1214，用于代码生成、问题分析与文档编写。

## 作者

- HCLEMINI
- 豆包（Doubao）
- DeepSeek

## 许可

本项目使用 MIT License，详见 [LICENSE](LICENSE)。`vendor/windui` 保留其原有 MIT / Apache-2.0 许可。