# 现行维护者决策去向索引

本文件收拢从 `docs/planning/todo.md` 表层清出的维护者决策，只记录日期与现行归属；细节由对应的
长期文档或计划维护，本文件不复制其正文。

- 2026-10-18 分支模型：`main` 固定为 0.2 发布线，`dev` 为 0.3 开发线。**已被 2026-12-01 条目
  取代**；现行口径见 `docs/guides/release-policy.md`；过程记录见
  `docs/planning/archive/handoff/2026-10-18.md`。
- 2026-10-22 0.3 版本线：公开的最新版本为 `v0.3.0-beta.1`，alpha1–alpha6 未打标签。**0.3 已收口
  于 `0.3.0`，版本线与当前状态以 2026-12-01 条目为准**；逐批范围与落实口径见
  `docs/planning/archive/handoff/` 下 2026-10-18 至 2026-10-25 的日志。
- 2026-10-20 缩略图格式扩展只做第一批：`.sai2`、`.procreate` 与无魔数的 `.tga` 已实施；
  kra/krz、ora、cbz、ooxml、odf、blend、svg、exr/hdr/qoi/ff/pnm 暂不做，不引入 Windows Shell
  缩略图接口。现行实现边界见 `docs/modules/history-and-backup.md`；依据见
  `docs/planning/archive/plans/2026-10-20-thumbnail-format-expansion.md`。
- 2026-10-22 作品独立数据库、显式仓库升级、控制总线按作品并行与识别页独立化列入 0.4：正文见
  `docs/planning/archive/plans/2026-10-22-0.4-artwork-database-upgrade-scheduling-and-identification.md`。
- 2026-12-01 0.4 范围与分支模型：保持 `0.4.0-alpha.1`（批 1–6）与 `alpha.2`（批 7–9）
  两段交付；素材板文字粗体/斜体/下划线并入 v7 建表、交互在批 9；旧根库按自检通过后
  自动删除；`main` 停在 `v0.3.0` 作为 0.3 修正线、`dev` 为 0.4 开发线。正文见 0.4 计划
  §0.2，发布口径见 `docs/guides/release-policy.md`，过程记录见
  `docs/planning/archive/records/2026-12-01-0.3.0-release-and-0.4-baseline.md`。
- 2026-11-04 C2PA 验证口径：`c2pa 0.91.10` 的信任模型与 0.90 及更早清单的只读兼容见
  `docs/modules/authenticity.md`。
- 签名约束：Authenticode 证书不可用时允许未签名发布，并在发布说明中披露未签名状态与 SmartScreen
  影响；见 `docs/guides/release-policy.md`。

更早的决策及依据见 `docs/planning/archive/handoff/` 下对应日期文档；已随批次落地并被模块文档吸收
的实现口径不再重复，现行契约以 `docs/modules/` 与 `docs/architecture/` 为准。
