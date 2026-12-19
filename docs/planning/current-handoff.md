# 当前任务交接

更新时间：2026-12-19

本文件只记录**当前状况**：当前版本、基线、下一步与未完成事项的指针。整批实施与验证记录已
归入 `archive/`，未完成事项只写 `todo.md`。规则见文末「文档约束」。

## 当前版本

`dev` 已切 `0.4.0-beta.1` 并打上标签 `v0.4.0-beta.1` → `66316ca`；五处版本字段、
`CHANGELOG.md` 带日期小节、`verify-metadata.mjs` 的版本→schema 登记（v7）与 README 版本
badge 已同步。标签之后已有 7 个未发布提交（三语登记、文案重写、英文/日文 README 与
beta.2 i18n 收口；收口计划与验证记录归档在
`archive/plans/2026-12-19-beta2-unreleased-i18n-review.md`）。缺陷修复与架构收口 / 重复消除
两部分的实施记录见 `archive/records/2026-12-04-0.4-alpha4-closeout.md` 与
`archive/plans/2026-12-04-0.4-architecture-consolidation.md`。

## 下一步

1. **补验收缺口**：按 `todo.md` 的「0.4 验收待补」补齐；人工验收与压力测试仍只在维护者安排时
   执行，口径见 `docs/guides/validation.md`。修复缺陷与切版本不等于验收通过。
2. **切版本与标签决定**：`0.4.0-beta.1` 标签已指向 `66316ca`；下一版（`0.4.0-beta.2` 或其它
   版本号）的切分、提交与标签由维护者单独决定。标签必须指向包含该版本切分、文档同步且
   Windows CI 通过的提交；推送前先在本机运行 `npm run ci:local` 并通过
   （`docs/guides/release-policy.md` 的「自动门槛」）。
3. 0.3 线只接受修正：`main` 停在 `v0.3.0`；0.4 改动全部进 `dev`。
4. 版本号按实际切分确定，不预先固定 alpha / beta / rc 的数量或后续版本序列；候选版本不是正式版。
5. **文案口径**：唯一来源是 `docs/guides/i18n-zh.md`（中文句式、标点与三语术语主表），日文
   特有口径见 `docs/guides/i18n-ja.md`；界面语域是书面中性（指示代词用「该 / 此」，未完成态用
   「尚未 / 未」，不出现语气词与第二人称），`check-i18n.mjs` 的源语言风格检查与组件内联英文
   扫描会拦回旧写法。机器生成标题按 `docs/guides/i18n.md` 的「机器生成数据的语言」处理：写入时
   按当时界面语言落译文，**不为本地化迁移历史数据，也不在显示端反查映射**。目标语言的界面人工
   复核未做，见 `todo.md`。

## 当前基线

- 分支模型：`main` = 0.3 发布线（停在 `v0.3.0` → `01d7c12`，只接 0.3 线修正）；`dev` =
  0.4 开发线，从 `01d7c12` 继续。
- 版本：五处版本字段为 `0.4.0-beta.1`；最新标签是 `v0.4.0-beta.1` → `66316ca`，`dev` 在
  标签后有未发布的本地化提交。已切版本都对应 repository schema v7；
  批 10–12 与 alpha.4、beta.1 不新增表或列，`artworks.storage_root` 与根队列
  `external_directory` 仍用 v7 预留位。
- repository schema v7（每作品一库；0.3.0 基线是 v6，v4 → v5 随 0.3 alpha3、v5 → v6 随
  0.3 alpha5 落地）。GUI 自批 5 起按 v7 打开，旧仓库经开始界面显式升级；高于当前版本的
  仓库由旧程序直接拒绝。
- 0.3 的对比基线仍在 `archive/records/2026-10-18-0.3-baseline.md`（0.2 → 0.3.0-beta.1 的
  对比报告）；长期回归对照用 `stress_bench`。
- 性能现状：0.4 的仓库级性能回退已修复，按阶段 1–6 收口（记录归档在
  `archive/plans/2026-12-05-0.4-performance-remediation.md`）。2026-12-18 在 `0.4.0-beta.1` 的
  release 无头构建上完成全量复跑（含 8 GiB `manual` 档）：便宜九组 51/51、`stress_scale` 5/5
  （D3 创建 400 个作品 40.0 s）、`stress_bench` 严格门 10/10（P4 52.9 ms、P6 52.9 ms、
  P7 31.4 ms、P1 提交 69.0 ms）、`stress_authenticity` `extreme` 5/5、`stress_large` 五档各
  10/10；`tests/perf-baseline.json` 的 release 档沿用 2026-12-06 记录，本轮未刷新。
- 运行要求：Windows + WebView2；素材板另需支持 WebGPU 与 BC7 纹理压缩的图形适配器（见
  `README.md` 的「运行环境」）。
- 签名：Authenticode 证书当前不可用，按发行政策走未签名发布并在发布说明中披露 SmartScreen
  影响；签名相关的人工门槛项暂无法执行。
- 平台层：`src-tauri/src/platform/` 是产品代码里平台分支的唯一入口（路径表示、文件管理器、
  剪贴板、进程信息），业务文件不写 `cfg` 分支，由 Windows CI 的 grep 检查把关；规则、例外登记表
  与「加平台清单」见 `docs/guides/platform.md`。这不等于已经支持 macOS。
- 多语言：界面与托盘支持简体中文、English 与 日本語（默认跟随系统，设置里可切换），文案表在
  `locales/`，规则见 `docs/guides/i18n.md`；根 README 以中文为母本，另有英文与日文译本；
  错误、进度、报表、存储块/容器诊断与无头 CLI 文案统一走同一套三语 catalog，剩余多语言后续
  项（默认标题数据库语言标记、语言包生成器、持久化 key 别名、系统语言热切换监听、全量页面
  截图基线等）、`docs/user/` 用户报告与安装器的本地化、英文与日文界面人工复核均登记在
  `todo.md`。
- 项目定位：平面美术个人项目的资源、版本管理与发布工具。领域模块为 Library（作品树）、
  History/Backup（分支与增量历史）、Authenticity（成品与 C2PA/TrustMark）、Pin-board（素材板）。

## 文档约束

- 当前功能契约以 `docs/architecture/`、`docs/modules/` 与 `docs/guides/` 为准。
- **表层文档只保留当前状况、未完成事项与规划**：本文件与 `todo.md` 不累积历史——已完成批次、
  已通过的人工验收、被替代的计划与其他历史增量一律移入 `docs/planning/archive/`，并同步更新
  `docs/planning/archive/README.md` 的索引。
- 未完成事项只写入 `docs/planning/todo.md`；某项通过并归档后，同时从 `todo.md` 的待办/待验收
  段落与本文件中删除，不在表层留下“已通过”的痕迹。
- 历史增量的详细记录归 `archive/` 下对应日期的日志；版本、标签、人工门槛与产物口径归
  `docs/guides/release-policy.md`。
