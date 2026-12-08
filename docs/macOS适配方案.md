# macOS 适配分析与实施方案

分析日期：2026-12-03。宿主版本：0.2.3；基线提交：`8426dc31aa19`；开发套件子模块：`f65abd9215f1`。

已从 `master` 创建并切换到本地分支 `analysis/macos-support`。本文保留实施前的代码分析与设计基线；随后已按用户确认开展实现，当前进度与验证证据见 [macOS实施记录](macOS实施记录.md)，实际可用范围见 [macOS验收矩阵](macOS验收矩阵.md)。下文“当前代码”“本次验证”均指最初分析时的基线，不代表分支最新状态。

## 1. 结论与推荐范围

可以沿用现有 Tauri 2 + Rust + Vue 3 架构支持 macOS，主要工作是补齐平台实现、插件协议和发行链路。当前代码不能视为已经具备 macOS 支持：既有明确的编译阻断，也有可编译但不可用的非 Windows 占位实现。

建议继续维护同一套宿主与前端，以编译期平台分派隔离系统调用。Windows 后端保持现有行为；macOS 后端逐模块新增，公共接口的改动必须同时通过 Windows 回归。

推荐首个预览版覆盖：应用搜索和启动、文件/URL 打开、全局快捷键、菜单栏入口、设置、纯 Web 插件、基础剪贴板、插件窗口、数据存储与备份。随后补齐 Node/原生插件、系统权限与桌面增强能力，再完成签名、公证和应用内更新。

建议目标同时包含 Apple Silicon 与 Intel，分别构建 `aarch64-apple-darwin`、`x86_64-apple-darwin`。首轮以 macOS 13+ 为待验证的产品基线；最终最低版本需由锁定依赖、屏幕采集 API 可用性和实机结果决定。依赖较新系统的 API 必须有版本判断或替代实现。首版先分架构出包，Universal 包后续再评估。

## 2. 已核实的代码现状

以下文件链接指向当前实现；“可复用”表示具备代码基础，不表示已经通过 macOS 实机验证。

