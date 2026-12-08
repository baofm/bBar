# 参与贡献（Contributing）

欢迎向本项目提交 Issue、功能建议和 Pull Request。

## 开发环境

请先参考 [开发环境文档](docs/开发环境.md) 与 [macOS 构建说明](docs/macos-build.md) 准备本地工具链（Node.js、pnpm、Rust stable、对应平台构建工具）。

常用验证命令：

```powershell
pnpm check          # 前端 TypeScript / Vue 类型检查
pnpm lint           # oxlint 静态检查
pnpm verify:host    # 宿主检查与 Rust 测试
pnpm test:sdk       # 插件 SDK 测试
```

## 提交规范

1. 从最新主分支切出功能或修复分支，保持每次 PR 聚焦单一主题。
2. 代码改动尽量补充对应的单元测试或验收用例，并确保本地类型检查、Lint 和宿主测试通过。
3. 请勿提交个人密钥、签名证书、本机绝对路径日志、`artifacts/` 或 `debug-review/` 临时产物。
4. 新增或修改第三方依赖时，请确认其开源许可证与本项目的 **Apache-2.0** 协议兼容；如修改了 `vendor/` 下的上游代码，请同步更新 [vendor/README.md](vendor/README.md) 与 [NOTICE](NOTICE)。

## 版权与开源协议

向本仓库提交贡献，即表示你同意将你的原创修改按照根目录 [LICENSE](LICENSE) 中的 **Apache License 2.0** 协议进行许可，并保证贡献内容不侵犯任何第三方知识产权。
