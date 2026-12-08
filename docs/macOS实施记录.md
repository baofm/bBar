# macOS 适配执行记录

分支：`analysis/macos-support`。基线：`8426dc31aa19`。详细设计见 [macOS适配方案](macOS适配方案.md)。

每项独立实现、验证后提交；验证未通过时不标记完成。Windows 实机、Apple Silicon 实机及签名公证结果单独记录，不以当前 Intel Mac 上的单元测试替代。

| 项目 | 状态 | 验证要求 |
| --- | --- | --- |
| 01 执行计划与基线 | 完成 | 子模块引用、现有输入/发布测试、文档链接 |
| 02 平台隔离与 macOS 编译 | 完成 | Mac cargo check、Rust 单元测试、前端构建；Windows 实现差异审查 |
| 03 应用发现、图标与文件启动 | 完成（桌面交互待最终验收） | bundle 扫描/稳定 ID/路径测试、真实应用目录检查 |
| 04 平台能力与桌面界面 | 完成（交互专项待验收） | 能力集合、快捷键测试、设置页类型/构建、基础启动 |
| 05 凭据与剪贴板 | 完成 | 命名空间/错误处理、剪贴板变化时效、平台实现检查 |
| 06 开发套件跨平台协议 | 完成 | 旧 Windows 插件兼容、Mach-O/执行位/错误架构测试、SDK/CLI 验证；子模块独立提交 |
| 07 Node 与原生后台 | 完成（Node 宿主已验收；原生宿主端到端待验收） | 路径检测、平台兼容、后台协议、取消和进程清理 |
| 08 macOS 构建与更新制品 | 完成（正式签名/升级待验收） | 本地应用包、配置隔离、更新资产与签名校验测试 |
| 09 桌面增强能力 | 进行中 | 已完成生命周期/窗口状态/Node 宿主验收及辅助功能实现；通知、截图、窗口控制的授权成功路径待验收 |
| 10 双平台发行验收 | 检查流程就绪，发行验收待执行 | Windows/Intel/Apple Silicon、签名公证、安装升级；通过后才发布 |

## 01 执行计划与基线

- 原工作区仅包含上一轮新增的方案文档；继续使用已创建的本地分支。
- `node scripts/check-plugin-dev.mjs` 通过，子模块为 `f65abd9215f1`。
- `node --test tests/sub-input-keys.test.mjs tests/release-publishing.test.mjs`：23 项通过（上一轮已执行，本项未改动实现）。
- 方案内 44 个文件引用均存在。
- 尚未运行 Windows 桌面回归；没有发布或推送。

## 02 平台隔离与 macOS 编译

- 使用条件模块加载保留原 Windows 通知/上下文实现，为未实现的平台提供明确的 UNSUPPORTED 返回；Windows 文件拖出保留原逻辑。
- 插件能力列表按后端过滤，Windows 原有 61 项能力及顺序保持一致；Mac 暂不声明未实现的能力。
- 新增 Mac 专用 app/dmg 配置，最低系统暂定 13.0；Windows 默认 NSIS 配置不变。锁定 Tauri 2.12.5 已直接支持透明窗口，无需额外启用旧 private-api 开关。
- 实测发现 FSEvents 将 `/var` 报为 `/private/var`，导致开发目录事件不匹配；仅在 macOS 解析最近存在的祖先路径，兼容目录删除后恢复且保留大小写语义。修复后原有两个恢复测试通过，并增加删除/路径别名回归测试。
- 验证：Mac `cargo check --locked` 通过；`cargo test --locked --lib` 181 通过、0 失败、1 个原有忽略项；前端 `pnpm build` 通过；输入/发布/签名 JavaScript 测试 27 通过。日志在 `artifacts/macos-validation/`。
- 另核对 Windows 原生模块、依赖/锁文件和默认 Tauri 配置与基线字节一致。尚未执行 Windows 编译/实机回归；本项只完成编译基础，Mac 通知和上下文等将在后续项实现。

## 03 应用发现、图标与文件启动