| 范围 | 代码依据与当前行为 | 适配判断 |
| --- | --- | --- |
| 基础架构 | [Cargo.toml](../src-tauri/Cargo.toml)、[package.json](../package.json)：Tauri 2、Vue 3、Rust，SQLite、HTTP、调度与大部分插件服务独立于 Win32 | 保留技术栈与业务层 |
| 编译阻断：通知 | [notifications.rs](../src-tauri/src/notifications.rs)：顶层无条件导入 `windows`，保存 Toast 类型；[lib.rs](../src-tauri/src/lib.rs) 无条件加载模块 | `windows` 依赖仅在 Windows 启用，必须拆分模块后端 |
| 编译阻断：桌面上下文 | [desktop_context.rs](../src-tauri/src/desktop_context.rs)：COM、HWND、UI Automation、语言、提示音和 URL 打开均直接调用 Win32 | 保留公共入口，将系统调用按平台拆分 |
| 编译阻断：拖出文件 | [desktop_services.rs](../src-tauri/src/desktop_services.rs) 的 `drag_files` 无条件调用 `drag::start_drag`，但 `drag` 仅列在 Windows 依赖中 | 验证该依赖的 macOS 后端并按目标启用，或提供独立实现；不能只修改 Windows 依赖声明就认定完成 |
| 应用发现与打开 | [apps.rs](../src-tauri/src/apps.rs)：只遍历文件及 `lnk/exe/url`；非 Windows 扫描根为空，`open`、`reveal_file` 返回不支持，图标返回空 | 必须实现 `.app` 目录识别、名称/图标提取和 LaunchServices 启动 |
| 应用缓存与监听 | [apps/monitor.rs](../src-tauri/src/apps/monitor.rs)、[apps/icon_cache.rs](../src-tauri/src/apps/icon_cache.rs) | 复用缓存与事件合并；新增 Mac 扫描根、目录监听与 bundle 图标失效规则 |
| 窗口与插件会话 | [windows.rs](../src-tauri/src/windows.rs)、[windows/sessions.rs](../src-tauri/src/windows/sessions.rs)：大量代码使用 Tauri 公共接口；非 Windows 已有失焦处理 | `windows/` 并非全是 Windows 专属代码，不宜整体替换或一次性重命名 |
| WebView 分离 | [vendor 补丁说明](../vendor/README.bbar.md)、[WKWebView](../vendor/wry/src/wkwebview/mod.rs) 的 `reparent`：macOS 已有将现有 WebView 加到目标窗口的实现 | 能作为验证起点；必须验证状态保持、焦点、输入法和失败恢复 |
| 浏览器自动化 | [windows/browser.rs](../src-tauri/src/windows/browser.rs)：依赖 WebView2 CDP；非 Windows `cdp` 明确返回 `UNSUPPORTED` | WKWebView 无同等 CDP 通道；首版不能宣称此能力可用 |
| 剪贴板 | [plugin_input.rs](../src-tauri/src/plugin_input.rs) 使用 arboard 读取文件列表；[clipboard_image.rs](../src-tauri/src/clipboard_image.rs) 已有非 Windows 图像读取 | 文本、文件、图片基础读取可复用并实测，不必全盘重写 |
| 剪贴板时效 | [launcher_clipboard.rs](../src-tauri/src/launcher_clipboard.rs)：非 Windows 监听是空操作，序号为 `None` | 自动粘贴的时效和去重语义尚未实现；不能把基础读取可用等同于自动粘贴可用 |
| 截图、取色、模拟输入 | [desktop_services.rs](../src-tauri/src/desktop_services.rs)、[screen_selection.rs](../src-tauri/src/screen_selection.rs)：GDI/SendInput；非 Windows 返回不支持 | 新增采集、坐标转换、输入模拟和系统权限管理 |
| 前台应用、选区与手势 | [system_context.rs](../src-tauri/src/system_context.rs)、[super_panel/input.rs](../src-tauri/src/super_panel/input.rs)、[super_panel/mouse.rs](../src-tauri/src/super_panel/mouse.rs)、[wake.rs](../src-tauri/src/wake.rs) | Mac 前台上下文为空；鼠标钩子仅在 Windows 编译，双击 Ctrl 在非 Windows 返回错误；需独立实现 |
| 系统入口和动作 | [system_settings.rs](../src-tauri/src/system_settings.rs) 非 Windows 返回空目录；[host_tools.rs](../src-tauri/src/host_tools.rs) 仍列出截图、锁屏等，但系统动作不可用 | 新建 Mac 目录与动作实现，按能力过滤命令 |
| 凭据 | [credentials.rs](../src-tauri/src/credentials.rs)：Windows Credential Manager；其他平台返回不支持 | 新增 Keychain，覆盖插件凭据与宿主 GitHub 更新令牌 |
| 原生/Node 插件 | [native.rs](../src-tauri/src/native.rs) 在选择 Node runtime 前就拒绝非 Windows x64；[node_runtime.rs](../src-tauri/src/node_runtime.rs) 固定要求 `win32/x64`，查找 `node.exe` | Node 插件也不能直接运行；需宿主与开发套件协同修改 |
| 插件协议和打包 | [protocol/package.rs](../bbar-plugin-dev/protocol/src/package.rs)：只接受 `windows-x86_64`；原生程序要求 `.exe` 并校验 PE x64；[schema](../bbar-plugin-dev/sdk/bbar.schema.json) 同样限制 | 不能仅在宿主跳过平台检查；协议、schema、SDK 类型、CLI、模板和测试必须一起演进 |
| 媒体 | [media.rs](../src-tauri/src/media.rs)：FFmpeg 路径必须以 `.exe` 结尾，录屏参数使用 `gdigrab` | 图像处理可复用；程序检测与采集源必须按平台适配 |
| 能力声明 | [commands.rs](../src-tauri/src/commands.rs) 的 `host.capabilities`：平台字符串动态生成，`features` 却固定声明全部功能 | 应由真实后端生成能力集合，避免向 Mac 插件虚报支持 |
| 前端 | [shortcutKeys.ts](../src/shortcutKeys.ts) 已识别 Meta/Super；[subInputKeys.ts](../src/subInputKeys.ts) 直接排除 Meta；[src/types.ts](../src/types.ts) 的原生插件平台类型固定 | 增加平台元数据、Command 显示与行为；检查更新、Node、FFmpeg、进程排除等 Windows 专用文案及输入规则 |
| 构建与发行 | [tauri.conf.json](../src-tauri/tauri.conf.json) 仅 NSIS；[build-release.mjs](../scripts/build-release.mjs)、[publish-release.mjs](../scripts/publish-release.mjs) 拒绝非 Windows x64；CLI 复制路径固定 `.exe` | 新增独立 Mac 配置和构建入口，保留现有 Windows 默认链路 |
| 应用更新 | [updater.rs](../src-tauri/src/updater.rs)、[release-publishing.mjs](../scripts/lib/release-publishing.mjs)：固定 Windows 安装包名、目标和签名元数据检查 | 同时扩展资产选择、目标映射、签名校验和安装流程 |
| 自动化验证 | [webview-test.mjs](../scripts/lib/webview-test.mjs) 使用 `DevToolsActivePort` 和 CDP；大量 `.ps1` 脚本驱动 Windows；[build-test-host.mjs](../scripts/build-test-host.mjs) 复制 `.exe` | 公共单元测试可复用；桌面测试须新增 Mac 驱动 |

