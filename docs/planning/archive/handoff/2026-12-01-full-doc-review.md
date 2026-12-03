# 2026-12-01 正式版前长期维护文档全量复查

> 范围：除 `docs/planning/archive/` 外的根 `README.md`、`SECURITY.md`、`CONTRIBUTING.md` 与
> `docs/` 全部长期维护文档。方法：逐字通读并按主题分组核对代码、配置、脚本与工作流。本批次做
> 文档复查与表层清理，并在同一批次完成 `0.3.0` 切版本动作；不构建二进制、不提交。

## 覆盖与结论

- 用户与根文档：`README.md`、`SECURITY.md`、`CONTRIBUTING.md`、`docs/README.md`、
  `docs/user/stress-test-report.md` 已通读。根 README 的功能描述、运行环境与许可证口径与当前
  实现一致；`CONTRIBUTING.md` 与 `docs/README.md` 无需改动。
- 架构与指南：`docs/architecture/overview.md`、`ai-reading-guide.md`、`docs/guides/logging.md`
  逐条核对入口、事件契约、日志阈值与路由，均一致；`release-policy.md` 与 `platform.md` 有事实性
  错误，已修正。
- 模块文档：`library.md`、`authenticity.md` 与代码一致；`history-and-backup.md`、
  `pin-board.md` 各有一处旧轮次实测数字，已清除或改为不带数字的因果说明。
- 验证与规划：`validation.md`、`stress-test-evidence.md` 补齐 P1B 与 R7 的遗漏口径；
  `current-handoff.md`、`todo.md` 清掉已完成的文档复查事项与「布局修复已完成」痕迹。

## 已修改项与删除项

- `SECURITY.md`：受支持版本改为陈述式表达，私密报告渠道去掉第二人称与「维护者为你安排」口径；
  七日确认目标改为被动陈述。
- `docs/user/stress-test-report.md`：删掉「测试预期已更新、五档重跑确认」这类测试机制说明与
  `repository schema v6` 内部标识；8 GiB「每次改动平均多存数 MB」改为表中实测
  「之后所有改动合计 3.2 MB」；「写入期间校验照常返回」收窄为数据库级校验照常、内容级全库
  检查被明确拒绝；分支数 20 改为实测 21；删除指向测试目录、验证指南与归档的「复现测试」小节。
- `docs/guides/release-policy.md`：schema 登记说明补齐 beta.2 / rc.1 / 0.3.0 均沿用 v6，以
  `verify-metadata.mjs` 登记表为准；自动门槛列表补上元数据、许可、平台分支、无头门控与压力
  测试、依赖审计与 SBOM 的指路句，避免误读为只有五条；RUSTSEC-2026-0459 的 `rusqlite` 口径
  改为「修复版需升级到 0.41，项目当前固定 0.37」。
- `docs/guides/platform.md`：修正 `runs-on` 口径——`windows-ci.yml` 的 `validate` 与
  `release.yml` 构建作业为 `windows-latest`，`dependency-audit` 为 `ubuntu-latest`。
- `docs/modules/history-and-backup.md`：命令清单补 `get_last_repository_backup_run`；删除
  「1.28 GB 复检 2,020 ms、占 31%」这一旧轮次实测。
- `docs/modules/pin-board.md`：删除「一次仓库完整性扫描持锁 111 秒」旧轮次实测，保留长任务
  持锁的因果说明。
- `docs/guides/validation.md`、`docs/guides/stress-test-evidence.md`：P 组清单从
  「P1–P9 / 九项」改为「P1、P1B、P2–P9 / 十项」，取最小值的场景补上 P1B；命令表补 R7
  （损坏 head 上改动内容再提交，失败干净且旧节点仍拒绝恢复）；CI 覆盖表述收窄为九组便宜分组。
- `docs/planning/todo.md`、`current-handoff.md`：删除已完成的「逐字复查全部长期维护文档」
  待办与当前批次指针中的对应表述；删除「布局修复已完成」的历史痕迹。

## 刻意不改的基线

- `docs/planning/archive/plans/2026-10-22-0.4-artwork-database-upgrade-scheduling-and-identification.md`
  的 `0.3.0-beta.2` 基线，以及其中关于版本线与 schema 的历史锚点：升级 0.4 计划基线需要
  重新确认整份计划，不属于本次文档落后清理。
- `README.md` 徽章与 `docs/planning/` 的版本引用已在同批次的切版本动作中同步；压力测试证据中的
  被测版本字样保持不变。
- `docs/user/stress-test-report.md` 与 `stress-test-evidence.md` 中被测版本 `0.3.0-rc.1`、
  0.2.0 与 beta.1 的历史实测表是测试证据，不随当前版本字段升级。
- `authenticity.md` 中「候选版」与 c2pa 版本口径按既定基线保留。

## 发布元数据登记

`tools/release/verify-metadata.mjs` 的显式登记表已包含 `["0.3.0", "6"]`（既有未提交改动），
本次核对确认无需重复添加。`node tools/release/verify-metadata.mjs` 输出
`Release metadata verified: v0.3.0, com.lilith.artworks, schema v6`；`git diff --check` 无错误，
仅有 Git 对既有文件的 CRLF 替换提示。

## 交付边界

本批次未构建任何二进制、未运行 `npm run legal`、未改五处版本字段、未提交。旧仓库升级比对仍按
`todo.md` 的「0.3.0 正式版前」单独执行。
