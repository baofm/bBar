# Windows WebView 迁移补丁

本目录保留原 crate 的许可与源码。仅应用以下补丁；升级依赖时须重新验证并优先移除已被上游修复的部分。

- `wry 0.57.1`：child WebView 改父窗后更新缓存父 HWND，避免 bounds 与焦点仍引用旧窗口；子页销毁时不移除宿主的窗口 subclass，保留后续 resize 处理。每次页面加载完成后刷新原生拖放目标，覆盖 Chromium 在初始化之后创建的子 HWND，修复悬浮球拒绝外部文件的问题；刷新时释放旧目标引用，避免页面重新加载时累积。
- `tauri-runtime-wry 2.12.3`：迁移前验证目标，底层失败时将对象放回源窗口；Windows 焦点监听使用可切换的所属窗口状态，避免迁移后污染主窗口焦点。dispatcher 等待迁移结果时释放窗口 ID 锁，避免 `SetParent` 同步焦点回调再次取锁导致死锁，失败则恢复原 ID。

宿主通过 `Webview::reparent` 保留原实例。Tauri 2.12.5 在 dispatcher 返回前先更新 `window_ref`；宿主在迁移失败时还原此引用。窗口关闭与迁移由宿主串行处理。

这些补丁不替代实际 Windows 的坐标、DPI、输入法、拖放、焦点、关闭竞争及未保存状态测试。

## 补丁索引（2026-12-08 核对）

| crate / 基线 | 文件 | 用途与仓库追踪 |
| --- | --- | --- |
| tauri 2.12.5 | `src/webview/mod.rs` | `WebviewBuilder::profile_name` 转发宿主选择的 Profile；`947a63c`，详见 [BBAR-PATCH.md](tauri/BBAR-PATCH.md)。 |
| tauri-runtime 2.12.2 | `src/webview.rs` | `WebviewAttributes::profile_name` 字段及默认值；`947a63c`，详见 [BBAR-PATCH.md](tauri-runtime/BBAR-PATCH.md)。 |
| tauri-runtime-wry 2.12.3 | `src/lib.rs` | Profile 转发（`947a63c`）；窗口迁移失败恢复和焦点归属；独立窗口图标（`de34d09`）。 |
| tauri-runtime-wry 2.12.3 | `src/lib.rs`、`src/undecorated_resizing.rs` | 无边框窗口白边、resize 区域修正；`c8d2a2c`。 |
| wry 0.57.1 | `src/webview2/mod.rs`、`src/webview2/drag_drop.rs` | reparent 更新父窗口、保留宿主 subclass、刷新拖放目标（`00908f9`）；指定 Profile 时禁止静默回退默认 Profile（`947a63c`），详见 [BBAR-PROFILES.md](wry/BBAR-PROFILES.md)。 |

现有补丁记录没有提供对应上游 PR 编号，不将本地提交描述为已被上游接受。升级时先与上述基线逐文件比较，再核查上游是否包含等效行为；不能仅凭版本号移除补丁。Profile 隔离、迁移失败恢复、DPI/拖放/焦点和任务栏图标分别验证后，再移除相应 `[patch.crates-io]` 项。保留所有上游许可文件。