另外，[rust-toolchain.toml](../rust-toolchain.toml) 声明安装 Windows MSVC target，但这不等于强制 Cargo 构建 Windows。应区分“安装哪些 target”与“当前构建 target”；上述具体源码与脚本限制才是已经核实的阻断。

## 3. 保持 Windows 行为的实现边界

### 3.1 平台隔离方式

建议增设 `src-tauri/src/platform/`，只承接操作系统相关能力。使用 `#[cfg(windows)]` 与 `#[cfg(target_os = "macos")]` 选择实现；公共业务仍调用现有入口或稳定的薄封装。

```text
Vue / 插件 SDK
       │
Tauri commands、搜索、存储、插件会话与权限检查
       │
platform：应用、桌面、通知、凭据、输入、采集、进程
       ├─ windows：复用现有 Win32 实现
       └─ macos：AppKit / LaunchServices / Keychain / 系统采集与辅助功能 API
```

首次拆分采用小提交：例如先让 `notifications.rs` 保留对外类型/方法，再把 Windows 实现原样迁移至后端，随后新增 Mac 实现。无需先设计庞大 trait 体系，也不把通用窗口会话重写一遍。

macOS 原生依赖放入目标限定的 Cargo dependencies。尽量保持当前 Tauri、wry 和 Windows 依赖版本；确需升级时单独提交并回归。`vendor/` 同时包含公共运行时修改，不能误认为全部修改只影响 Windows。

### 3.2 必须保留的兼容性

| Windows 既有约定 | 保护方式 |
| --- | --- |
| 开始菜单/UWP 应用识别、应用 ID、置顶与最近使用 | 保留 Windows 扫描和 ID 生成算法；Mac 新增独立规则 |
| 配置、SQLite、插件数据、备份 | 采用增量且有默认值的字段，不做无关数据迁移；现有 Windows 数据夹和应用标识保持兼容 |
| 快捷键与输入法 | Windows 默认键位、Ctrl 行为保持；Mac 新建用户配置时选择自己的默认值，不重写已有用户快捷键 |
| 插件协议与 SDK | 旧 Windows manifest、PE 检查、权限和错误契约仍然成立；新增平台有明确最低宿主版本 |
| 原生进程管理 | 保留 Windows Job Object、挂起启动与 HWND 对话框归属；Mac 使用独立后端 |
| 插件页面分离 | 保留现有 WebView、会话和状态，不通过重新导航冒充成功迁移 |
| 窗口外观和身份 | Windows 亚克力、任务栏分组、图标与焦点处理保留；Mac 独立设计菜单栏和 Dock 行为 |
| 发布与升级 | Windows NSIS、资产命名、`windows-x86_64` 更新目标及既有签名校验继续有效 |

