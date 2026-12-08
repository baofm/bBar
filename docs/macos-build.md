# macOS 构建与发行

需要 macOS 13+、Xcode Command Line Tools、仓库指定的 Rust/Node/pnpm。初始化子模块并 `pnpm install --frozen-lockfile`。本地分架构构建，Intel 生成 x64，Apple Silicon 生成 arm64；不以 Rosetta 或交叉编译替代原生架构验收。

```sh
pnpm exec node scripts/build-release-macos.mjs --debug --unsigned
```

上面的隔离验收包使用 `dev.bbar.review.macos`，产物位于 `artifacts/release-macos-<arch>`，应用位于 `src-tauri/target/debug/bundle/macos/bBar.app`。`--app-only` 可跳过 DMG。本地包采用 ad-hoc 签名，未公证，不生成更新签名。运行时另设独立 `BBAR_DATA_DIR`，避免使用正式数据。

正式构建移除 `--debug --unsigned`，提供 `APPLE_SIGNING_IDENTITY`、Apple 公证凭据（Apple ID/密码/Team ID，或 API key/issuer/key path）和原有 updater 私钥。脚本先签随包 CLI，再由 Tauri 签名/公证应用，检查 codesign、stapler、Gatekeeper 和架构；最后归档并生成绑定版本和文件名的更新签名。未验证签名、公证或任一步失败均不写成功构建记录。不要清除隔离属性或关闭 Gatekeeper 来替代验收。

| 系统 | 应用更新目标 | 更新资产 | 手动安装 |
| --- | --- | --- | --- |
| Windows x64 | windows-x86_64 | bBar_<version>_x64-setup.exe + .sig | 同一 exe |
| macOS Intel | darwin-x86_64 | bBar_<version>_x64.app.tar.gz + .sig | bBar_<version>_x64.dmg |
| macOS Apple Silicon | darwin-aarch64 | bBar_<version>_arm64.app.tar.gz + .sig | bBar_<version>_arm64.dmg |

Mac 开发程序禁用应用内更新，Release 程序必须从 `.app` 内运行。更新的下载限制、公钥、版本及文件名绑定校验不变。Windows 原构建脚本/NSIS 配置保留。

三个系统必须从同一宿主提交及子模块提交构建，并保存各自 build.json。写好 `docs/releases/<version>.md` 中文说明后执行：

```sh
pnpm exec node scripts/verify-release-matrix.mjs --windows <目录> --intel <目录> --arm <目录>
```

该命令只核对完整产物并输出资产清单，不上传、不发布。三个平台的安装/升级验收通过后，将清单中的全部资产一次发布到同一个 GitHub Release，中文正文使用已审核的发行说明。不要为 Mac 单独发布更高的稳定版本：已安装 Windows 客户端会选择该版本并找不到安装包。原 Windows 发布流水线仅适用于 Windows 独立发行，不是多平台聚合发布入口。

当前本地验证范围及未通过事项见 [macOS实施记录](macOS实施记录.md)。证书、公证、真实升级和另一架构实机验收不由单元测试代替。

功能状态与可重复检查步骤见 [macOS验收矩阵](macOS验收矩阵.md)。`pnpm verify:macos` 构建并启动隔离 app 验证实际 WKWebView 和 Node 宿主流程，报告写入 `artifacts/macos-validation/ui-*/`。前端打包与 Cargo 编译须顺序运行，防止内嵌设置资源的哈希文件在编译中被替换。