- 新增 macOS bundle 扫描：系统/用户应用目录、Info.plist 名称、独立路径 ID、重复目录去重、排除 bundle 内 helper 和宿主自身。路径 ID 保留大小写，不修改 Windows 应用 ID。
- 使用 NSWorkspace 打开应用/文件、Finder 定位和读取原生图标；图标缩略为 64px PNG。应用目录内资源变化会触发刷新。
- macOS `.app` 目录提供定位菜单，管理员启动仅在 Windows 展示；自定义启动路径在非 Windows 保留大小写。
- Mac 链接打开、系统语言及提示音使用原生 API，链接继续限制协议和禁止嵌入凭据。
- 验证：Rust 全量 184 通过、0 失败、2 个显式忽略项；随后单独执行真实应用目录检查，通过：发现 79 个应用，成功读取 Activity Monitor 图标。新增依赖仅在 macOS 启用，锁文件没有升级既有依赖版本。
- 尚未由 UI 点击验证应用/文件打开与 Finder 定位；列入最终桌面交互验收。未做 LaunchServices 全量注册数据库补充或本地化 InfoPlist.strings 解析。

## 04 平台能力与桌面界面

- Snapshot 添加平台/架构及实际能力；设置页使用宿主数据显示平台、Node 路径、凭据文案和原生插件目标。
- Mac 新配置默认 Command+D 分离；已保存配置不被覆盖。Command/Option 键位按物理字母识别，设置界面显示 Mac 修饰键符号。
- 隐藏 Mac 不支持的双击 Ctrl，禁用鼠标唤起、主动选区和应用内更新；内置系统动作不在 Mac 搜索结果中展示。超级面板新配置使用剪贴板输入。
- 验证：前端完整构建通过；快捷键/输入测试 8 通过；Rust 全量 185 通过、0 失败、2 个忽略项。旧测试对 Ctrl+D 的固定假设改为平台默认值，Windows 断言仍检查 Control+D。
- 构建隔离 identifier 的桌面 Debug 程序成功；独立数据目录启动 8 秒无崩溃，数据库成功建立、日志无错误。这里只确认进程和初始化，未宣称完成页面视觉、快捷键唤起、菜单栏或 WebView 分离交互验收。

## 05 凭据与剪贴板

- macOS 凭据使用 Keychain generic password，保留宿主/插件命名空间、权限校验、2560 字节限制及不存在时返回 null 的约定；Windows Credential Manager 实现不变。
- 使用 NSPasteboard 变化计数观察复制时间；首次启动不将旧内容标记为新复制，重复观察不延长有效期，捕获前再次检查以消除轮询间隔影响。只观察计数，按需读取内容。
- 验证：Rust 全量 187 通过、0 失败、4 个忽略项；另显式运行两个系统服务测试，独立 Keychain 条目的创建、Unicode 读写、覆盖、删除通过，独立命名剪贴板变化计数通过。测试凭据已清理，没有写入通用剪贴板。
- 系统服务实测直接运行已编译测试程序；首次 cargo 包装命令在依赖重编译阶段超时，未进入测试。日志为 `artifacts/macos-validation/native-services.log`。

## 06 开发套件跨平台协议

- 子模块创建本地 `feat/macos-support` 分支并提交 `f53c05f`；主仓库固定该提交，没有推送远端。
- 增加 macOS Intel/Apple Silicon 单目标 manifest、Mach-O 架构/类型/头部及 load command 边界验证，保留 Windows PE x64 校验和旧 manifest 默认值。Node 包也声明目标平台。
- 暂存安装仅为经过校验的 Mach-O 入口恢复 0700 权限，不恢复 ZIP 中任意执行位或特殊权限；原有路径、符号链接及大小限制不变。
- SDK 类型/Schema 支持新目标，模拟 SDK 可配置平台和能力；CLI 按当前系统生成后台模板，新增 `node build.mjs`，Windows `build.ps1` 保留。
- 验证：开发套件 Rust 18 项、JavaScript 62 项通过；完整 verify 流程 60 项检查全部通过，包括真实 Intel Mach-O 编译、stdio 协议、所有七类模板的类型/构建/打包/安装及示例检查。修正 macOS 临时目录别名的测试断言。报告位于子模块 `artifacts/verification/run-1796272154327/report.json`（提交前执行，报告记录基线 HEAD）。
- 宿主全量 Rust 回归结果另记于本次提交前的 `artifacts/macos-validation/test-plugin-protocol.log`；Apple Silicon 二进制执行和 Windows 实机仍待验收。

