# Windows 进程分组与图标验证

验证日期：2026-11-17。目标是 Windows 任务管理器“进程”页将宿主、插件 WebView2 和原生辅助程序全部折叠到 bBar 下，同时显示插件图标；不是仅建立父子关系或改变任务栏分组。

## 当前结论

**“全部折叠到 bBar 一组”未实现，用户已于 2026-11-17 决定不再实施。** 当前环境的实测没有找到可用的 AppID / Job 设置方案，本轮仅保留原生程序图标、名称和相关开发文档的改动。不得将子进程关系、Job 绑定成功或独立窗口的 AppUserModelID 当作任务管理器归组已完成。

原生辅助程序图标可以在构建时嵌入 EXE。已为剪切板辅助程序实现插件图标与名称，为开发套件原生模板实现自定义 ICO 优先、bBar 图标兜底。已有插件需重新构建并安装更新包；宿主不会改写已安装辅助程序或微软 WebView2 的 EXE 资源。

## 实机环境与检查

- Windows 11 专业版 10.0.26300。
- WebView2 Runtime 157.0.4341.46。
- 正式 bBar 0.1.3，剪切板 `dev.bbar.clipboard-replica` 1.0.3。
- 图标验收使用独立 identifier 的现有 Debug 宿主与隔离插件数据，不替换正式应用或正式插件。

正式运行的剪切板 helper 和两个 WebView2 browser 均以当前 bBar 为父进程，但任务管理器没有将这些进程全部折叠到 bBar 条目。显示主窗口后仍未归组，排除了只因启动器窗口隐藏而不合并的解释。

另外创建了独立 WinForms 探针，避免在正式 bBar 上试改进程启动方式：

| 对照条件 | 本机结果 |
| --- | --- |
| 不同文件名的子进程设置与父进程相同的显式 AppID | 仍单独列出 |
| 通过 `STARTF_TITLEISAPPID` 在创建时传入相同 AppID | 仍单独列出 |
| 父进程和子进程加入共同 Job | 仍有独立条目 |
| 父窗口显示，父进程与两个同名 EXE 子进程运行 | 合并为探针的 3 进程组；其他不同名子进程仍独立 |
| 隔离 bBar 的 WebView2 显式传入宿主标识参数 | 仍未全部归入宿主 |

同名 EXE 的结果仅是本机观察，不是 Windows 公共 API 的跨版本保证。未采用重命名微软运行时、改写第三方程序资源或修改任务管理器的方案。

bBar 使用独立的微软 WebView2 运行时及插件自带的 helper，任务管理器中的进程分组受 Windows 运行时边界限制，不能将独立运行时子进程强行合并到宿主同名进程组。

## 已完成的图标改动

1. 开发套件原生模板增加 `native-src/build.rs`，从 `plugin/bbar.json` 读取名称并嵌入 Windows 版本资源。存在 `native-src/icon.ico` 时使用该图标，否则使用模板内置的 `native-src/bbar.ico`。模板不依赖宿主源码才能构建。
2. 剪切板辅助程序从现有 `plugin/logo.png` 生成 16、20、24、32、40、48、64、128、256 像素 ICO，嵌入名称“剪切板（bBar 插件）”。插件版本、协议和运行逻辑不变。
3. 独立插件窗口继续使用现有的插件图标与 bBar 角标、独立任务栏 AppID。

验证结果：

- 原生模板实际生成、Release 编译和包校验通过。
- 从模板 EXE 提取 32 像素图标，与 bBar ICO 提取结果一致；加入自定义 ICO 后重新构建，提取结果与自定义 ICO 一致且不同于默认图标。
- 模板的握手、数据目录、请求取消、任务取消和协作退出检查通过。
- 剪切板 22 项 Rust 测试、隔离数据下握手/状态/退出检查通过，9 档图标资源及中文文件描述可从 PE 提取。
- 在隔离 bBar 中安装剪切板测试包、打开插件、启动辅助程序、分离窗口均通过。运行中的 helper 是该隔离 bBar 的直接子进程，安装快照中的 EXE 哈希与新构建一致，能提取插件图标；窗口保留插件任务栏标识。

任务管理器中的每个插件条目图标没有逐项进行可视验收；已核实的是 Windows 资源提取结果及实际运行的 EXE。WebView2 图标不在本次改动范围内。

## 本地证据

测试文件未加入版本管理：

- `artifacts/plugin-process-review-20261117-102136/`：正式 bBar 打开剪切板前后的进程快照。
- `artifacts/process-group-probe/round2-all-modes.png`：同名探针合并、不同名/AppID 探针仍独立。
- `artifacts/process-group-probe/host-appid-result.png`：隔离宿主 WebView2 参数测试。
- `artifacts/process-group-probe/clipboard-host-helper.json`、`clipboard-windows.json`：运行中 helper 与插件窗口身份。
- `debug-review/process-identity/`：隔离验收程序、原生模板和剪切板测试包。

## 相关公开资料

- [WebView2Feedback #5628](https://github.com/MicrosoftEdge/WebView2Feedback/issues/5628)：Windows 11 上 WebView2 与宿主分开分组的问题。
- [Tauri #15567](https://github.com/tauri-apps/tauri/issues/15567)：同类 Tauri 报告。
- [AppUserModelID 文档](https://learn.microsoft.com/en-us/windows/win32/shell/appids)：说明窗口/进程的应用标识及任务栏分组，不承诺任务管理器的任意进程归组。
- [WebView2 最终用户 FAQ](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/end-user-faq)：任务管理器显示随 Windows 版本与视图而变化。

进程分组调查至此结束，不为合并任务管理器条目调整打包身份或运行时架构。上述测试与上游资料仅作为限制说明保留。
