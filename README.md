<p align="center">
  <strong>简体中文</strong> | <a href="./README.en-US.md">English</a> | <a href="./README.ja-JP.md">日本語</a>
</p>

# Lilith Artworks

<p align="center">
  <img src=".github/assets/icon.png" alt="Lilith Artworks 图标" width="96" />
</p>

<h1 align="center">Lilith Artworks</h1>

<p align="center">集成、轻量、完全本地的个人平面美术作品、版本与素材管理工具</p>

<p align="center">
  <img src="https://img.shields.io/badge/version-0.4.0--beta.1-0969da" alt="version" />
  <img src="https://img.shields.io/badge/status-dev-orange" alt="status" />
  <img src="https://img.shields.io/badge/system-Windows-0078d4" alt="system" />
  <img src="https://img.shields.io/badge/license-GPL--3.0--only-1a7f37" alt="license" />
</p>

<p align="center">
  <img src=".github/assets/demo.png" alt="Lilith Artworks 主界面：左侧为作品库，右侧为作品「创作 1」的版本历史时间轴" width="880" />
</p>

## 主要功能

### 作品库

作品是软件里的基本单位，版本树、历史、素材和发布记录都挂在作品下面。作品按文件夹存放，支持改名、移动、排序、搜索、回收站等功能。作品数据也可以放在仓库文件夹之外：作品树的右键菜单可从外部文件夹导入作品，离线作品单独标记，更换机器后可在外置作品管理页重新定位。仓库本身就是一个普通文件夹，可以随时更换位置或者整仓库移动/拷贝。启动时先进入开始界面：它探测仓库版本与可读性，新建或更换仓库都在这里完成，旧仓库也只在这里经确认后升级。

### 版本管理

软件的核心部分，工作文件（PSD、CLIP 等，支持任意格式）每次改动后都能备份，备份用分块算法只存和上一版不同的内容，所以除了第一份快照，后面每次多占的空间通常很小。任意版本都能拉出分支，分支交叉形成版本树，各分支可以同时继续备份。每条分支可单独设置自动备份的间隔与检查方式。每次备份会自动抽一张画面缩略图，版本列表就可以快速查看和比对缩略图，不用导出原文件。

### 素材板

每个作品可以建多张画板，按类别把参考图集中到一张画布上。画布里的图片可以移动、缩放、旋转、排列和分层，直接用画笔、箭头、矩形等工具在图上标注，也能加文字。整理完可以单张导出或整板导出成 PNG。

### 发布与认证

成品图可以嵌入 C2PA 作品信息和 TrustMark 不可见水印，发布前能先预览效果、估算体积，正式签名还可以带时间戳。反过来，软件也能识别一张图片里的这些信息，如果信息是本软件写的，还能自动找到对应的作品和分支。

### 界面语言

界面提供简体中文、English 与 日本語 三套文案。设置的「外观」里可以跟随系统语言，也可以固定其中一种；切换后主窗口、错误提示、进度说明与托盘菜单同时生效，无需重启。

## 使用声明

> 本项目由作者在个人生产环境中长期使用，作者会尽力保证安全可靠。但项目还在初期，可能存在缺陷或稳定性问题，无法保证在所有场景下正常运行。作者不对可能造成的数据损失负责，因此本软件目前不适合作为作品数据的唯一副本。

旧版本仓库不会在打开时被静默改写：开始界面显示当前版本与目标版本，确认后在仓库内的升级临时副本文件夹里构建新版本，成功才替换，失败可回退到原仓库。全部作品成功时自动提交；有作品迁移失败时停在决策点，只能二选一——回退，或继续并放弃这些作品的版本历史（图片与成品文件保留）。升级成功后旧版软件不能再打开该仓库，也不提供降级。**备份应在升级前完成。**

### 可靠性

针对强杀进程、长操作取消、超大文件、并发写入、磁盘写满等情况跑过自动化测试，[结论和实测数字见报告](docs/user/stress-test-report.md)（2026-12-18 在当前版本上全量复跑，含 8 GiB 超大文件档）。

### 运行环境

- Windows + WebView2（系统自带）。
- 素材板需要支持 WebGPU 和 BC7 纹理压缩的图形适配器；没有可用适配器时，其余功能照常使用，素材板会显示不可用说明。

## 开发与构建

- Windows + Node.js 24 + 稳定版 Rust 工具链 + Microsoft C++ 生成工具 + WebView2。
- `npm ci` 安装依赖，`npm run tauri -- dev` 启动应用。详见 [CONTRIBUTING.md](CONTRIBUTING.md)。

## 文档

完整索引见 [docs/README.md](docs/README.md)：[可靠性报告](docs/user/stress-test-report.md)、[安全策略](SECURITY.md)、[变更日志](CHANGELOG.md)、[系统架构](docs/architecture/overview.md)、[AI 阅读引导](docs/architecture/ai-reading-guide.md)。

## 许可证

项目贡献者创作的代码以 [GNU General Public License v3.0 only](LICENSE) 发布。分发完整应用时，需要同时满足 GPL-3.0-only 和随包第三方材料各自适用的许可与告知义务。

- 第三方软件保留各自版权和许可条款；人工维护的主要组件摘要见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)，完整的随包第三方许可清单由发行流程生成并随安装包交付（仓库内为 `licenses/THIRD_PARTY_LICENSES.html`）。
- 随包分发的 **Adobe TrustMark 模型**（`src-tauri/resources/models/`）沿用 Adobe 提供的 MIT License；原始许可文本见 [`src-tauri/resources/models/LICENSE`](src-tauri/resources/models/LICENSE)。