“不影响 Windows”需要以持续回归保障，无法只靠添加条件编译作保证。本次只有文档改动，因此没有引入运行时行为变化。

### 3.3 能力声明与系统授权

增加宿主平台描述，供设置页、内置命令和 SDK 共用。分别表示“后端已实现”“用户已授予插件权限”“macOS 系统已授权”，不能用一个布尔值混合这三件事。

`host.capabilities.features` 只列真实实现的功能。系统尚未授权时返回可识别的权限状态；用户触发对应动作后再引导授权。后端未实现时返回 `UNSUPPORTED`，前端隐藏或明确禁用对应入口，不使用空成功响应。

## 4. macOS 各模块的适配设计

### 4.1 应用、文件、路径和系统目录

扫描 `/Applications`、`/System/Applications`、`~/Applications` 等应用目录，并通过 LaunchServices 补充可启动应用。`.app` 是 bundle 目录：读取 `Info.plist` 与本地化名称，使用 NSWorkspace 获取图标，识别后停止深入其内部，避免将 helper 当成独立应用。

启动应用、文件、URL 和 Finder 定位分别封装，优先使用 NSWorkspace/LaunchServices；如使用系统 `open`，通过独立参数传递，禁止拼接 shell 命令。Mac 不展示 Windows 的“以管理员身份运行”动作。

Mac 应用 ID 需兼顾 bundle identifier、实际路径和多个安装副本，规则一旦确定保持稳定。当前 `apps.rs`、`host_catalog.rs` 对路径转小写再散列的方式不能直接移植到大小写敏感的 APFS 卷。Windows ID 规则保持不变，跨系统恢复备份时重新建立应用索引并提示失效路径。

保留现有 Tauri `app_data_dir()`；Mac 预期使用用户的 `Library/Application Support` 路径并以实测为准。支持空格、中文、Unicode 组合字符以及大小写敏感卷；扩展 `~` 输入可单独实现，不与 Windows 路径修复混在一起。系统设置入口另建 `macos-system.json`，按系统版本验证后收录，避免把 `ms-settings:` 简单改名。

### 4.2 窗口、快捷键、菜单栏与自启动

主窗口复用 Tauri；重点验证后台唤起、失焦隐藏、跨屏定位、Retina 缩放、Spaces/全屏、弹窗父级及中文输入法。先用可靠的实色背景，再单独验证原生材质；核对当前 Tauri 版本透明窗口所需的 macOS 配置/feature，限定在 Mac 构建中启用。

macOS 菜单栏使用适合明暗主题的模板图标；设计显示、设置、退出菜单与 Dock 重开行为。主面板关闭后继续驻留、应用退出、独立插件窗关闭应分别处理。独立插件窗口在 Dock 中不应承诺复刻 Windows 每窗任务栏图标。

优先复用 `tauri-plugin-global-shortcut` 和 `tauri-plugin-autostart`，实测目标 macOS 上的注册、冲突、后台启动、关闭和应用搬迁。开机启动要指向安装后的应用，不能留下开发目录入口。

键位建议：新建 Mac 配置使用 `Option + Shift + Space` 唤起，插件分离采用 `Command + D`；最终以系统冲突测试为准。统一格式化 `⌘/⌥/⇧/⌃`，保留内部可解析键名，并检查 Option 组合产生字符时的 `event.key` 差异。`Cmd+C/V/A`、选区与输入法行为需要专门覆盖，不能全局替换所有 `Ctrl`。SDK 子输入转发键名也应同步扩展。

双击修饰键、全局鼠标手势由 Mac 专用实现承担。根据实际使用的 CGEvent tap/辅助功能 API 检查输入监控和辅助功能授权；基础快捷键与普通搜索不应等待这些可选权限。

### 4.3 Web 插件、WKWebView 与浏览器能力

