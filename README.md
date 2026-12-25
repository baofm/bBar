<div align="center">

<img src="./assets/bbar.svg" alt="bBar 标志" width="96">

# bBar

**本地优先的启动器与插件平台**

用快捷键搜索应用、系统入口和插件工具；把常用操作留在一处，用键盘快速完成。

[![最新版本](https://img.shields.io/badge/版本-v0.3.7-238636)](https://github.com/baofm/bBar/releases/latest)
[![License](https://img.shields.io/badge/License-MIT-blue)](LICENSE)
![平台](https://img.shields.io/badge/平台-Windows%2011%20x64-0078D4)
![技术栈](https://img.shields.io/badge/Tauri-2-orange)

</div>

> 本项目灵感来源于 [uTools](https://www.u-tools.cn/) 等桌面效率启动器，是一款独立实现的本地优先启动器与插件平台，与 uTools 无官方关联，使用自有宿主架构与插件协议，不兼容其插件格式。当前稳定发行面向 Windows 11 x64。

当前源码分支已加入 macOS 适配，可在 Intel Mac 构建并运行隔离验收应用；Apple Silicon 交叉编译已通过，实机与正式签名发行验收仍待完成。功能支持范围见 [macOS 验收矩阵](docs/macOS验收矩阵.md)，本地构建见 [macOS 构建说明](docs/macos-build.md)。上面的发行版下载仍为 Windows 版本。

## 界面预览

<table>
  <tr>
    <td width="50%"><img src="docs/assets/readme/home.png" alt="bBar 搜索启动器界面" width="100%"></td>
    <td width="50%"><img src="docs/assets/readme/settings.png" alt="bBar 设置界面" width="100%"></td>
  </tr>
  <tr>
    <td align="center">搜索与应用启动</td>
    <td align="center">外观主题与窗口设置</td>
  </tr>
</table>

## bBar 能做什么

- **快速搜索与启动**：搜索已安装应用和当前系统的设置入口，支持拼音、别名、最近使用和固定项。使用方向键选择结果并按 Enter 执行。
- **把当前内容带入搜索**：可按设置在唤起时读取最近复制的文字、文件或图片；粘贴文件路径后可直接打开文件或定位文件夹。
- **常用桌面操作**：提供计算、截图、取色、系统动作、悬浮球和超级面板；超级面板可由鼠标或快捷键唤起，并按所选内容或窗口匹配功能。
- **安装和管理插件**：支持本地插件包与开发目录、权限审核、启停、日志、更新和版本回退；插件可在宿主面板运行，也可分离到独立窗口。
- **为插件作者提供开发套件**：包含 SDK、协议、命令行工具、七类模板、调试与自动重载能力。插件作者可以独立开发和打包，不必拉取宿主源码。
- **连接本机 AI 工具**：可启用本地 MCP 服务，让获准的插件工具供支持 MCP 的 AI Agent 调用；工具需由用户授权。
- **按习惯调整工作区**：提供深色与浅色主题、Windows 亚克力背景、macOS 原生磨砂背景、唤起快捷键、搜索行为和窗口偏好。
- **应用内更新**：从 GitHub Releases 检查新版，下载后校验签名，再安装并重启。

bBar 不要求登录，也不限制插件安装数量。宿主安装包不附带业务插件，插件由用户单独选择和安装。

设置和管理界面由随宿主发布的内置设置插件提供，按需打开，可分离为独立窗口。它随 bBar 一起更新，不可停用、卸载或用普通插件包替换；已有配置和插件数据仍由宿主管理。

## 下载与安装

从发布页下载最新的 Windows x64 安装程序，运行后按提示安装。安装程序在需要时可自动下载 WebView2 Runtime。

本地搜索、剪贴板等业务插件由独立插件仓库维护；安装宿主不会自动安装这些业务插件。

## 开始使用

1. 安装并启动 bBar。
2. 按默认快捷键 **Alt + Shift + Space** 唤起搜索面板。可在通用设置中修改快捷键；也可启用双击 Ctrl 或悬浮球等唤起方式。
3. 输入应用名称、拼音或别名，使用方向键选择并按 Enter 打开。搜索框获得焦点时，左右方向键也用于选择结果。
4. 点击搜索栏右侧的 bBar 图标进入设置和插件管理。
5. 从托盘左键点击可显示或隐藏面板；右键菜单提供“设置、显示、重启、退出”。

若复制的内容需要交给插件处理，可在通用设置中配置自动粘贴时效。插件安装入口位于“我的插件”，支持已打包插件和开发目录。

## 插件开发

插件使用自有 SDK 和协议，不要求使用某一种前端框架。开发套件、可运行示例和作者指南位于 `bbar-plugin-dev/` 子模块中。

插件开发套件提供 <code>text</code>、<code>files</code>、<code>http</code>、<code>native</code>、<code>node</code>、<code>vue</code> 和 <code>react</code> 模板；<code>node</code> 模板的插件后台运行在用户本机安装的 Node.js 22 或更高版本上。宿主安装包内提供独立的 <code>bbar-plugin.exe</code>，可用于创建、检查和打包插件。

<pre><code># 创建文本插件模板
bbar-plugin.exe create ../my-plugin --id dev.example.my-tool --name "我的工具" --template text

# 检查并打包
bbar-plugin.exe check ../my-plugin
bbar-plugin.exe pack ../my-plugin</code></pre>

完整内容见[插件作者文档](bbar-plugin-dev/docs/README.md)，SDK、窗口和扩展服务接口见 <code>bbar-plugin-dev/docs/</code>。

## 从源码运行

宿主源码仓库及其开发套件子模块：

<pre><code>git clone --recurse-submodules &lt;repository-url&gt;
cd bBar
pnpm install --frozen-lockfile
pnpm submodules:check
pnpm desktop</code></pre>

### 开发环境

- Windows 11 x64
- Node.js 与 pnpm（仓库使用 pnpm 锁文件）
- Rust stable，目标为 <code>x86_64-pc-windows-msvc</code>
- Visual Studio C++ 构建工具与 Windows SDK
- WebView2 Runtime

常用命令：

<pre><code>pnpm check                 # 前端类型检查
pnpm verify:host           # 宿主检查
pnpm test-host:build       # 构建隔离测试宿主
pnpm desktop               # 启动桌面开发版
pnpm desktop:build         # 构建 Release 安装包</code></pre>

完整环境说明见[开发环境文档](docs/开发环境.md)；发布流程见[应用更新与发布](docs/应用更新.md)。

macOS 使用 Xcode Command Line Tools 和相同的 Node/pnpm/Rust 工具链，可运行 `pnpm verify:macos` 验证独立 Debug app，使用 `pnpm desktop:build:macos --debug --unsigned` 构建本地 app/DMG。Mac 的插件 CLI 为 `bBar.app/Contents/Resources/bbar-plugin`。系统授权、未支持功能和发行门槛见 [macOS 验收矩阵](docs/macOS验收矩阵.md)。

## 仓库结构

| 路径 | 内容 |
| --- | --- |
| <code>src/</code> | Vue 界面与前端组件 |
| <code>builtin-plugins/settings/</code> | 内置设置插件的管理页面、控制器与独立构建配置 |
| <code>src-tauri/</code> | Tauri 宿主、Rust 服务、Windows/macOS 平台集成与安装配置 |
| <code>bbar-plugin-dev/</code> | 插件开发套件 Git 子模块：SDK、协议、CLI、模板、文档和示例 |
| <code>docs/</code> | 产品、架构、开发、验证与发行文档 |
| <code>scripts/</code>、<code>tests/</code> | 构建、发布、验证脚本及测试 |

业务插件在独立仓库维护，宿主不需要将业务插件仓库作为子模块拉取。三个仓库的职责和获取方式见[仓库与子模块说明](docs/仓库与子模块.md)。

## 技术栈

- **桌面宿主**：Tauri 2、Rust
- **界面**：Vue 3、TypeScript、Vite
- **本地数据**：SQLite
- **插件开发**：bBar SDK、公共协议库、独立命令行工具

## 文档入口

- [项目目录说明](docs/项目目录说明.md)
- [插件基座设计与验收](docs/插件基座设计定稿.md)
- [插件作者文档](bbar-plugin-dev/docs/README.md)
- [应用检查更新与发布](docs/应用更新.md)
- [0.3.7 中文发行说明](docs/releases/0.3.7.md)

## 开源协议与安全

- 本项目基于 [MIT License](LICENSE) 开源；第三方依赖与 `vendor/` 本地修补说明见 [NOTICE](NOTICE)。
- 参与贡献请阅读 [CONTRIBUTING.md](CONTRIBUTING.md)；安全漏洞报告方式见 [SECURITY.md](SECURITY.md)。
