# Release 包体积优化

2026-12-01，在 Windows x64、Rust 1.99.1 上，以宿主提交 `4ee9646` 和插件开发套件提交 `f65abd9` 为基线进行对比。所有安装包均使用相同版本号 0.2.3、NSIS LZMA 压缩和同一份插件 CLI；是未签名的本地实验产物，未发布为新版本。

## 体积结果

| 配置 | 主程序字节数 | 主程序 MiB | 安装包字节数 | 安装包 MiB |
| --- | ---: | ---: | ---: | ---: |
| 基线：默认 `opt-level = 3`、Thin LTO | 35,303,424 | 33.67 | 10,421,104 | 9.94 |
| `opt-level = "s"`、Thin LTO（最终采用） | 26,014,720 | 24.81 | 8,186,083 | 7.81 |
| 上一项 + Windows 接口库对齐到 0.62.2 | 26,013,184 | 24.81 | 8,183,283 | 7.80 |
| 上一项 + 完整 LTO | 25,091,584 | 23.93 | 8,372,344 | 7.98 |

最终只保留宿主的 `opt-level = "s"`。相对于同源码基线，安装包减少 2,235,021 字节（21.45%），主程序减少 9,288,704 字节（26.31%）。`codegen-units = 1`、`lto = "thin"`、`strip = true` 和 panic 处理方式保持原配置。

插件 CLI 始终为 5,122,560 字节，SHA-256 为 `60004a41131d9a69c2d670abe6fd23c9689a7c153219af0acb6bb1c228736cdd`。没有移除功能、图像格式、开发工具或随包资源，也没有引入运行时下载。

Windows 依赖升级无需业务代码变更即可通过 `cargo check`，但安装包仅减少 2,800 字节，因此撤回升级和锁文件变更。完整 LTO 虽然进一步缩小主程序，压缩后的安装包却增加了 189,061 字节，因此不采用。HTTP 库合并涉及 TLS 证书验证行为变化，本轮没有升级。

## Release 运行验证

两组隔离 Release 构建均通过 5 轮启动、搜索、设置开关保存和本地应用图标加载检查。每组执行 300 次搜索。

| 指标 | 基线 | 最终配置 |
| --- | ---: | ---: |
| 启动中位数 | 494.6 ms | 505.9 ms |
| 启动最大值 | 500.8 ms | 857.6 ms |
| 设置首次打开中位数 | 351.5 ms | 362.7 ms |
| 搜索中位数 | 2.7 ms | 2.7 ms |
| 搜索 P95 | 14.5 ms | 14.5 ms |

最终配置的首次进程启动为 857.6 ms，其后四次为 491.9～522.8 ms。不能据此宣称冷启动无回退或性能提升；本轮可确认这些功能检查通过、搜索样本 P95 没有变化。正式基线采样前曾因 Windows 路径前缀比较问题中止一次，修正测量脚本并重建测试数据库后才取得表中数据，因此也不能把两组首次进程启动视为严格等价的冷启动对照。

性能测试使用独立应用标识的 Release 构建；正式标识安装包只做静态和打包检查。两者源码、编译优化配置相同，应用标识不同。最终隔离程序 SHA-256 为 `6d578e74d867c209547a649aed3774d36c5557fc8e3a1b9e6990c2c7dd3515ab`。

## 复现方法

```powershell
node scripts/build-release.mjs --unsigned --out artifacts/size-review/variant
node scripts/build-test-host.mjs --release-performance
node scripts/verify-release-size.mjs debug-review/performance
pnpm verify:host
```

构建记录保存在各实验目录的 `build.json`，包含文件长度、SHA-256、宿主和子模块提交。性能脚本校验独立 Release 程序标识与哈希，在独立数据目录中进行 5 次启动、300 次搜索、设置保存和本地应用图标检查。每次性能测试需要重新生成独立标识；测量期间不要同时编译。

搜索时间包含 IPC 与序列化；启动和设置页面时间包含 CDP 发现与轮询。首轮创建新数据库，后续轮次复用应用缓存，未清除操作系统缓存。这些本机样本不代表完整性能矩阵。

## 本地记录