复用 SDK 消息桥、权限校验、插件资源协议和会话层。验证 `bbar-plugin://` 下资源、CSP、IPC、开发服务器/HMR、文件对话框、拖放与下载；当前 capabilities 已列出自定义协议，不应误判为必须推翻权限设计。

WebView 分离先做最小验证：填写未保存文本、维护 JS 计数器和长请求，然后分离/回挂，确认页面未重载、状态未丢失，测试失败回滚与关闭竞争。底层 WKWebView `reparent` 已存在，但这不能代替宿主组合行为验证。

`browser.automation`、`browser.keyboard`、`browser.upload`、`browser.download` 等需逐项检查是否经过 CDP。首版对依赖 CDP 的能力不予声明。后续若需要完整对齐，单独评估 WKWebView 原生接口与受控 JS 桥；若只能覆盖部分行为，拆分能力粒度。引入外部 Chromium 是额外产品与体积决策，不属于默认移植方案。

### 4.4 插件协议、Node 与原生进程

先扩展现有单平台 manifest，保持 `native.executable`、`native.platform` 和旧 Windows 值的含义。建议增加 `macos-aarch64`、`macos-x86_64`，按平台分别出插件包；需要单包多平台时，再设计带明确版本门槛的目标映射，避免一次修改全部协议。

不同系统使用不同标识，必须通过显式映射转换：

| 层级 | Windows x64 | Mac Apple Silicon | Mac Intel |
| --- | --- | --- | --- |
| 宿主/插件平台 | `windows-x86_64` | `macos-aarch64` | `macos-x86_64` |
| Rust target | `x86_64-pc-windows-msvc` | `aarch64-apple-darwin` | `x86_64-apple-darwin` |
| Node 探测值 | `win32` / `x64` | `darwin` / `arm64` | `darwin` / `x64` |
| Tauri updater target | `windows-x86_64` | `darwin-aarch64` | `darwin-x86_64` |

Windows 继续检查 PE x64；Mac 检查 Mach-O 及实际架构，若支持 fat binary 则校验包含所需切片。不能用“去掉 `.exe` 校验”替代格式校验。包解压目前未恢复可执行权限，CLI 打包也未显式保留它们；需对已验证的原生入口设定受控的执行位，继续拒绝路径穿越与符号链接包，不从 ZIP 恢复任意危险权限。

Node 查找保留 Windows 原规则；Mac 支持用户选定路径、进程 PATH、`/opt/homebrew/bin/node`、`/usr/local/bin/node` 及常见版本管理器位置。Finder 启动通常不继承交互 shell 的完整 PATH，必须实测。探测仍保持超时、版本范围和环境清理，不执行用户 shell 初始化文件来找程序。首版默认同架构运行，Rosetta 另行验证；含原生 addon 的 Node 插件不能因入口是 JS 就视为通用。

Mac 原生进程需处理取消、超时、退出、崩溃和进程组清理；进程组不能被视为与 Windows Job Object 完全等价，尤其要测试子进程脱离进程组的情形。协议里的 HWND/dialog-owner 能力必须平台化，不能把 NSWindow 指针当成 HWND 传递。

开发套件是独立 Git 子模块：改动应先在子模块独立分支实现并提交，通过协议/SDK/CLI 检查后更新宿主 gitlink。保留旧 Windows 包兼容用例。业务插件仓库未包含在本项目中；Everything 等 Windows 专用插件需要自己的 Mac 搜索后端，不能随宿主支持 Mac 自动获得支持。

### 4.5 剪贴板、截图、超级面板和系统权限

基础剪贴板先复用 arboard；针对文本、Finder 文件列表、图片逐项验证。新增 NSPasteboard `changeCount` 观测，记录本进程观测到的变化时间，保持自动粘贴时效及重复内容处理契约，不在启动时把旧剪贴板误认为刚复制。

截图/取色优先评估 ScreenCaptureKit，按最低系统版本选择可用 API；共用现有区域选择 UI，但采集底层独立实现。处理屏幕录制授权、拒绝/撤销后的状态恢复、多显示器不同 scale、负坐标、屏幕旋转和色彩空间。实时取色复用采集帧或限定采样频率，避免每次鼠标移动都重新初始化采集。

