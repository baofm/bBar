# WebView2 后台内存优化

基线为 `78a54f2`（0.2.4）。源码目录原先停留在 0.2.3，而已安装应用已经是 0.2.4；应用内更新不会修改源码目录，此差异不是应用更新故障。实施前已快进同步远端发行提交。

## 1. 隐藏启动器的低内存目标

Windows 启动器隐藏或最小化 10 秒后，将自身 WebView2 的 `MemoryUsageTargetLevel` 设为 Low；唤醒时恢复 Normal。后台启动同样进入延迟回收。重复的窗口尺寸事件不会重置计时，快速隐藏/显示会使旧请求失效；在 UI 线程执行 COM 调用前再次检查请求是否过期。

此 API 是尽力回收提示，会继续运行脚本及网络连接；没有暂停插件、清理浏览器数据、销毁启动器或强制清空进程工作集。旧运行时不支持接口时保留原行为。范围仅为 Windows 启动器，macOS 不执行该逻辑。

### 验证

- `cargo test --locked --manifest-path src-tauri/Cargo.toml --lib`：205 通过、0 失败、2 个原有忽略；包括后台启动、重复状态及延迟请求失效测试。
- Debug 隔离宿主直接读取原生 API：隐藏和最小化后为 Low，重新显示及还原后为 Normal；快速隐藏/显示后仍为 Normal。
- Release 和 Debug 桌面验证：后台启动、分离设置页、隐藏期间修改主题、恢复搜索、共享和独立插件草稿及计时脚本继续执行均通过。
- 前端生产构建、Rust 格式检查、脚本语法检查通过。原有 `unused_mut` 和 `nom` 将来兼容性警告仍存在。

### Release 采样

同机 WebView2 158.0.4370.61、相同设置、各自隔离配置目录，每侧启动三轮；同侧后两轮复用缓存。每轮显示、隐藏 15 秒后、重新显示各取三次进程树快照；下表为各轮中位数再取中位数。内存采样不启用 CDP，另启用 CDP 做交互回归；采样期间没有编译。修改前后按先后顺序测量，非交替随机实验，可见阶段本身存在波动，数字不代表全部差值均由改动造成。

| 隐藏状态指标 | 修改前 | 修改后 |
| --- | ---: | ---: |
| 整树私有工作集 | 95.49 MiB | 82.25 MiB |
| 整树私有提交 | 179.20 MiB | 177.69 MiB |
| 渲染器私有工作集 | 25.48 MiB | 12.85 MiB |
| 管理器私有工作集 | 25.19 MiB | 24.84 MiB |
| GPU 进程私有工作集 | 20.19 MiB | 20.00 MiB |
| Network Service 私有工作集 | 6.54 MiB | 6.36 MiB |
| Storage Service 私有工作集 | 2.79 MiB | 2.79 MiB |

该样本整树私有工作集低约 13.24 MiB（13.9%），主要差异在渲染器；不能宣称已显著降低用户关注的四个基础进程，也不能把工作集下降解释为等量私有提交释放。显示阶段修改前后为 116.62/105.51 MiB，恢复后为 97.61/89.07 MiB。未做长期泄漏、旧版 WebView2、跨平台及完整发行验收。

复验脚本：`scripts/verify-webview-memory.mjs`，接收 `--build`、`--executable`、`--output`；要求新的隔离 identifier，拒绝覆盖现有数据。Debug 验收构建加 `--expect-low` 读取原生 API 观察结果。仅对脚本启动的宿主发窗口消息及结束进程树。

本地证据：`artifacts/webview-memory/baseline/final/report.json`、`low-debug/report.json`、`low-release/results/report.json`；Rust 日志为 `artifacts/webview-memory/low-rust-tests.log`。原生焦点输入的初次基线被焦点变化中断，不纳入对比；最终改为对测试窗口定向发送关闭消息，经真实宿主关闭事件隐藏。

## 2. 同步原生窗口与 WebView2 控制器的可见性

在本仓库的 Tauri/Wry 版本中，`Window.hide()` 只设置原生窗口可见性，不会调用 WebView2 控制器的 `SetIsVisible(false)`；Wry 的父窗口处理也没有处理最小化时的控制器隐藏。微软文档说明这两个状态相互独立，建议隐藏/最小化时通知 WebView2，以便停止绘制、限制动画并回收部分缓存。[控制器可见性文档](https://learn.microsoft.com/en-us/microsoft-edge/webview2/reference/win32/icorewebview2controller#get_isvisible)

本项在启动器、超级面板、悬浮球和宿主菜单的显示/隐藏路径同步控制器状态；启动器包括后台启动、最小化和还原。在 UI 线程读取 HWND 当前是否可见及是否最小化，避免排队的旧隐藏操作覆盖新显示。直接改变控制器状态，不修改插件子窗口的显示、加载、审核及后台会话状态。此项不销毁辅助窗口，也不调用 TrySuspend。

验证结果：

- 205 项 Rust 测试通过、2 项原有忽略；前端生产构建、Debug/Release 编译、Rust 格式及脚本语法检查通过。
- Debug 实际读取控制器 `IsVisible`：启动器隐藏/最小化为 false，显示/还原为 true；悬浮球关闭/开启、菜单关闭/重开、超级面板关闭/重开均符合预期。
- 启动器隐藏后 `requestAnimationFrame` 不再推进，重新显示后继续；通过 CDP 输入文本成功，恢复界面截图确认正常绘制。
- Release 回归覆盖后台启动、快捷键唤醒、快速隐藏/显示、分离设置修改主题、共享与独立插件保留草稿和运行脚本、辅助窗口重开。

采用与第一项相同的三轮 Release 采样流程，最终隐藏整树私有工作集为 **82.35 MiB**，私有提交为 **173.78 MiB**；第一项对应为 82.25/177.69 MiB。工作集变化在该样本波动范围内，不宣称第二项带来额外固定内存收益；确定验证的收益是控制器正确进入不可见状态和隐藏动画停止。最终管理器/GPU/Network/Storage 私有工作集分别为 23.92/19.52/6.57/2.78 MiB，仍未显著降低这四个基础进程。

本地证据：`artifacts/webview-memory/visibility-debug-passed/report.json`、`visibility-debug-passed/restored-launcher.png`、`visibility-release/results/report.json`、`visibility-rust-tests.log`。Debug 原生状态复验使用 `--rounds 0 --expect-low --expect-visibility --auxiliary`，Release 使用默认三轮和 `--auxiliary`。首次辅助窗口回归因已退出的独立插件 CDP 连接断开中止，修正本脚本的退出竞态重试；随后输入断言因脚本字符串转义错误中止，修正后完整功能回归通过，未因这两次脚本错误修改应用代码。

没有进行长时间 CPU/GPU 跟踪、全部鼠标手势、多显示器、旧运行时或跨平台验证。当前保留快速唤醒及插件状态；暂停脚本或销毁页面属于另一个生命周期策略，不能根据这组结果推断其安全性或收益。
