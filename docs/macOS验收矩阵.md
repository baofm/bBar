# macOS 适配验收矩阵

## 当前源码验证（0.3.7 基线）

主仓库基线为 `c47a464`，开发套件为 `5d51da153f66`。本轮使用 Intel Mac 和 macOS 26.7.3（25G342），最低系统配置仍为 macOS 13.0。没有发布新版本。

- 应用搜索使用访达显示名，保留原名、文件名和包标识供搜索。扫描包括使用 `FNDR` 类型的访达，保留原有应用路径 ID。真实目录专项发现 82 个应用，读到了“活动监视器”的图标。
- 可以输入或粘贴 `~/` 路径和本地 `file:///` 链接。识别出的应用包提供“打开应用”和“在访达中显示”。普通文件、目录和插件文件句柄沿用原有处理。
- 新增 14 个[系统设置入口](系统入口目录.md)，按系统已安装的面板展示。超级面板可将单个文件夹交给终端或已安装的 Visual Studio Code。
- 超级面板和插件可通过辅助功能读取访达原窗口的本地文件夹。插件的 `desktop.browserUrl()` 仅在 Safari、Chrome、Edge、Brave、Firefox 对原窗口提供有效的 HTTP(S) 文档地址时可用。两项 API 均需要 `system:context` 授权，不请求 Apple Events 权限。虚拟目录和不提供地址的窗口可能返回不支持。
- 插件文件拖出使用 AppKit 复制操作，要求 `files:binary`、有效的磁盘文件句柄、可见的前台插件窗口以及按住鼠标左键。在设置中可以查看通知权限。Mac 隐藏 Windows 独有的鼠标唤起、双击 Ctrl 和 WebView2 进程共享配置，保留备份中的偏好。

### 本轮验证结果

| 检查 | 结果 |
| --- | --- |
| `pnpm verify:host` | 9 项检查通过，包含前端类型与 lint、Rust 格式和 Clippy。JavaScript 30 项通过。Rust 228 项通过，5 项默认忽略。报告在 `artifacts/verification/run-1798174056588/report.json` |
| `pnpm verify:macos` | 隔离应用验证了访达路径搜索、插件能力、设置页、Windows 偏好保留、磨砂材质、窗口分离与隐藏恢复、Node 后台。报告在 `artifacts/macos-validation/ui-1798173931921/data/report.json` |
| `cargo check --locked --manifest-path src-tauri/Cargo.toml --target aarch64-apple-darwin` | 交叉编译检查通过，未在 Apple Silicon 上执行 |
| `pnpm desktop:build:macos --debug --unsigned` | Intel 本地应用和 DMG 已生成。随包 CLI、架构、临时签名与 DMG 完整性检查通过。构建记录在 `artifacts/release-macos-x64/build.json`，未公证、未生成更新签名 |

隔离应用的辅助功能权限未开启，通知权限尚未决定。检查没有主动申请权限或模拟鼠标拖放。仍需验证授权后的访达和浏览器上下文、真实拖放、逐项打开系统设置、Windows 回归、macOS 13 与 Apple Silicon 实机以及签名升级流程。

## 早期验证记录（0.2.3）

以下为 2026-12-03 的历史证据，来自 `analysis/macos-support` 和开发套件 `feat/macos-support`（`f53c05f`）。

当前机器为 Intel x86_64、macOS 26.7.3（25G342），Rust 1.99.1、Node 26.14.0。最低系统配置为 macOS 13.0，尚未在 macOS 13 实机验收。功能存在、插件权限、系统授权是独立条件，能力列表不表示系统已经授权。

### 早期本地验证证据