## 07 Node 与原生后台

- Node 检测匹配宿主的 darwin/x64 或 darwin/arm64，支持 PATH、Homebrew 常用目录和显式路径，选择窗口允许无扩展名的 node；Windows 注册表/安装目录检测保留。
- 插件状态及启动前检查目标平台/架构，跨平台包不会错误启动；Mac 后台继续使用现有 stdio 握手、事件、任务及取消逻辑。Mac 不声明或伪造 HWND 对话框所有者，dialog 请求明确返回不支持，可改用 SDK 文件对话框。
- Mac 使用独立进程组；结束前保留组长 PID，避免组长退出后的 PID 复用问题，然后清理组内子进程并回收组长。Windows 原 Job Object、挂起创建及恢复逻辑保留。后台不得自行 daemonize/setsid 脱离宿主管理。
- 验证：Rust 全量 188 通过、0 失败、5 个忽略项；真实子进程组测试覆盖组长先退出而子进程仍持有 stdout 的清理。显式运行本机 Node 探测/架构测试通过。真实 native 模板 stdio 握手/任务/取消已在第 06 项验证；宿主页面调用、重启及会话关闭的端到端验收仍待最终专项。

## 08 macOS 构建与更新制品

- 独立 macOS app/dmg 构建脚本，随包 CLI 去除 exe 后缀，核对 Intel/ARM 架构、bundle ID/版本、代码签名与 DMG 完整性。保留原 Windows 构建/发布入口及 NSIS 配置。
- updater 新增 darwin-x86_64/darwin-aarch64，使用架构区分的 app.tar.gz；Mac 安装成功后清理后台并主动重启。开发程序禁用更新，正式程序须从 app bundle 运行，版本/文件名/公钥签名校验保持。
- 签名脚本保留 Windows 默认参数并支持 Mac 归档；正式 Mac 构建要求 Developer ID、公证和 updater 密钥。新增只读三平台聚合校验，拒绝缺失资产、错误签名/架构/提交、Debug、脏树或未公证记录。发行前还需三平台安装升级实测；没有发布任何版本。
- 验证：Rust 189 项、发布/签名 JavaScript 23 项通过。真实 Intel Debug app（约 130 MiB）和 dmg（约 31 MiB）构建成功，CLI 可执行、两二进制均为 x86_64、codesign 和 hdiutil verify 通过。app 使用独立 identifier/数据目录启动 6 秒，数据库初始化正常、日志无错误。
- 最后补齐 Mac 更新成功后重启及显式 CLI ad-hoc 签名后，再次 Rust 全量通过，并重建/验证 app 包。DMG 已验证打包流程，尚未执行正式证书、公证、安装或两版本更新替换；Apple Silicon 未实机运行。构建记录位于 `artifacts/release-macos-x64/build.json`（本地 Debug/dirty 验收记录）。操作说明见 [macos-build.md](macos-build.md)。

## 09a 桌面生命周期、通知与屏幕采集基础