- [基线安装包构建](../artifacts/size-review/baseline/build.json)
- [最终配置安装包构建](../artifacts/size-review/size-thin/build.json)
- [Windows 依赖合并实验](../artifacts/size-review/size-thin-windows/build.json)
- [完整 LTO 实验](../artifacts/size-review/size-fat-windows/build.json)
- [基线运行验证与原始采样](../artifacts/size-review/baseline/performance/smoke.json)
- [最终配置运行验证与原始采样](../artifacts/size-review/size-thin/performance/smoke.json)
- [宿主自动检查](../artifacts/verification/run-1796096784712/report.json)：8 组通过；Rust 185 项通过、2 项按原配置跳过。
- [安装包检查](../artifacts/size-review/size-thin/package-check-1796096821818/report.json)：解包后主程序和 CLI 哈希核对通过；CLI 在仅包含 System32 的 PATH 下完成四类模板、17 步操作。原生模板使用已有 helper 验证打包，没有重建 helper。

本地 7-Zip 安装包完整性检查通过。最终实验安装包 SHA-256 为 `3e0dd46d5fc0060c78fc15e6c1699f3b40c5247aa9d9ed061d31b7300bd4cab1`。本轮未进行签名发布、安装重启或完整 Windows 桌面回归。

## 第二轮：合并 HTTP 和图片依赖

2026-12-01，在 `89c53bf` 的体积优化配置上继续合并重复依赖。保留 `opt-level = "s"`、Thin LTO、原有图片格式、SVG 文本和系统字体功能。

| 依赖 | 修改前 | 修改后 |
| --- | --- | --- |
| reqwest | 0.12.28 / 0.13.5 | 0.13.5 |
| png | 0.17.16 / 0.18.1 | 0.18.1 |
| gif | 0.13.3 / 0.14.2 | 0.14.2 |
| zune-jpeg | 0.4.21 / 0.5.15 | 0.5.15 |
| zune-core | 0.4.12 / 0.5.3 | 0.5.3 |
| bitflags（Windows 运行时依赖） | 1.3.2 / 2.13.2 | 2.13.2 |