| 检查 | 结果与证据 |
| --- | --- |
| Intel Rust 单元/集成测试 | 196 通过、0 失败、5 个显式忽略项；`artifacts/macos-validation/test-vibrancy.log` |
| 前端类型与生产构建 | `pnpm build` 通过；UI 验收构建也重新生成了宿主及内置设置页 |
| 输入、快捷键、更新签名和发布校验 JS | 31 通过；`artifacts/macos-validation/javascript-vibrancy.log` |
| Apple Silicon 交叉编译 | `cargo check --locked --manifest-path src-tauri/Cargo.toml --target aarch64-apple-darwin` 通过；`artifacts/macos-validation/check-arm64-vibrancy.log`；未执行 ARM 程序 |
| 真实 WKWebView 与宿主后台 | `artifacts/macos-validation/ui-1796280230637/data/report.json`：宿主 IPC、设置页初始化、插件能力、分离/隐藏/恢复时 JS 与未保存文字保持、Node 握手/存储/取消/停止均通过 |
| Mac 材质与设置交互 | 上述 UI 报告同时验证材质位于 WebView 下方且只有一层、重复初始化/缩放/圆角、设置宿主透明、通透度预览/保存/重置、明暗主题和 Windows 偏好保留；桌面模糊观感待人工检查 |
| macOS 原生服务 | 独立 Keychain 条目读写覆盖删除、命名剪贴板变化、79 个真实应用扫描与图标提取通过；详见实施记录 03/05 |
| 原生插件开发套件 | Rust 18 项、JS 62 项、完整 verify 60 项通过，包括实际 Intel Mach-O 模板编译和后台协议；`bbar-plugin-dev/artifacts/verification/run-1796272154327/report.json` |
| 本地 app / DMG | Intel Debug、ad-hoc 签名包构建及 codesign/hdiutil 校验通过；通过 `artifacts/release-macos-x64/build.json` 核对产物提交/哈希。正式交付前从最终提交重新构建；UI 自动验收使用独立的 bBar Acceptance.app |
| Windows 保护检查 | 原 Win32 通知/上下文、默认 Tauri 配置、Windows 构建脚本和原发布工作流与基线 `8426dc31aa19` 一致；公共测试保留 Windows 键位、PE、更新资产等断言。尚未执行本分支的 Windows 原生编译和桌面回归 |

5 个默认忽略项中的 macOS 服务专项曾单独执行，不能把默认测试中的忽略状态表述为所有系统行为已测。代码审查与 Mac 测试也不能替代 Windows 回归。

## 当前功能范围

| 功能 | 当前实现与验收状态 |
| --- | --- |
| 应用发现、图标、文件/应用打开、Finder 定位 | 已验证真实应用目录、图标和访达包识别。实际点击打开及定位待验收。应用列表按目录扫描，未枚举整个 LaunchServices 注册库 |
| 主窗口、设置、Web 插件、分离窗口 | 隔离 app 验收通过；菜单栏/Dock/全屏/Spaces、输入法与焦点专项待人工验收 |
| 磨砂背景、通透度、圆角 | Mac 原生 NSVisualEffectView，独立通透度设置；原生层级、缩放、圆角及设置操作已自动验证。自己的窗口截图不足以确认桌面背景模糊，实际视觉效果与系统降低透明度切换待人工验收；Windows 继续使用原亚克力实现 |
| 快捷键、自启动 | Tauri 公共后端；新配置分离键为 Command+D，已有配置保留；全局注册冲突、登录启动/关闭和应用搬迁待实机验收 |
| 剪贴板、Keychain | 后端与独立系统服务验证通过；Finder 文件列表、真实图片粘贴、升级后的 Keychain 签名身份访问待专项验收 |
| Node / 原生后台 | Intel Node 宿主流程和原生 Mach-O 模板流程通过；同架构安装校验、取消、进程组清理已覆盖；后台不得自行 setsid/daemonize；ARM 原生执行待验收 |
| 截图、贴图、取色 | 后端实现；未授权拒绝路径及坐标转换测试通过。真实采集、Retina/多屏/旋转/权限撤销待验收；区域须位于单个屏幕，歧义坐标返回错误 |
| 前台窗口、选中文字、窗口控制、输入/粘贴 | Accessibility/CoreGraphics 后端；当前隔离 app 无辅助功能权限，只验证拒绝路径。AXSelectedText 缺失时可手动复制；窗口边界/移动使用 macOS 逻辑点，鼠标与屏幕接口沿用显示器物理坐标 |
| 系统通知 | UserNotifications 后端，支持动作与会话回收；实际 app 的授权状态读取通过（当前未决定）。允许/拒绝/撤销、展示、动作、迟到提交回收待系统授权后验收 |
| 图片处理、FFmpeg 转换 | 公共后端与 Mac 无扩展名程序配置已接通；本机没有 FFmpeg，真实转码未验收 |
| 应用内更新 | 目标映射、签名约束及 Mac 安装后重启已实现；Debug 禁用更新；正式签名、公证和连续两版本更新待验证 |
| 屏幕录制、全局鼠标手势、双击 Ctrl | 暂不提供 Mac 后端，不声明对应能力，入口隐藏/禁用或明确返回 UNSUPPORTED。录屏仍需独立采集后端及成功采集验收 |
| 访达目录、浏览器 URL | 已接入辅助功能，测试覆盖地址解析与拒绝无效输入。获得授权后对各应用、标签页及虚拟目录的实际读取待验收 |
| 文件拖出、目录动作 | 已接入原生拖出和目录动作。向访达拖出、取消拖出、终端与编辑器实际打开待人工验收 |
| 系统设置、系统动作 | 已接入本机设置面板搜索，具体页面跳转待人工验收。未提供 Windows 锁屏、关机等系统动作 |
| CDP 浏览器自动化、原生 HWND 对话框所有者 | Mac 不支持；原生插件可使用 SDK 文件对话框。Windows 专用业务插件仍需各自适配 |