- Mac 添加原生应用/编辑菜单、退出处理、Dock Reopen 及单色模板菜单栏图标。Windows 原事件/图标路径保留；菜单点击及 Dock/Spaces 仍需人工交互检查。
- 增加仅 Debug + acceptance-tests + 独立 identifier 可启用的验收程序，不新增生产 IPC。真实 WKWebView 完成宿主 IPC、设置页初始化、插件能力查询、分离后隐藏/恢复；JS 状态及未保存输入均保留。现有产品不提供重新附着接口，未宣称测试重新附着。
- 同一宿主实际启动 Node 后台，完成握手、数据读写、取消请求和停止；报告：`artifacts/macos-validation/ui-1796274216812/data/report.json`。前面首次回调失败源于 WKWebView 加载前会丢弃 callback，验收程序现在等待页面就绪。
- UserNotifications 后端实现授权、动作、撤销、每实例限额和会话清理，仅 app bundle 声明通知能力；实测已读取系统授权状态，当前为未决定。未自动弹授权或发送通知，展示/点击/拒绝/关闭回收仍待系统授权后的验收。
- 截图使用系统 screencapture、固定参数和独立临时文件；权限缺失返回明确错误。坐标转换支持 Retina/负原点，拒绝跨屏或混合缩放歧义；取色使用覆盖层前快照，避免采到放大镜。设置页增加屏幕权限状态及系统设置入口。尚无屏幕录制权限，成功采集/取色、多屏与 Retina 实测待完成。
- FFmpeg 配置允许 Mac 无扩展名程序；未实现的录屏入口明确拒绝，不错误调用 Windows gdigrab。验证：Rust 192 项通过，前端完整构建通过，打包应用 UI/Node 集成验收通过。系统权限不足的成功路径不计为已验证。

## 09b 辅助功能、选中文字与输入

- 使用 NSWorkspace 和 Accessibility API 获取外部前台应用、窗口、边界与选中文字；检查返回值类型、窗口身份和进程路径，原窗口变化时拒绝操作。选中文字不触发复制或覆盖剪贴板，仅支持提供 AXSelectedText 的应用。
- 增加窗口激活/移动、CoreGraphics 键盘/文本/鼠标输入，Command 与 Control 分开；Mac 粘贴使用 Command+V，并等待目标应用获得焦点。系统授权缺失时先报错，不写剪贴板或发输入事件。Windows 原实现保留。
- 设置页显示辅助功能授权状态并提供系统设置入口。插件能力只声明已实现部分；Finder 目录、浏览器 URL 等未提供的上下文方法仍返回不支持，不声明完整 desktop.context。
- 将通知 delegate 注册移至 AppState 安装后，防止系统回调早于状态初始化。
- 验证：前端完整构建通过；Rust 195 项通过、0 失败、5 个忽略项（日志 `artifacts/macos-validation/test-accessibility.log`），包含系统拒绝路径、Command/Control 区分。当前终端无辅助功能权限，未执行输入注入或改变用户窗口；授权后选择文本、激活/移动、粘贴及多屏鼠标成功路径待人工验收。
- 更新后重建的隔离 app 再次通过 UI/Node 集成验收：`artifacts/macos-validation/ui-1796275055484/data/report.json`，同时记录实际应用的屏幕/辅助功能/通知权限状态。

## 09c 通知提交与会话回收

- macOS 通知前台展示前核对归属，系统提交回调迟于请求超时/会话关闭时再次移除通知；会话失效不返回成功提交结果。插件运行失败时也在释放会话锁后回收通知，避免与提交路径形成锁顺序冲突。Windows 通知及运行失败行为保持原样。
- 验证：Intel Rust 195 项通过、0 失败、5 个忽略项（`artifacts/macos-validation/test-notification-cleanup.log`）；Apple Silicon `cargo check --locked --target aarch64-apple-darwin` 通过。当前系统尚未授权通知，实际展示和上述系统异步回调竞争仍列入人工验收，不以编译/单元测试声称已实测。

## 10a 三平台检查入口与验收交接

- 新增只读、手动触发的 Windows x64 / Mac Intel / Mac Apple Silicon CI，运行原生架构检查、前端/Rust/JS/开发套件验证、各自安装包构建并保留产物；沿用原 Windows 构建入口，不改原发布工作流。
- `verify:host` 纳入平台快捷键、更新目标、Mac 发行资产验证；新增 `verify:macos` 指向已有隔离 app 验收程序。README 链接构建说明及功能矩阵，初始方案明确标注其历史基线，避免与已实现状态混淆。
- 验证：新增工作流 YAML、只读权限及三组 runner/架构配置检查通过；验证脚本语法、文档链接、子模块引用和 diff 检查通过。新增入口调用的 JS 31 项、Intel Rust 195 项、UI/Node 集成验收及 ARM 交叉编译均已有本机通过记录。未推送或远程触发 CI。
- 当前 [macOS验收矩阵](macOS验收矩阵.md) 列出已通过证据、未支持功能和人工步骤。还需要 Windows/Apple Silicon/macOS 13 实机、TCC 授权成功路径、正式证书/公证、安装升级；第 09 项完整桌面增强和第 10 项正式发行验收尚未完成。

