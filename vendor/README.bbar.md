# bBar 本地 WebView 迁移补丁

`src-tauri/Cargo.toml` 通过 `[patch.crates-io]` 使用这里的 `wry 0.57.1` 和 `tauri-runtime-wry 2.12.3`。保留对应版本的源码及上游 MIT/Apache 许可证；它们不是新的插件 API 或独立维护的通用框架。

本地修改仅在两处：

- `wry/src/webview2/mod.rs`：迁移后更新实际父 HWND；child WebView 不安装顶层父窗口 subclass，也不接管整窗尺寸。后续位置/尺寸查询和释放使用当前父窗。
- `tauri-runtime-wry/src/lib.rs`：分离时把现有 WebView 从源窗移到目标窗，切换其焦点归属；OS 迁移时释放窗口集合的借用，允许同步窗口回调；失败将对象放回源集合，关闭路径避免持有焦点锁期间调用可同步回调的原生方法。

插件页面在迁移中保留 controller、DOM、会话和请求。宿主 `src-tauri/src/windows/sessions.rs` 负责可信窗口壳、会话路由、迁移失败处理以及管理入口。不能用关闭并重新导航页面来替代这条路径。

升级这些依赖时先与同版本 registry 源码比较，只移植仍需要的修补；重新执行原WebView状态保持、焦点/输入法/拖放/对话框、关闭竞争和200次循环。已完成的实机证据与未验证场景见 `docs/插件基座实施记录.md` 和 `docs/插件基座验收指南.md`，本补丁不表示已完成跨平台验收。