## 可重复的检查入口

先初始化子模块、安装依赖，使用仓库规定的 Node/pnpm/Rust。在 Mac 上顺序运行：

```sh
pnpm verify:host
pnpm verify:macos
cargo check --locked --manifest-path src-tauri/Cargo.toml --target aarch64-apple-darwin
pnpm desktop:build:macos --debug --unsigned
```

交叉检查前通过 `rustup target add aarch64-apple-darwin` 安装目标。不要同时运行前端构建与 Cargo 编译：内置设置页被嵌入二进制，Vite 清理旧哈希文件时会使并行的编译失败。

`verify:macos` 构建 `bBar Acceptance.app`（identifier 为 `dev.bbar.review.macos.acceptance`），与手工验收包分开；使用临时数据目录，禁用自启动，测试后退出。不主动申请系统权限或发送输入事件；窗口外观检查仅捕获验收进程自己的窗口。报告、图像及构建日志保存在 `artifacts/macos-validation/ui-*/`。这不涵盖所有视觉和人工交互项目。

主仓库已移除 GitHub Actions 跨平台检查工作流。Windows x64、Intel Mac、Apple Silicon Mac 的构建与测试需在对应机器上手动执行本地命令，并保存安装包和验收报告；推送代码不会自动执行这些检查。

## 磨砂背景手工检查

1. 完全退出旧测试应用，打开重新构建的 `src-tauri/target/debug/bundle/macos/bBar.app`。在彩色壁纸或有图片的窗口上移动主窗口，观察背景颜色渗透、细节模糊和四角裁剪。
2. 打开通用设置，分别选择浅色和深色，拖动“背景通透度”：数值越高，底色越淡。保存后重开应用应保留数值；恢复默认后深色为 82%、浅色为 88%。这调节的是底色，不是系统模糊半径，100% 也不是完全透明玻璃。
3. 分离设置窗口并缩放，检查材质覆盖完整、四角没有实色矩形、“打开系统设置”和“刷新”按钮文字完整；第三方插件自带实色背景时不要求透出材质。
4. 在系统设置 → 辅助功能 → 显示中切换“降低透明度”，确认可读性正常；关闭该选项后再比较磨砂效果。测试结束恢复个人偏好。
5. Windows 实机回归原亚克力透明度、主题切换和分离窗口；跨平台恢复配置时，两端透明度应各用自己的保存值。

## 正式发行前仍需执行

1. 在 Windows x64、Intel 和 Apple Silicon 上从同一提交运行检查，保存报告；Windows 继续执行原有隔离桌面验收和 NSIS 安装/升级，Mac 13 与当前系统分别验证。
2. 在安装后的 app 上由测试人员授予、拒绝和撤销屏幕/辅助功能/通知权限。验证选中文字、粘贴仅进入指定窗口、窗口切换/关闭时取消、通知动作及会话清理、截图和取色内容。记录成功截图和系统授权状态。
3. 检查 Command/Option 键、中文输入法、复制粘贴、快捷键冲突、明暗菜单栏、Dock Reopen、退出、登录启动、休眠唤醒、多屏 Retina、负坐标、Spaces/全屏和插件对话框。
4. 使用 Developer ID、公证凭据及原有 updater 私钥生成三平台制品，验证 Gatekeeper、安装位置、首次启动、两版本升级、更新后重启、数据与 Keychain 保留。步骤见 [macos-build.md](macos-build.md)。
5. 按实际通过范围编写中文 `docs/releases/<version>.md`，运行三平台产物聚合校验。未完成上述门槛前不标记发行验收完成；不发布只含 Mac 资产的更高稳定版本。
