# UI 与亚克力窗口升级

版本：Alpha36。日期：2026-11-09。

后续 Alpha37 已移除通用设置的保存栏，改为修改立即生效，当前界面见[通用设置即时生效](通用设置即时生效.md)。以下保留 Alpha36 的升级记录。

## 界面变化

- 主搜索面板、管理页面和独立插件窗口的宿主操作区启用 Windows 原生亚克力，透出并模糊窗口后方内容。
- 深浅主题分别使用半透明底色，抑制复杂背景对文字的干扰；跟随系统主题时同步网页配色与原生窗口主题。
- 统一卡片、选中态、导航指示条、按钮、开关和菜单的颜色、圆角与细边线。
- 通用设置改为主题预览卡片和分组设置卡片，默认窗口高度下完整显示常用选项。
- 菜单、通知和错误提示使用实色浮层，避免下层文字穿透。插件业务页面继续由插件自己的样式控制。

搜索栏保持 64px 高度，搜索与最近使用保持相同条目宽度；搜索选中态不增加过渡动画。窗口圆角和外边缘仍由系统统一绘制。

安装后的日常主面板：

![安装后的主面板](assets/acrylic-ui/installed-home.png)

深色与浅色设置页：

![深色设置页](assets/acrylic-ui/dark-settings.png)

![浅色设置页](assets/acrylic-ui/light-settings.png)

JSON 工具分离后的宿主操作区与原生标题栏：

![JSON 独立窗口](assets/acrylic-ui/detached-json-dark.png)

## 原生材质与兼容范围

`src-tauri/src/windows/appearance.rs` 在窗口显示前应用主题、系统圆角、`DWMSBT_TRANSIENTWINDOW` 亚克力材质，并把 DWM 客户区扩展到整个窗口。主窗口及独立插件宿主 WebView 使用透明背景。

前端挂载前通过仅向可信宿主开放的 `get_window_appearance` 读取原生材质和主题，确认材质启用后才采用透明页面。`src/appearance.ts` 负责初始化，`src/styles.css` 统一深浅主题及材质配色。此效果来自桌面合成器，可模糊其他应用和桌面，不依赖网页的 `backdrop-filter`。

原生系统材质要求 Windows 11 22H2（build 22621）或更新版本。系统不支持此接口时使用实色界面；Windows 的透明效果开关、节能或远程桌面策略也可能使系统材质变为实色。旧版 Windows 的回退路径通过模拟材质不可用验证，未在旧版实体系统上验收。

## 验证方式

`node scripts/build-test-host.mjs --review` 创建使用独立标识和数据目录的验收宿主；`node scripts/verify-acrylic-ui.mjs` 执行桌面检查并将报告与屏幕截图保存到 `artifacts/acrylic-ui/`。

检查包括原生材质类型及系统圆角、真实桌面背景模糊、深浅与系统主题、搜索输入及退格后的布局、菜单与设置页、JSON 插件分离后的草稿和主题同步，以及材质不可用时的实色回退。桌面对照在同一窗口后方显示红蓝细条纹并交换位置，使用屏幕截图观察模糊与透色；网页截图无法包含 DWM 材质。

`scripts/window-material-probe.ps1` 可读取指定进程及窗口的 DWM 属性并截图。其材质切换动作仅用于隔离验收窗口的回退检查。

本机 Windows build 26300.9818、150% 缩放下，6 组亚克力桌面检查全部通过，报告：`artifacts/acrylic-ui/review-1794197444750/report.json`。原生材质类型为 3，系统圆角类型为 2；模拟材质不可用时为 1，页面恢复实色。设置页最后一张卡片与保存栏相隔 14px，无遮挡；连续搜索及退格后条目宽度保持 90.125px，无横向溢出。

另运行 `node scripts/verify-plugin-taskbar-icons.mjs`，5 组桌面回归检查通过：JSON 与本地搜索的插件图标、左下角 bBar 标记、独立分组、再次定位、关闭重开、自定义窗口及清理均正常。报告：`artifacts/taskbar-icons/ui-1794197480233/report.json`。

以下两张截图中，窗口外缘仍能看到背景细条纹，窗口内部只保留柔和色彩。交换背景颜色后，窗口同步透出新的颜色，确认背景模糊来自真实桌面合成：

![红蓝条纹背景的亚克力效果](assets/acrylic-ui/backdrop-red-blue.png)

![交换背景后的亚克力效果](assets/acrylic-ui/backdrop-blue-red.png)

## 构建与安装

前端类型检查、`cargo check --lib`、Rust 格式检查通过；`node scripts/build-release.mjs` 完成 Release 编译和 NSIS 打包，生成 `artifacts/bBar_0.1.0-alpha.36_x64-setup.exe`。

已安装 Alpha36，安装程序退出码为 0。安装前使用 SQLite 在线备份，备份位置由 `artifacts/acrylic-ui/current-upgrade.txt` 指向。安装后的程序与 CLI 校验匹配构建产物；设置、插件、插件 KV、固定项、历史记录五张表在升级时完整保留。

日常安装再次确认主面板、设置页和独立 JSON 窗口的原生材质类型为 3、系统圆角为 2。左右键从搜索栏空白处拖动均准确移动指定距离，松手后停止；设置和原有深色偏好保持不变。记录见 `artifacts/acrylic-ui/installed/verified.json`。