前台应用、选择文本、窗口焦点和移动采用 NSWorkspace 与 Accessibility API。Finder 目录或浏览器 URL 的获取可按应用能力实现；需要 Apple Events 时请求对应自动化权限，不应默认假设所有程序都能提供上下文。无法可靠读取选区时允许用户显式复制后触发，不自动污染原剪贴板。

通知可评估 Tauri 通知插件或 UserNotifications：当前 API 支持 action 和会话清理，选择方案时必须核对这些语义，不能只实现“弹出文本”就宣称通知接口完全兼容。Keychain 保留宿主/插件/键的命名空间，并验证签名身份变化和升级后的访问。

FFmpeg 检测改为按平台验证程序及 `-version` 输出。Mac 屏幕录制采用系统采集或经验证的 AVFoundation 输入，不能沿用 `gdigrab`。锁屏、显示桌面、关机/重启单独核实公开可用机制与权限；未通过验收前从 Mac 命令目录移除。

## 5. 构建、签名、更新与发行

新增 `src-tauri/tauri.macos.conf.json` 以及独立的 `build-release-macos.mjs`。使用 Tauri 平台配置覆盖或构建时显式传入配置；检查合并后的完整配置，特别是窗口数组，确保 Windows 的 NSIS 配置没有被共享默认值替换。

Mac 输出 `.app` 和 `.dmg`，CLI 使用无 `.exe` 后缀的程序，明确位于应用 bundle 的资源/辅助程序目录。通用 CLI 构建逻辑读取目标与 profile，保留 Windows 既有资源路径和“仅一份 CLI”的检查。测试宿主也改为按平台选择文件名和隔离 identifier。

首轮可以用本地未公证包验证功能，正式对外分发需验证 Developer ID 签名、Hardened Runtime、所需 entitlements、公证与 stapling；嵌套 CLI/helper 同样需要纳入签名。TCC 权限和下载插件原生程序的启动，应在经过下载、安装的签名包上验证，不能用关闭 Gatekeeper 或清除所有隔离标记代替适配。建议先走 GitHub 分发；App Store 沙盒属于另外的适配范围。

应用更新继续使用现有 Tauri updater 与公钥体系，新增架构目标选择。Mac 更新资产按锁定 updater 版本生成 `.app.tar.gz` 及 `.sig`，`.dmg` 用于手动安装；签名完成后的最终更新归档再做更新签名。Apple 应用签名和 updater 的包签名承担不同作用，两者都要验证。

同步扩展 `updater.rs`、签名元数据与发布校验脚本，明确绑定版本、目标、文件名和内容，保留 Windows 原有严格检查。实现 Keychain 后才能完整支持当前私有 GitHub 仓库的令牌保存；验证 Mac 的安装替换、旧进程退出、重启、失败提示和用户数据保留。

现有更新逻辑先选最新版本再找 Windows 资产，现有工作流也会直接创建 Release。因此不能让 Mac 和 Windows 作业各自抢建同一 Release，或先发布缺 Windows 资产的更高正式版本。推荐两平台构建上传临时制品，单一汇总作业校验所有资产后统一发布；构建失败保持草稿，Mac 更新清单使用不同资产名或统一包含多个目标，防止覆盖 Windows 清单。

所有正式版和预览版继续遵守 [AGENTS.md](../AGENTS.md)：发布前核对实际提交，中文说明保存到 `docs/releases/<版本号>.md`，通过 `--notes` 或默认说明路径发布。说明写清各平台实际功能、最低系统要求、升级注意事项和未验证范围。

## 6. 推荐实施顺序与验收出口

