# QuickSearch 重启导致 bBar 卡死：修复与验证

验证日期：2026-11-25。宿主基线：bBar 0.1.7，`aefb935b999a432beb13e92de9c12c424ddc16f4`。插件：QuickSearch 0.3.2，桥接及 Windows 服务 0.3.1。

## 问题与定位

用户操作是：打开 QuickSearch 并启动索引服务，在「我的插件」点击「后台服务运行中」旁的「停止」，再从任务管理器停止 QuickSearch，重新进入插件后整个 bBar 无响应。

「我的插件」的停止按钮调用宿主 `stop_plugin_native`，结束受宿主管理的 `quicksearch-bridge.exe`。之后重新进入页面，插件的原生请求会重新启动桥接进程。

旧宿主的 `NativeManager::get_or_start` 在持有进程表互斥锁时调用 `Window::hwnd()`。Tauri/Wry 从后台线程查询 HWND 会派发到主线程，并同步等待返回；主线程的同步命令 `get_native_status`、`get_snapshot` 又会读取同一进程表。在以下交错中形成死锁：

```mermaid
sequenceDiagram
    participant Worker as 插件请求线程
    participant UI as bBar 主线程
    Worker->>Worker: 持有进程表锁，准备重新启动桥接
    UI->>Worker: 查询运行状态，等待进程表锁
    Worker->>UI: 同步查询 HWND，等待主线程处理
    Note over Worker,UI: 两个线程互相等待，整个宿主停止响应
```

并非每次重启都会遇到该交错。单纯延长插件超时或重新安装索引服务无法消除这条锁等待链。

## 修复

- 在宿主 `setup` 阶段、接收插件请求之前读取主窗口 HWND，并保存到 `NativeManager`。主窗口在本次应用生命周期内保持存在。
- 每次创建辅助进程直接使用已保存的 HWND 设置 `BBAR_PARENT_HWND`，不再在进程启动锁内同步请求界面线程。
- 保留原有生命周期串行化、取消检查、Windows Job 管理和停止逻辑，避免并发启动多个辅助进程。
- 停止插件仍只停止桥接进程，独立 Windows 索引服务继续由服务管理功能控制。

生产代码修改位于 `src-tauri/src/native.rs` 与 `src-tauri/src/commands.rs`。QuickSearch 插件代码及服务数据格式无需为本次宿主修复调整。

## 确定性回归

增加 `scripts/verify-native-restart.mjs`、独立原生测试程序，以及 `acceptance-tests` 功能下的受限调度探针：

1. 通过真实「我的插件 → 停止 → 停止整个进程」界面结束辅助进程。
2. 再次启动时，测试探针在持有进程表锁的位置暂缓执行。
3. 确认主线程已经进入 `get_native_status`，随后放行启动线程。
4. 旧实现的启动、状态查询以及 `get_snapshot` 均超时；修复后相同交错正常完成，实测两次约 112 ms、75 ms（非性能基准）。

探针仅在带 `acceptance-tests` 的 Debug 构建中编译，且仅对 `dev.bbar.review*` 隔离标识启用；等待设有 10 秒上限。正常 Debug 和 Release 构建没有这些探针。测试失败时只清理本次创建的测试宿主进程树。

旧实现复现报告：`artifacts/native-restart/before-1795615063924/report.json`。

修复后完整报告：`artifacts/native-restart/after-1795615279721/report.json`。

上述报告是验证工作区中的本地产物，不随 Git 提交；可通过下方命令重新生成。

## 已通过的检查

| 范围 | 实际结果 |
| --- | --- |
| 同一死锁交错 | 旧实现可稳定复现；修复后启动、状态查询和快照均响应 |
| 并发重启 | 20 轮停止/重启，每轮 8 个并发请求加状态刷新，只产生一个辅助进程 |
| 父窗口和数据目录 | 重启前后父窗口句柄一致且非零，数据及缓存目录有效 |
| 异常退出 | 外部强制结束原生测试辅助进程后，下次请求可重新启动 |
| 在途请求 | 停止辅助进程后，等待中的请求以 `NATIVE_ERROR` 结束；关闭页面再进入正常 |
| 真实 QuickSearch | 5 轮从「我的插件」停止桥接再重新进入，桥接自动启动，索引服务停止提醒正常 |
| 真实索引服务循环 | 3 轮页面确认启动服务 → 停止桥接且服务继续运行 → SCM 停止服务 → 重新进入显示提醒，宿主保持响应 |
| 宿主自动检查 | `node scripts/verify.mjs --only host` 全部通过；Rust 166 通过、1 忽略 |

服务循环使用安装在本机的真实 `bBarQuickSearch`，未重新安装或修改服务配置；结束后恢复测试前的停止状态。隔离宿主使用独立数据库和复制的插件目录。

没有把「强制结束 SYSTEM 索引服务进程」算作已验证：本轮对索引服务使用 SCM 正常停止，强制结束测试针对普通权限的辅助进程。UAC 首次安装流程没有重新执行。本次已经证实并消除宿主启动桥接时的锁等待，不能据此声称所有可能的界面卡顿都已覆盖。

## 重跑方法

```powershell
node scripts/build-test-host.mjs --review --acceptance-tests
node scripts/verify-native-restart.mjs
# 可选：使用真实 QuickSearch 插件及已安装、初始为停止状态的索引服务
node scripts/verify-native-restart.mjs --quicksearch-root D:\Work\QuickSearch\plugin --service-cycle
node scripts/verify.mjs --only host
```

`--baseline` 用于带同一探针、但尚未包含 HWND 修复的旧实现构建；不能直接拿未带探针的已发布程序运行该确定性测试。

## 本地修复安装包

构建命令：

```powershell
node scripts/build-release.mjs --unsigned --out artifacts/quicksearch-native-restart-fix
```

这是基于 0.1.7 的本地修复构建，版本号仍显示 0.1.7，不是 GitHub 正式版或预览版发布，未生成应用自动更新签名。安装包及 `build.json` 位于 `artifacts/quicksearch-native-restart-fix/`，可用于手动安装。修复必须随 bBar 宿主更新生效，单独重新导入 QuickSearch 插件不会替换宿主代码。

上述构建与验证未替换当前运行的正式版 bBar。安装前退出 bBar，使用本地修复安装包更新后再启动。
