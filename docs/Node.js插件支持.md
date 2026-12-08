# 外部 Node.js 插件后台

本实现不内置或自动安装 Node.js。插件以 `native.runtime: "node"` 声明后台脚本，并以 `engines.node` 声明 npm 风格版本范围，沿用 `native:run` 权限及原生进程的通信与生命周期。

- 支持 Windows x64 Node.js 22 及以上，启动时校验插件版本要求和架构。
- 全局路径在设置的“扩展服务 → Node.js”中配置，单插件路径在插件详情配置。
- 没有可用环境时显示安装引导，支持官网入口、选择 node.exe、填写路径、重新检测并继续。
- 普通网页插件不检测或启动 Node.js；Node 插件在初始化完成前等待后台协议握手。
- 改变路径不打断已运行的后台，下次启动时采用新配置。宿主不安装 npm 依赖。

开发合同、示例和限制见 [Node.js 插件开发指南](../bbar-plugin-dev/docs/Node.js插件开发指南.md)。开发套件提供 `--template node` 和 `sdk/node.cjs`。

验证入口：宿主 Rust 单元测试、开发套件 workspace 测试、`tests/node-backend.test.mjs`、生成模板的工作流测试及 `scripts/verify-node-runtime.mjs`。后者使用独立数据目录和 debug-review 验收宿主。

2026-11-29 在 Windows x64、Node.js 24.13.0 上完成真实宿主验证：缺失环境引导、填写路径并继续打开、全局与单插件配置、版本不匹配、系统自动发现、普通网页插件、文件读写、请求与任务取消、多页面进程复用、后台驻留及停止、独立窗口配置权限、路径持久化、宿主意外退出后的子进程树回收、系统 NODE_OPTIONS 隔离。验证程序使用独立数据，不修改用户插件配置。

Node.js 22/26 实机运行、第三方原生 `.node` 依赖及系统安装器操作尚未在本次测试中验证；版本范围匹配与 Windows 路径转换另有单元测试。

旧插件兼容性另由 `node scripts/verify-legacy-plugin-compatibility.mjs` 验证，前置条件为已构建当前开发套件 CLI 和独立 `debug-review` 宿主。可添加 `--plugin D:/Work/QuickSearch/plugin --plugin D:/Work/bBarPlugins/local-search-replica/plugin` 验证本机现有插件的副本。脚本从开发套件增加 Node.js 前的提交 `cbcaa0e6968359e28ef31f42c10520d209e89d87` 提取旧版网页示例和原生后台源码，使用独立数据库，故意配置不存在的 Node.js 路径。旧插件不需要添加 `native.runtime` 或 `engines.node`；未声明运行时的后台继续直接启动 EXE，未声明 `protocolVersion` 的旧后台不会收到握手。

2026-11-29 的旧插件专项验证完成 9 组检查：

- 7 个旧清单/插件包通过新版打包与安装规则校验，包含 QuickSearch 0.5.1、本地搜索 1.2.6。
- API 1 文本与编码插件的页面操作、中文编解码、功能切换、旧草稿迁移、保存及重开正常。
- API 2 窗口示例的初始化、再次进入、存储、子窗口及窗口间消息正常。
- 无握手的旧原生协议和协议 1 均可用；验证按需启动、环境目录、请求/任务取消、任务完成、后台驻留复用、停止重启和退出回收。
- QuickSearch 原文件副本在新版宿主页面就绪，原生握手及只读服务状态查询成功。
- 宿主重启后旧插件数据仍可读取；测试副本的清单、网页和 EXE 字节未改变。

本地搜索后台只读状态返回 Everything 未运行，因此跳过其会自动启动引擎的页面流程；未安装或启停搜索服务，也未验证完整搜索业务。报告包含具体通过项、跳过项、旧插件文件哈希和宿主构建哈希，保存于 `artifacts/legacy-plugin-compatibility/1795936691509/report.json`。上述测试未发现本次 Node.js 改动引起的兼容性回归，覆盖范围不等同于所有第三方插件。