| 阶段 | 主要交付 | 验收出口 |
| --- | --- | --- |
| P0：编译与结构验证 | 建 Windows 基线；隔离通知、上下文、拖放编译阻断；平台依赖/能力描述；Mac 配置；WKWebView 分离最小验证 | Mac 原生目标 `cargo check` 和基础构建通过；Windows 构建/测试不退化；设置页可打开，未实现能力准确禁用 |
| P1：可日用基础版 | `.app` 搜索与启动、图标/缓存、文件/URL、快捷键、菜单栏、自启动、基本剪贴板、纯 Web 插件、窗口与备份；本地 `.app/.dmg` | 两架构实机基本流程通过；安装后从 Finder 启动可用，插件未保存状态不因分离丢失 |
| P2：插件运行与凭据 | 子模块协议/schema/SDK/CLI/模板；Node/Mach-O 后台；执行权限和进程清理；Keychain；基础通知 | 旧 Windows 包与新版 Mac 包各自正常；错误平台有明确提示；Node 不依赖终端环境；更新令牌可安全保存 |
| P3：系统增强 | 截图、取色、TCC 状态、前台/选区、超级面板、手势、模拟输入、系统动作、录屏 | 逐能力验收，覆盖拒绝/撤销权限、多屏/Retina/Spaces、输入法；CDP 浏览器自动化单列后续专项 |
| P4：发行与升级闭环 | 双平台 CI、Mac 签名/公证、分架构更新资产、统一 Release 汇总、中文发行说明 | 全新安装和旧版升级通过；Windows 继续收到正确安装包；错误架构/签名包被拒绝；恢复与重启行为正确 |

P0/P1 优先完成可运行结果；P2–P4 可按模块准备，但依赖关系仍须满足。正式宣称“支持 macOS”应附明确功能矩阵；完整对齐 Windows 的桌面增强和浏览器自动化另有工作量，不宜在未完成 P0 验证前承诺固定工期。

## 7. 回归策略

公共检查：前端类型、构建、Rust 单元测试、协议/schema 校验、插件安装/权限/存储/备份、发布与签名元数据。新增测试聚焦真实平台差异：平台映射、Mach-O 架构、执行位、路径大小写、能力集合、快捷键和更新资产选择。

Windows 保留现有 `pnpm verify:host`、`pnpm verify:windows` 及相关专项。每次触及公共代码，在 Windows 11 x64 验证启动/应用发现、快捷键/中文输入、剪贴板/拖放、截图/超级面板、WebView 分离回挂、任务栏图标、Node/原生进程、NSIS 安装和签名更新。保留插件状态与失败回滚的既有验收标准。

Mac 增加 Intel 与 Apple Silicon 的构建和实机验证。CI 运行器需明确核对实际架构，交叉编译通过不等于该架构执行通过。最低支持系统与当前系统各有测试记录；签名发行包须覆盖首次启动、授权拒绝/撤销、休眠唤醒、双屏缩放、全屏切换和更新后重启。

现有 CDP/PowerShell 桌面测试不能直接用在 WKWebView。公共断言可提取复用；Mac UI 自动化优先评估 XCUITest/辅助功能驱动，对难以稳定自动化的交互保留有步骤和证据的人工验收。需要内部探针时沿用隔离验收宿主机制，不把测试控制入口带入正式版。

## 8. 本次验证范围

- 已核对宿主、开发套件协议/SDK/CLI、vendor 补丁、前端、构建、更新及 CI 代码；子模块已按宿主锁定提交初始化，未修改 gitlink。
- `node scripts/check-plugin-dev.mjs` 通过。
- `node --test tests/sub-input-keys.test.mjs tests/release-publishing.test.mjs`：23 项通过、0 失败。发布测试使用本地 fixture/mock，未访问或创建 GitHub Release。
- 当前终端报告 Darwin x86_64，具备 Xcode Command Line Tools；前端依赖未安装，PATH 中未找到 pnpm。本次未运行前端完整构建、Rust 编译、macOS GUI、签名/公证或 Windows 实机回归。环境探测触发了 rustup 按仓库配置自动安装工具链，这不构成项目编译验证。
- 编译阻断结论来自条件编译与依赖引用的静态核对，未宣称得到完整的 macOS 编译错误清单；新增后端后仍需逐项解决实际编译及运行差异。

本次仓库内容变更仅为本方案文档；本地分支未推送，未创建提交或发行版。