## 11 手工验收反馈：窗口圆角

- macOS 原先只设置主题，补充 NSWindow 内容图层 12pt 圆角、子视图裁剪、透明窗口底色和系统阴影，覆盖主窗口及分离窗口；Windows DWM 实现不变。整个原生容器裁剪可同时覆盖宿主与插件 WKWebView。
- 自动验收改用 `bBar Acceptance.app` / `dev.bbar.review.macos.acceptance`，与手工测试包区分，避免单实例机制复用用户已打开的测试程序。
- 验证：`cargo check --locked --features acceptance-tests` 通过；实际 app 的 UI/Node 验收通过，主窗口、分离及调整尺寸后均保持图层裁剪。主窗口与 680×560 分离窗口图像四角 alpha 均为 0、中心为 255，并人工检查图像。报告 `artifacts/macos-validation/ui-1796277015540/data/report.json`，图像同目录保存；仅捕获验收进程自己的窗口。

## 12 手工验收反馈：权限按钮换行

- Mac 通用设置的屏幕录制/辅助功能权限改为说明在上、操作按钮在下；按钮不收缩、文字不拆行，空间不足时允许整颗按钮换行。样式限定在该组件的 Mac 权限区域，Windows 设置布局不变。
- 验证：前端类型及完整构建通过；真实 app 的 UI/Node 验收通过。检查 680×560 分离设置窗口截图，确认“打开系统设置”和“刷新”文字均完整单行显示，圆角仍正常。报告及图像：`artifacts/macos-validation/ui-1796277140001/data/`。

## 13 macOS 原生磨砂背景

- Mac 使用公开的 AppKit `NSVisualEffectView` / Popover 材质，采用 BehindWindow 混合，在宿主及插件 WebView 下方放置一个随窗口缩放的材质视图；保留原生 12pt 圆角与阴影。主窗口、设置、分离窗口及宿主弹出面板走 Mac 材质路径。
- 仅 `vibrancy` 窗口启用透明页面与半透明底色，移除设置页下方宿主容器的实色遮挡，避免多层底色叠加。第三方插件自己的不透明页面仍可能覆盖材质。
- Mac 设置项为“背景通透度”，调节原生材质上方的底色浓度，支持实时预览、保存、恢复默认及明暗主题；`macosTransparency` 与 Windows 的 `acrylicTransparency` 独立存储，旧配置和跨平台备份不混用。系统材质的模糊强度由 macOS 控制，遵循系统“降低透明度”设置。
- Windows 原生 DWM/亚克力代码、原 CSS 透明度默认值、Tauri 默认配置及 Windows 构建/发布入口经逐项比较保持不变；当前机器没有运行 Windows 桌面回归。
- 自动验证包括真实 AppKit 材质类型/层级/尺寸、重复初始化不叠加、圆角裁剪、宿主透明容器，以及实际设置页的预览/保存/重置、主题切换和 Windows 偏好保留。前端构建、Rust 196 项（5 项忽略）、JS 31 项及 ARM 交叉编译通过；UI 报告为 `artifacts/macos-validation/ui-1796280230637/data/report.json`，详细日志路径见验收矩阵。
- 视觉验证边界：本机仅捕获验收程序自己的窗口，所得图像可检查圆角及布局，但未可靠记录窗口背后桌面的模糊采样；纯 AppKit 对照也出现同样的平灰截图。因此实际桌面上的背景色渗透、模糊观感及系统“降低透明度”切换仍需按验收矩阵人工检查，不计为自动视觉验收通过。
