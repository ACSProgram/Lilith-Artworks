# 三语文案整表重写与日文接入（2026-12-19）

承接 `plans/2026-12-18-multilingual-support.md` 的阶段四之后，本轮把已有两套文案按新的中文
规范整表重写，并把日文作为第三个目标语言接入。当前有效规则已并入 `docs/guides/i18n.md`、
`docs/guides/i18n-zh.md` 与 `docs/guides/i18n-ja.md`，这里只留实施范围与验证结论。

## 范围

- **语言登记制**：语言清单从「写死一对」改成每侧一处登记（Rust `Locale::ALL`、前端
  `UI_LOCALES`、守门脚本 `LANGUAGES`、`locales/<tag>/` 目录），`check-i18n.mjs` 比对四处与
  `PLURAL_LANGUAGES` / `has_plural_variants` / `PLURAL_LOCALES` 的一致性；查表目录收敛为
  `catalog::Catalog` 与 `messageCatalog` 两个构造点，兜底链与复数判定不再各处重写。
- **文案**：中文按 `docs/guides/i18n-zh.md` 重写 710 条，英文跟随改写 508 条，日文新写 2349
  个值；三语各新增 10 个 key（`common.label.auto-backup-title` /
  `manual-commit-title` / `default-branch-title`、`settings.general.language-ja-jp`、
  `settings.repository.storage-format-v2`、`history.inspector.chunk-file-format`、
  `history.node.branch-head`、`history.node.chunk-size`、
  `authenticity.publication.encoder-sha256` / `decoder-sha256`）。实现名词（存储块、数据库
  附属文件、维护占用、升级临时副本等）退出界面，清理原因逐条写明被删文件。
- **日文**：按 `docs/guides/i18n-ja.md` 的 Clip Studio Paint / Photoshop 惯例落地，并补
  `html[lang|="ja"]` 字体顺序；`ja-JP` 进入设置页语言下拉。
- **机器生成标题**：空备注提交写入的节点标题、重置历史与就地新建作品的分支标题改为按写入
  时的界面语言渲染（`common.label.*`）；存量行不迁移、显示端不改写，测试与无界面上下文走
  固定源语言的便捷入口。
- **组件内联文案**：存储块体积与格式徽章、分支最新节点徽章、编码/解码模型 SHA-256 标签、
  存储格式芯片进入文案表；`check-i18n.mjs` 增加源语言风格守门（术语黑名单、`库内`/`库外`、
  口语语域、保留清单外的拉丁词、标点配对）与 JSX 文本 / `aria-label` / `title` /
  `placeholder` / `alt` 的内联英文扫描，只留标识符清单与按文件登记的法律文本两条放行路径。
- **文档**：新增 `docs/guides/i18n-zh.md`（中文句式、标点与三语术语主表）与
  `docs/guides/i18n-ja.md`（日文用词、字形与字体）；`docs/guides/i18n.md` 补语言登记表、
  渲染规则的目录视图、「机器生成数据的语言」「加一门语言」清单；`AGENTS.md`、阅读指南、
  `README.md`、`docs/README.md`、`docs/user/` 与 `docs/planning/todo.md` 同步。

## 验证

- `node tools/ci/check-i18n.mjs --self-test`、`node tools/ci/check-i18n.mjs`
  （zh-CN 2349、en-US 2507、ja-JP 2349 个 key）通过。
- `npx tsc --noEmit` 通过；`npm test` 78 个文件、672 项通过。
- `cargo fmt --check`、`cargo check --features headless --all-targets` 通过；
  `cargo test --features headless --lib` 752 通过、2 忽略。首轮跑出 43 项失败，全部是单元测试
  里仍断言旧中文措辞（`受管条目`、`设备命名空间`、`叶节点`、`外键完整性检查失败`、`staging=`
  等），已随文案改动逐条改成新措辞，断言强度不变。

## 未覆盖

- 目标语言界面的长度与折行只做过静态守门，没有人工走查；机器生成标题在英文、日文界面下
  落库后的显示也未人工确认。两项都登记在 `docs/planning/todo.md`。
- 文案只治术语与语域，没有压长度（中文说明句均长改写前后同为 21.7 字）。
- 内部诊断文案（`backup/chunk_file/`、`format/container.rs`、无头 CLI 说明）仍是中文。