`resvg` 从 0.45.1 升级到 0.47.0，使用与 `image` 相同版本的图片解码库。此次选择能完成对齐的较小升级范围；[上游变更记录](https://github.com/linebender/resvg/blob/main/CHANGELOG.md)说明 0.48 进一步替换了字体引擎，因此本轮没有将字体引擎迁移混入体积优化。

宿主各 HTTP 入口统一使用 `http_client::builder()`。reqwest 升级后显式配置原有的 Mozilla 根证书集合、ring 加密提供者和 HTTP/1.1 ALPN，继续校验证书链与主机名；各调用点保留原有代理、重定向、超时和流式传输设置。这样避免依赖 [reqwest 0.13 的新 TLS 默认值](https://github.com/seanmonstar/reqwest/releases/tag/v0.13.0)而改变宿主的信任范围。`rustls` 与 reqwest 的内部 TLS 类型必须使用兼容版本，由本地 HTTPS 握手测试覆盖；证书生成器 `rcgen` 仅为测试依赖。

按 `x86_64-pc-windows-msvc` 的实际依赖树统计，同名多版本普通依赖从 **25 项降到 19 项**；计入构建依赖和过程宏后从 **31 项降到 25 项**。统计按不同版本去重，排除同版本因 feature 或构建上下文产生的重复显示。其他平台的依赖以及测试依赖仍可能出现在锁文件中，因此不能用锁文件包数量直接推算 Windows 安装包大小。

复核命令：

```powershell
cargo tree --locked --offline --manifest-path src-tauri/Cargo.toml --target x86_64-pc-windows-msvc --edges normal,no-proc-macro --duplicates
cargo tree --locked --offline --manifest-path src-tauri/Cargo.toml --target x86_64-pc-windows-msvc --edges normal,build --duplicates
```

验证已覆盖以下行为：

- [宿主自动检查](../artifacts/verification/run-1796098397280/report.json)：8 组通过，Rust 188 项通过、2 项按原配置跳过；包含下载长度、取消、超时、代理、重定向和响应体大小限制检查。
- 新增本地 HTTPS 测试：可信证书成功，不可信证书和主机名不匹配被拒绝。补充 HTTP/1.1 ALPN 后再次运行 `cargo test --locked --manifest-path src-tauri/Cargo.toml --lib http_client::tests`，2 项通过。
- 新增图片回归：PNG、GIF、JPEG 和 WebP 分别作为独立图片和 SVG 内嵌位图解码，检查尺寸和像素；原有透明度、中文 SVG 文本、外部资源限制和插件图标测试继续通过。
- [依赖树对比](../artifacts/dependency-audit/optimized.json)保存了修改前后的重复版本清单。上述 `artifacts/` 链接是本机验收记录，不随源码提交。

第二轮体积结果（同一 Windows x64 工具链、0.2.3 版本号、NSIS LZMA 和插件 CLI）：

| 产物 | 修改前字节数 | 修改后字节数 | 修改前 MiB | 修改后 MiB | 减少 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 主程序 | 26,014,720 | 25,522,688 | 24.81 | 24.34 | 492,032 字节 / 1.89% |
| 安装包 | 8,186,083 | 8,121,236 | 7.81 | 7.75 | 64,847 字节 / 0.79% |

插件 CLI 仍为 5,122,560 字节，SHA-256 与第一轮一致。安装包已经 LZMA 压缩，因此可执行文件减少的字节数不会等量反映到下载体积。

- [第二轮构建记录](../artifacts/size-review/dependency-dedup/build.json)：安装包 SHA-256 为 `a6690b91f9d5824eaa44bd3e37a3ac9367e85f8bce886e5579ad402d5c7854fa`。
- [第二轮安装包检查](../artifacts/size-review/dependency-dedup/package-check-1796098785566/report.json)：解包后的主程序、CLI 内容核对通过；独立 CLI 在仅包含 System32 的 PATH 下完成四类模板、17 步操作，复用先前编译的原生 helper。
- 7-Zip 安装包完整性检查通过。

[隔离 Release 运行记录](../artifacts/size-review/dependency-dedup/performance/smoke.json)中，5 轮启动、设置保存、图标加载和 300 次搜索均通过。启动中位数 534.0 ms、最大值 894.8 ms，设置打开中位数 408.8 ms，搜索 P95 15.5 ms。与第一轮不同时间的采样存在波动，因此又在同一会话交替运行两个已有构建，期间没有并行编译。

| 同会话交替验证（各 3 次启动、180 次搜索） | 第一轮配置 | 合并依赖后 |
| --- | ---: | ---: |
| 启动中位数 | 515.8 ms | 504.9 ms |
| 启动最大值 | 554.1 ms | 830.6 ms |
| 设置打开中位数 | 377.5 ms | 383.2 ms |
| 搜索中位数 | 2.9 ms | 2.9 ms |
| 搜索 P95 | 3.7 ms | 3.7 ms |

[交替验证原始记录](../artifacts/size-review/dependency-dedup/warm-comparison.json)复用各自的测试数据和缓存，搜索词与上述 5 轮脚本不同，属于热启动补充对照；样本少且启动有波动，不能据此宣称性能提升或冷启动没有回退。

实际 HTTPS 更新检查已分别运行于两个隔离 Release，均成功取得 GitHub 的 HTTP 404 并显示同一条“尚无可访问的 Release，或当前私有仓库需要有读取权限的 GitHub 令牌”提示。两个隔离环境都未配置令牌，因此脚本期望更新状态为 `current/available` 的断言未通过：[修改前记录](../artifacts/size-review/size-thin/performance/https-smoke.json)、[修改后记录](../artifacts/size-review/dependency-dedup/performance/https-smoke.json)。这证明该场景下 HTTPS 连接和错误处理与原版一致，不代表已完成带凭据的更新发现、下载或安装验证。

第二轮仍是未签名的本地 0.2.3 构建，未发布新版本，也未执行安装重启或完整 Windows 桌面回归。隔离 Release 的 SHA-256 为 `820cd9475a0873346404a23c0ad4b55a1f5678bb6f60f80b87cb1c77c14a8764`。
