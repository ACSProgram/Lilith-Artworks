# 0.4.0-beta.2 未发布改动审查报告：字符去耦合、统一文案与多语言

- 审查日期：2026-12-19
- 审查范围：`v0.4.0-beta.1..HEAD (aa786b2)`，即 beta.1 以来的 6 个提交
  （`0ade893` 错误契约、`555a746` 进度与报表文本、`1a21b9b` 前端文案抽取、`fe82871` 双语界面、
  `20128b7` 文案整表重写与日文接入、`aa786b2` README 英日译本），共 312 个文件、+26339/-6997。
- 约束遵守：只读审查，未改动任何受版本控制的文件，未切版本号，未提交。本报告自身是未跟踪的新文件。
- 版本字段：`package.json` / `tauri.conf.json` 未变；`src-tauri/Cargo.toml` 只多了 `windows-sys` 的
  `Win32_Globalization` feature，版本号确未切。
- 执行的只读检查：`node tools/ci/gen-i18n-keys.mjs --check`、`node tools/ci/check-i18n.mjs`、
  `node tools/ci/check-i18n.mjs --self-test`，三项均通过，未报未使用 key。未运行 cargo / npm 全量测试。
- 版本：初版为脚本化广度扫描 + 核心文件精读；同日按维护者要求做了第二轮复核：拆解 26,339 新增行的
  构成，对错误分类迁移做 965 个构造点全量比对，复核 JSX 表达式与 `.ts` 字面量、错误消息直出点、
  跨端渲染深度语义，并修正/补充了初版的结论（见下文标注「复核新增」「复核修正」）。

## 〇、改动量构成与两轮审查说明

**为什么第一次出结论快。** 26,339 新增行里真正需要逐行读的逻辑没有看起来那么多：

| 类别 | 文件数 | 新增 | 删除 | 性质 |
|---|---:|---:|---:|---|
| `locales/*.json` 文案表 | 27 | 7,259 | 0 | 三语 JSON 数据 |
| `src-tauri/src/i18n/keys.rs` | 1 | 1,904 | 0 | 生成代码 |
| `docs/*.md` | 19 | 1,902 | 457 | 文档 |
| `tools/ci/*` | 3 | 2,223 | 2 | 守门脚本（其中 `check-i18n.mjs` 2,040 行） |
| `src/shared/i18n/*` | 8 | 1,317 | 0 | i18n 运行时与新测试（`catalogSmoke.test.tsx` 421 行） |
| `locales/render-vectors.json` | 1 | 164 | 0 | 对拍向量 |
| Rust 源码（非 i18n 核心） | 133 | 9,399 | 5,068 | 绝大多数是 `Err("…".into())` → `AppError::*(keys::…)` 的机械转换 |
| 前端源码 | 85 | 1,622 | 1,327 | 绝大多数是中文 JSX/属性 → `t("…")` 的机械替换 |
| 测试/压力测试 | 28 | 263 | 141 | 断言措辞与阶段 id 同步 |
| README / CHANGELOG / AGENTS | 5 | 276 | 1 | 文档 |
| 其它 | 2 | 10 | 1 | 配置 |

即约 1.5 万新增行是文案数据、生成代码、文档、守门脚本和 i18n 自身测试；剩余约 1.1 万行是对 133 个
Rust 文件、85 个前端文件的机械改写。第一轮用脚本做全量模式扫描（中文字面量、`.contains("中文")`、
测试断言、文案表 key 统计、`AppError::*` 构造点等）拿精确计数，再精读核心契约文件
（`error.rs`、`command_runtime/error.rs`、`i18n/*`、`shared/i18n/*`、`check-i18n.mjs` 关键段），
因此很快。**这不等于逐行读完了所有业务 diff**，所以第二轮补了下面这些更深的核对：

1. **提交体量与结构**：6 个提交分别改了 160 / 96 / 106 / 132 / 101 / 7 个文件，功能面最大的
   `0ade893` 是 160 文件 +11,785；但单个行为面的新逻辑很少，都是契约迁移带来的机械面。
2. **错误分类迁移全量比对**：抽取全部 965 个 `AppError::*(keys::…)` 构造点，把中文表值代回旧
   `classify_legacy` 启发式，与新的 `ErrorCode`（code / kind / retryable）逐点对比。差异基本是
   **新 typed 分类修正了旧关键词启发式的误判**（例如仓库锁/写入占用旧版因文案不含关键词落到
   Internal、现在正确归 Busy 且 `retryable=true`；`「已取消」`的取消类只保留真正取消）。没有发现
   「原本可重试的 io 错误被归成不可重试 internal」一类的退化；前端只按 `settings_conflict`、
   `repository_busy` 两个 code 做分支，这两个产生点都在。
3. **复核修正（初版误报）**：初版 P3 说 `<T>` 插槽分支嵌套深度比 Rust 少一层——错了。Rust
   `render_in_depth` 用当前 `depth`（顶层 3）回调 `resolve_nested_param` 再以 `depth-1` 渲染；
   `T` 的 `resolveParam` 直接以 `MAX_NESTED_PARAM_DEPTH - 1`（2）渲染嵌套层，与普通路径第一层
   嵌套完全等价，已从问题清单删除。
4. **复核新增**：用更严格的扫描复查 JSX 表达式子节点与 `.ts` 常量，发现 `LibraryViews.tsx:32`
   硬编码英文 `"Artwork"`；复查 `.message` 直出，发现 `useArtworkSummary.ts:8` 与
   `LibraryModule.tsx:275` 绕过 `errorMessage()` 直接显示后端中文兼容文案。同时确认这类漏网
   恰好落在守门脚本的盲区里（见 P2-2 与 P1-2 第 7-9 条）。
5. **确认文档承诺与实现差距**：`i18n.md:140-144`、`todo.md` 的「组件内联的英文字面量由
   `check-i18n.mjs` 直接拦」被第 4 条的漏网反例证伪；`current-handoff.md` 的标签状态行仍是旧说法。

## 一、总体结论

**架构方向合理，不需要推翻。** 核心骨架是清楚的：`locales/<locale>/*.json` 是唯一文案源，Rust 用
`include_str!` 内嵌、前端直接 import；Rust 侧用 `UiText`（key + 参数）贯穿错误、进度、DTO 与持久化，
`AppError`/`ErrorCode` 与命令层 `CommandError` 把「分类」和「文案」拆开；语言解析只在 Rust
`resolve_locale` 一处，设置快照的 `resolvedLocale` 同时喂给界面与托盘；跨端渲染规则有
`locales/render-vectors.json` 对拍；`check-i18n.mjs` 接入本地与 Windows CI。运行期没有引入新依赖，
也没有为了 i18n 做重框架，尺度基本合适。

但有三个问题建议在 beta.2 切版本前处理：

1. **错误 key 大量是自动编号的 `msg-N`，参数名大量是 `{value}`/`{value2}`**（`errors.json` 935 个 key
   里 454 个是 `msg-N`，88 个 key 含位置化参数）。其中一部分会**持久化进数据库**（分支失败记录
   `branches.last_error`、节点校验失败 `history_nodes.verify_error`）。这类 key 的标识绑在「源码函数名 +
   消息序号」上，一旦函数改名或增删消息，旧行会去查一个不存在的 key，界面会直接显示原始 key 字符串。
   **beta.1 里还没有这套 keyed 持久化，现在是零迁移成本重命名的唯一窗口。**
2. **仍有几处用户可见的中文或错语言文案漏网，且 `todo.md`、架构文档没有登记**：TrustMark 模型
   缺失/损坏提示、C2PA 旧格式清单的校验说明与 note、自动备份失败通知里按源语言字符串化的嵌套错误、
   非 Windows 分支的仓库数据库替换失败文案、素材板导出默认文件名「素材板.png」；复核又补出三处
   前端问题——`LibraryViews.tsx:32` 在中文/日文界面显示硬编码英文 `Artwork`，
   `useArtworkSummary.ts:8` 与 `LibraryModule.tsx:275` 绕过 `errorMessage()` 直接把后端中文兼容
   文案显示到界面。它们都没被 `check-i18n.mjs` 拦住，因为前端英文扫描不看 JSX 表达式子节点；
   CHANGELOG 里「English screens no longer show Chinese fragments」因此是过度承诺。
3. **测试确实还有明显的文案耦合**（你的直觉是对的）：Rust 测试有 400 行断言类代码直接匹配中文字面量，
   分布在 52 个文件；前端 17 / 78 个测试文件里有 121 处用中文文案做元素定位。文案重写那次提交首轮跑出
   43 项测试失败，全部是断言旧措辞，已逐条改断言——这正是耦合的代价。**建议本轮（beta.2）把测试字符耦合全量收口**：Rust 52 个文件的领域测试改为断言 `ErrorCode` / `UiText` key；前端 17 个文件 121 处中文定位迁移到 role / `aria-*` / `data-testid` / `t("key")`；只有 i18n 层测试保留精确译文字符串，作为文案快照。

## 二、做得对、值得保留的部分

- **单一文案源**：Rust 与前端读同一批 JSON，没有中间导出格式；`keys.rs` 由
  `gen-i18n-keys.mjs` 生成并有 `--check` 守门，key 拼写错误在编译期暴露。
- **持久化兼容**：`i18n:v1:` 前缀 + `Legacy(String)` 回落，坏 JSON 不丢原文；旧明文行继续原样显示，
  没做迁移和显示端反查，与计划口径一致。
- **语言解析单点**：`resolve_locale(preference, system_tag)` 只在 Rust；前端不读
  `navigator.language`；托盘与设置快照共用 `resolved_locale()`；首帧用无文字的 `StartupBlank` 等快照，
  避免先中文再闪成英文。
- **跨端规则一致**：`Catalog`（Rust）与 `messageCatalog`/`renderMessage`（前端）共用
  `render-vectors.json`，覆盖 zh/en/ja、缺失参数、缺失 key 回退、复数选择、嵌套参数。
- **逻辑不再依赖中文**：我全量扫了 Rust 生产代码与前端生产代码，按中文子串做分类/判断的写法只剩测试
  模块；命令错误的结构化字段（`code` / `kind` / `retryable` / `text`）在前端归一化时保留了下来。
- **文案表机械约束到位**：占位符、复数成对、目标语言缺 key、zh 禁用复数、zh 风格规则、前端内联中文与
  英文扫描，都有自测；这次 RTL 之外的 `catalogSmoke.test.tsx` 用三语真实渲染关键页面，能在英文/日文
  缺 key 时先于人工走查失败。
- **订阅关系正确**：用到 `translateUiText()` 的组件都同时用了 `useT()` / `useLocale()`（逐个核对过
  `RepositoryStoragePanel`、`RepositoryWriteBanner`、`SettingsOperationProgress`、
  `repositoryWriteState`、`useSettingsController`、`App.tsx` 等）；非组件回调里的全局 `t()` 只用于
  事件发生时的提示，读取的是当时的 store 快照，行为正确。
- **CI 接线完整**：`.github/workflows/windows-ci.yml` 与 `tools/ci/local-ci.mjs` 都有
  `gen-i18n-keys --check`、`check-i18n`、`check-i18n --self-test` 三步。

## 三、问题清单

### P1（必要项，一次批量处理）

#### P1-1 非语义的 `msg-N` key 与 `{value}` 位置化参数

现状与证据：

- `locales/zh-CN/errors.json` 共 935 个 key，其中 **454 个（约 49%）** 以 `.msg-2` / `.msg-3` …
  `.msg-14` 结尾，按「源码函数名 → 同函数内第 N 条消息」编号。例如
  `errors.app.settings.model.validate-settings.msg-2` … `msg-11`、
  `errors.backup.repository-backup.create-repository-backup.msg-10`、
  `errors.backup.repository-backup.collect-files.msg-4`。
- 同名函数的首条消息没有编号，直接叫 `…validate-settings`、`…write-json-atomic`，所以同一个函数内
  两种命名风格并存。
- 88 个 key 的占位符是 `{value}` / `{value2}` / `{other}` 这类位置名，例如
  `errors.lib.load-runtime-icons.msg-5` = 「无法解码 {value}×{value2} 图标帧：{error}」，
  代码里传的是 `with_param("value", width).with_param("value2", height)`；
  `errors.backup.repository-backup.create-repository-backup.msg-9` 用 `{value}` 和 `{value2}`
  分别装「作品名」和「原因」；`errors.authenticity.state.begin-operation.msg-2` 的 `{value}` 是
  `operation.label`（本身还是一段嵌套 `UiText`）。
- 还有复用不匹配：`settings/model.rs` 的 `write_json_atomic` 在父目录缺失时复用了
  `keys::errors::app::settings::commands::OPEN_SETTINGS_DIRECTORY`（「设置文件路径无效」），
  同一个函数里的其它消息则叫 `write_json_atomic::MSG_2…6`。

影响：

- **持久化 key 脆弱（真正会出问题的点）**：`history/schedule_repository.rs:187` 用
  `encode_stored(error.text())` 写 `branches.last_error`，`history/verification_repository.rs:478`
  写 `history_nodes.verify_error`。分支失败的错误来自 `backup::worker` →
  `backup::repository_backup`，而 `errors.backup.repository-backup.*` 的 76 个 key 里有 **52 个是
  `msg-N`**。以后把 `create_repository_backup` 拆个函数、改名，或在中间插一条错误，key 字符串就变了；
  `catalog::text` 查不到 key 时兜底返回 key 本身（`catalog.rs:309-313`），旧库的界面会直接出现
  `errors.backup.repository-backup.xxx.msg-10` 这样的内部字符串。序号本身也不稳定：删掉第 2 条，后面
  全部重编号，语义被错配到别的 key 上，审查时很难发现。
- **译者无上下文**：只看到 `msg-10` 和 `{value2}`，不知道它在句子里是「文件」「作品」还是「路径」；
  对语序需要重排的语言（英文已出现，日文下一门语言未必是 SOV 万能）无法用命名把语法角色写清。
- **命名规则失守**：计划文档写的是「语义化 key」，守门脚本只校验小写短横线格式，`msg-2` 和 `value2`
  都能通过。

建议：

1. **只做「持久化命名空间」的语义化**：至少把 `errors.backup.repository-backup.*` 中会被
   `last_error` / `verify_error` / 升级失败原因存储的 key 改成语义名（如 `…create-repository-backup.artwork-copy-failed`），
   参数改成 `width` / `height` / `artwork` / `path` / `reason` 这类有含义的名字。因为 `v0.4.0-beta.1`
   的代码里还没有 `i18n:v1:` 持久化，这一步不需要任何迁移或别名。
2. **给 `check-i18n.mjs` 加两条规则**：禁止新增 `\.msg-\d+$` 的 key 与 `\{(value|value2|value3)\}`
   的占位符（可先放行存量名单，逐步清）；顺带检查一下「一个 key 同时出现函数名与 `msg-N` 编号」的
   混合模式。
3. 其余 454 条 `msg-N` 与位置化参数按第五节计划在本轮一次性全部语义化，不再分批，也不留存量豁免。

#### P1-2 漏网的用户可见中文文案

这些不在 `todo.md` 的 P2 清单里（该清单只列了 `backup/chunk_file/`、`format/container.rs`、
`ChainFailure.detail`、`headless.rs`），但都会或可能会显示在英文 / 日文界面上：

| # | 位置 | 现状 | 会怎样到达界面 | 建议 |
|---|---|---|---|---|
| 1 | `src-tauri/src/authenticity/state.rs:174-194`（`inspect_models`），经 `state.rs:116-119` 的 `with_engine` 用 `anyhow::Error::msg(error.to_owned())` 返回 | 4 条中文：缺少 `encoder_Q.onnx` / `decoder_Q.onnx`、模型「已被替换或损坏…」 | 发起识别/发布/水印操作时 `AuthenticityError::Other` → 命令错误 `text` 是 Legacy 字符串 → 原样显示 | 在 `errors.authenticity.state.*`（或 `errors.authenticity.models.*`）建 4 个语义 key，`ModelStatus.error` 改存 `Option<UiKey>` 或 `Option<UiText>`，`with_engine` 直接返回 keyed 错误；`state.rs:244` 的测试同步改断言 key / code |
| 2 | `src-tauri/src/authenticity/c2pa.rs:381-408`（`legacy_summary`） | `validationStatus[0].explanation` 是中文「旧版清单格式（软绑定为 CBOR 文本串）……」；`manifest_json.note` 也是中文 | `IdentificationView.tsx:87` 直接渲染 `item.explanation`；`note` 在原始清单 JSON 区展示 | `explanation` 改为 `UiText` 或前端用固定 `code`（`lilith.legacy_format`）映射到文案；`note` 同样处理，或明确它是数据并改英文 |
| 3 | `src-tauri/src/backup/scheduler.rs:501-508` | 自动备份失败包装句 `AUTOMATIC_BACKUP_FAILED` 的 `{error}` 参数传的是 `error.to_string()`，即 `AutomaticBackupError` 的源语言 `Display` | 英文 / 日文界面下自动备份失败通知里夹一段中文底层原因 | `AutomaticBackupError::Failed` 里保留底层 `UiText`（或 `AppError`），改用 `.with_text_param("error", …)`；这一条已被 `docs/architecture/overview.md:269-272` 标为已知债务，但 CHANGELOG 的说法是「不再出现中文片段」，二者口径要统一 |
| 4 | `src-tauri/src/platform/file.rs:87-115`（`#[cfg(not(target_os = "windows"))]`） | 替换仓库数据库失败后放回旧库的分支仍是 `format!("无法替换仓库数据库：{error}")` / 带 `backup.display()` 的中文长句 | Windows 构建不编译这段；**非 Windows 构建这里 `Err(String)` 赋给 `Result<(), AppError>` 本身就编译不过**（`AppError` 没有 `From<String>`），这是隐藏的跨平台断点 | 改成 2 个 key + `with_param("error", …)` / `with_param("path", …)` 的 `AppError::internal`；顺手在非 Windows 环境跑一次 `cargo check` 验证（本次未跑） |
| 5 | `src-tauri/src/pin_board/canvas_export.rs:39, 318` | `DEFAULT_FILE_STEM = "素材板"`，用户清空导出文件名时落盘 `素材板.png` | 英文 / 日文界面下导出默认文件名仍是中文 | `export_file_stem` 接收当前 locale，用 `common.label.pin-board` 渲染默认文件名，并写入 `i18n.md`「机器生成数据的语言」 |
| 6 | `src-tauri/src/storage.rs:547, 557` | `probe_unreachable("作品库不是普通文件")` / `("作品文件夹不再是文件夹")` 放进 `io::Error` 的 message | 目前调用方只看 `kind()`，但任何把它 `to_string()` 打日志/拼错误的地方都会漏中文 | 改成 ASCII 内部标识，错误类型由 `ErrorKind` 表达（本轮一起清掉） |
| 7 | `src/modules/library/LibraryViews.tsx:32`（**复核新增**） | `{node.kind === "group" ? t("library.overview.kind-group") : "Artwork"}`，没有 `library.overview.kind-artwork` 这个 key | 作品总览页头部在中文、日文界面下都直接显示英文 `Artwork` | 三语表各加 `library.overview.kind-artwork`（作品 / Artwork / アートワーク）并改用 `t()`；顺手把 `check-i18n.mjs` 的英文扫描覆盖到 JSX 表达式子节点（见 P2-2），否则同类漏网还会发生 |
| 8 | `src/modules/history/useArtworkSummary.ts:8`（**复核新增**） | 自定义 `message(error)` 取 `error.message`，而 `invokeCommand` 归一化后的 `Error.message` 是后端 `CommandError.message`——固定中文兼容文案 | 发布页 / 识别页的分支摘要加载失败时 `branchesError` 传入 `BranchStateNotice` 直接渲染 `{error}`；英文、日文界面显示中文错误 | 改用 `errorMessage(error)`（已在 `shared/errors.ts`，会按 `error.text` 当前语言渲染）；测试补一条 en-US 下加载失败断言 |
| 9 | `src/modules/library/LibraryModule.tsx:275`（**复核新增**） | `catch (error) { onError(error instanceof Error ? error.message : String(error)); }` | `openBackupDisableNotice` 调后端命令失败（`appApi.getBackupDisableNoticeTarget`）时，提示条在英文、日文界面显示中文兼容文案 | 同上，改用 `errorMessage(error)`；全局搜了一遍生产代码，除 `errors.ts` / `tauri.ts` 外只有第 8、9 两处直接读 `error.message` |

#### P1-3 测试字符耦合（本轮全量收口）

实测规模：

- **Rust**：`#[cfg(test)]` 之后、断言语境（`assert*!` / `contains` / `expect` / `unwrap_err`）里带中文字面量
  的行 **400 行，分布在 52 个文件**；前几名：`library/repository/external_admin.rs`（37）、
  `backup/repository_backup.rs`（30）、`cleanup.rs`（28）、`repository_lock.rs`（27）、`storage.rs`（25）、
  `pin_board/repository/create.rs`（21）、`library/repository/import.rs`（20）、`backup/worker.rs`（16）。
  典型写法：`assert!(error.to_string().contains("请先新建仓库"), "{error}")`（`app/settings/commands.rs:224`）、
  `assert_eq!(validate_settings(&settings).unwrap_err().to_string(), "并发档位设置无效")`
  （`app/settings/model.rs:444-447`）。
- **前端**：78 个测试文件里有 17 个用中文文案定位元素，共 **121 处**（`HistoryControls.test.tsx` 24、
  `HistoryModule.test.tsx` 23、`PublicationView.test.tsx` 13、`App.spacePage.test.tsx` 10、
  `PublicationPreviewDialog.test.tsx` 9 …），依赖 `vitest.config.ts` 的 `setupFiles: ./src/testSetup.ts`
  在每条用例前 `setPreference("zh-CN")`。
- **已经付出过代价**：`20128b7` 文案重写后首轮 43 项单元测试失败，全部是断言旧中文措辞（记录见
  `docs/planning/archive/records/2026-12-19-three-language-copy-rewrite.md:40-42`），逐条改断言才恢复。
- 另外，i18n 自身的测试里也有精确文案断言：`src-tauri/src/i18n/catalog.rs` 的
  `both_catalogs_embed_the_shared_errors_table` 硬编码 zh 与 en 的具体句子；
  `src/shared/i18n/i18n.test.tsx:141` 断言 `progress.backup.copying-files` 渲染为「正在复制仓库文件」。
  `src-tauri/src/i18n/mod.rs:215` 的测试把 `has_plural_variants` 写死为「只有 EnUs」。

评估：**这不全是坏事。** i18n 运行时测试断言精确译文是应该的（它就是测文案）；前端交互测试用可见文案
定位也是 RTL 的常规做法。问题在**领域/逻辑测试**：`contains("请先新建仓库")` 这种断言想验证的是「缺
仓库被拒绝」，却把测试绑在了某一句中文上；文案一润色测试就红，改动成本落在无关的 40 多处断言上。

建议（本轮一次性收口，见第五节）：

1. **Rust 领域测试改断言 `ErrorCode` / `UiText` key**：用 `error.code() == ErrorCode::…` 与
   `error.text().has_key(keys::…)` 替代 `contains("中文")`；新增测试辅助函数
   `fn assert_error_key(error: &AppError, key: UiKey)`，本轮把 52 个文件全部收口。
   `i18n` 模块自身的测试保留对 `to_string()` 精确中文的断言，作为「源语言渲染结果」的快照。
2. **前端**：控制器 / hook / 状态逻辑测试以及页面级交互测试统一改用 role、`aria-*`、`data-*` 或 `t("key")` 定位，
   本轮把 121 处中文定位全部迁移；同时确立「新测试不再新增裸中文预期 / 定位」的约定（写进
   `docs/guides/validation.md` 的 i18n 段）。
3. **补齐英文 / 日文的页面覆盖**：现在强制 zh-CN 后，UI 文本层面的英文日文只有 `catalogSmoke` 的
   几个关键屏；不用给所有页面加双语用例，但历史页、素材板页这两个文案最多的模块值得各加一个
   `setPreference("en-US")` / `("ja-JP")` 冒烟用例。

### P2（本轮全部纳入架构收口；仅个别记 todo）

#### P2-1 语言登记仍要改 ~10 处，样板重复多

- `src-tauri/src/i18n/catalog.rs:19-134`：三组各 9 条 `include_str!`（27 段，共 116 行）纯样板；
  `mod.rs:19-87` 的 `Locale` 枚举、`ALL: [Locale; 3]`、`as_str`、`subtag`、`has_plural_variants` 需手工同步。
  其中 `ALL` 漏加新变体不会编译报错（`has_plural_variants` 是 `matches!` 也不会），会造成「枚举里支持、
  设置里选不到」的静默半成品；守门脚本只对 `as_str` 出来的标签，兜不住 `ALL`。
- 前端 `messages.ts` 每门语言 9 条 import + 9 行 spread（现在三块），加一门语言还要改
  `GeneralSettingsPage.tsx` 的 `LANGUAGE_LABEL_KEYS`、`catalogSmoke.test.tsx` 的 `TARGET_RULES`、
  `render-vectors.json`、脚本 `LANGUAGES`/`PLURAL_LANGUAGES`、可能还有 CSS 字体规则。
- `docs/guides/i18n.md` 的「加一门语言」清单已写得比较全，但漏了 `mod.rs:215` 测试里写死的
  `Locale::EnUs`（加一门有复数的语言会先红在这里）。

建议：不做代码生成器级的大改（记 todo），本轮做两件便宜事——(a) 用宏把三组 27 段 `include_str!` 收成
`locale_files!("zh-CN")` / `!("en-US")` / `!("ja-JP")`；(b) 在 `i18n/mod.rs` 加一个测试/常量断言
`Locale::ALL` 覆盖 `as_str` 能列出的所有标签（例如让 `Locale` 实现一个 `const ALL_TAGS` 与 `ALL` 对拍），
并把 `mod.rs:215` 改成按 `has_plural_variants` 的登记表断言。其余四处登记的现状可以用守门维持，
不值得为多一门低频语言上 codegen。

#### P2-2 `check-i18n.mjs` 2040 行，启发式多，有盲区也有过拟合

- 价值是实的：文案表检查、Rust 错误通道扫描、前端 AST 扫描、自测样本都在里面，这次确实拦住了很多问题。
- **已用真实漏网证明的盲区（复核新增）**：`scanFrontendSource`（`check-i18n.mjs:1089-1143`）对
  英文只检查 `JsxText` 与 `aria-label` / `title` / `placeholder` / `alt` 四个属性，**不检查
  JSX 表达式子节点里的字符串字面量，也不检查普通 `.ts` 常量里的英文字面量**。`LibraryViews.tsx:32`
  的 `{cond ? t(…) : "Artwork"}` 因此`check-i18n` 全绿却确实是硬编码英文；`i18n.md:140-144` 与
  `todo.md` 里「组件内联的英文字面量由 check-i18n 直接拦（不放整文件豁免）」的说法因此不成立。
  其余脆弱点：Rust 侧靠正则 + `stripRustTestItems` 按行数花括号；`collectFrontendKeyLiterals`
  把任意点分小写字符串都当 key 引用（如 `"settings.json"`），让「未使用 key」报表偏松；
  `ZH_STYLE_EXEMPTIONS` 用 `pattern.source.includes(word)` 做豁免匹配，改正则可能连带改变豁免。
- 建议（本轮全部纳入）：补 `JsxExpression` 子节点与 `.ts` 中 `label`/`title`/`description`/
  `message` 一类字段的英文扫描（有 `LibraryViews` 这个现成样本可配进 `--self-test`），再拆成
  `catalogs / rust-scan / frontend-scan / style / self-test` 几个模块。同时新增 P1-1 说的
  `msg-N` / `{value}` 规则。**不建议再往这个脚本里加更多自然语言规则**——风格口径放在
  `docs/guides/i18n-zh.md` 由人看，脚本只拦机械可判定的部分。

#### P2-3 系统语言运行期变化时，界面与托盘可能短暂不一致

`docs/guides/i18n.md` 与 `settings/service.rs:52-61` 的说法是「系统语言改变后下一次读取（托盘刷新、
设置快照）就生效」，但 `refresh_tray_menu` 只在三处调用：启动（`lib.rs:348`）、保存设置
（`app/settings/commands.rs:111`）、切换自动备份暂停（`commands.rs:187`）。`get_app_settings` 不刷新托盘。
于是：应用运行期间改了 Windows 显示语言 → 用户打开设置页 → `openSettings()` 调用 `get_app_settings()`，
前端 `applySettings` 后界面立刻变成新语言，托盘仍是旧语言，要等到点一次保存（或切换备份开关）才跟上。
计划里写的是「保证两端一致优先于即时跟随 OS 变更」，所以这里要么在 `get_app_settings` 返回前发现
resolved locale 变化并刷新托盘，要么把文档说法收窄为「保存设置或重启后生效」。修法很小，本轮在
`snapshot_for_command` 或 `get_app_settings` 里做。

#### P2-4 持久化 key 查不到时直接显示原始 key

`catalog::text` 的最终兜底是返回 key 字符串（`catalog.rs:309-313`），设计意图是「总有一段可展示文本」。
配合 P1-1 的编号 key，任何 key 改名（或未来回滚到旧版本读到新 key）都会把内部路径直接糊到用户脸上。
建议兜底改为「源语言表里找不到时再查 `errors.common.unknown` 或占位句」，key 只在测试的
`render()` 返回值里保留；同时把「已发布的 key 视为持久格式，重命名需保留旧 key 别名」写进
`docs/guides/i18n.md`。现在没有已发布存量，先立规矩成本最低。

#### P2-5 机器默认标题的「是否人工改名」判定依赖当前三语文案

`src/modules/history/historyDefaultTitles.ts:18-26` 把 `auto-backup-title` / `manual-commit-title`
在当前三种语言下的**当前译文**组成集合，`historyModel.ts:77` 用它判断节点是否被人工改过名。设计上
文档已经接受「改文案必须同批改」，但这意味着下一版只要润色了「自动备份」这三个字，旧版本写进库的
默认标题就会被当成用户改过名（例如影响后续自动标题覆盖/删除保护的判断）。这是「写译文进用户数据」的
固有代价，不改 schema 的前提下可以接受；建议至少在 `i18n-zh.md` 用醒目提示标注这几个 `common.label.*`
「已写入用户数据，措辞冻结」，长期再考虑加一列布尔标记或规范 key。

### P3（小问题 / 记录即可）

- **前缀碰撞**：任何 `params` 值只要以 `i18n:v1:` 开头就会被两端当作嵌套 `UiText` 解码并渲染
  （`text.rs:74-77`、`translate.tsx:74-92`）。目前传参多为路径、标题、错误文本，实际触发概率低，但
  用户可控的标题/文件名值得在文档里写明，或在编码时对普通参数做转义。
- **（复核修正，不是问题）`<T>` 插槽分支的嵌套深度**：`translate.tsx:180` 的 `slots` 分支以
  `MAX_NESTED_PARAM_DEPTH - 1` 渲染嵌套参数，与 Rust `render_in_depth` 顶层 depth=3 回调时传
  `depth - 1 = 2` 语义一致，两边第一层嵌套深度相同。
- **初始 `lang` 属性早退**：`store.ts:58-63` 在状态未变时早退，初始 `applySettings("system","zh-CN")`
  不会写 `documentElement.lang`；靠 `index.html` 现有的 `lang="zh-CN"` 兜住，目前没问题，但把默认值
  依赖在 HTML 上不够显式。
- **`formatNumber` 除导出与测试外没有生产调用点**（`format.ts:58-64`、`i18n.test.tsx:116`），属于预留能力，无害。

## 四、文档与注释同步问题

1. **`CHANGELOG.md:48-61`**：Unreleased 里先有一条「The interface is now bilingual … Simplified Chinese
   or English」，后面又有「Japanese (`ja-JP`) is now a selectable interface language」和「All three
   catalogs …」。切 beta.2 时这两条应合并成一条三语口径，否则读者会以为只支持两种语言。
2. **`CHANGELOG.md` 的「English screens no longer show Chinese fragments」** 与事实不符：见 P1-2 的
   1/2/3/5。要么改说法（如「结构化错误与 DTO 文本已接入三语；剩余例外见 todo」），要么先补齐再保留原话。
3. **`docs/planning/todo.md` P2 行（第 113 行）** 只列了 `backup/chunk_file/`、`format/container.rs`
   （约 110 条）、`ChainFailure.detail`、无头 CLI 与 `headless.rs`；**漏登记** TrustMark 模型错误、
   C2PA 旧格式说明与 note、自动备份失败嵌套错误、`platform/file.rs` 非 Windows 分支、素材板默认导出
   文件名、`storage.rs` 探针原因。P2 的现状描述与实际范围不一致。
4. **`docs/architecture/overview.md:268-272`** 的已知债务说明只提「`with_param` 传入的嵌套 `UiText` /
   `AppError` 按源语言字符串化」，现在 91 处已经改用 `with_text_param`，真正还剩的已知点应按文件列出
   （至少 `backup/scheduler.rs:507`），否则读者会以为只剩普遍性债务而没有具体清单。
5. **`docs/planning/current-handoff.md`**：开头仍写「`0.4.0-beta.1`（过渡版本，未打标签）」、基线写
   「最新标签仍是 `v0.3.0` → `01d7c12`」；实际仓库里已有附注标签 `v0.4.0-beta.1`（2026-12-18 12:31，
   指向 `66316ca`）。这是上一版留下的陈述，但本次更新了该文件的日期与「多语言」条目，却漏了这处，
   顺手修正为「`v0.4.0-beta.1` 已打标签；dev 自该标签后有 6 个未发布提交，待切 beta.2」更准确。
6. **注释口径偏窄**：`catalog.rs:10` 写「新增语言只需要：`Locale` 加变体、`table` 加一张表、
   `locales/<tag>/` 建九个文件」；`mod.rs:15-18` 写「新增语言的唯一入口就是这个枚举」。实际还要同步
   `ALL`、`subtag`、`has_plural_variants`、TS 侧、脚本、向量的语言表、语言自称 key、`TARGET_RULES`、
   可能还有 CSS。虽然 `mod.rs:28-29` 随后补了同步清单、`docs/guides/i18n.md` 也是全的，但这两句开头
   的注释会误导后来者，建议加一句「完整清单见 docs/guides/i18n.md 的『加一门语言』」。
7. 历史文档 `docs/planning/archive/plans/2026-12-18-multilingual-support.md` 里的「双语」「中英」口径
   属于归档记录，README 索引也标为「中英双语四阶段计划」，不算问题，不建议回头改归档。
8. **`docs/guides/i18n.md:140-144` 与 `docs/planning/todo.md` 的守门能力自述过头**：都写「组件内联
   的英文字面量由 `check-i18n.mjs` 直接拦」，但该脚本的英文扫描只看 JSX 文本节点与四个属性，
   不看 JSX 表达式子节点（`LibraryViews.tsx:32` 的 `"Artwork"` 全绿通过就是反例）。要么把
   文档/待办改成准确范围（「JSX 文本与 aria-label/title/placeholder/alt」），要么在本次一次性实施时把
   扫描补到 JSX 表达式子节点与 `.ts` 中的界面字段，再保留原说法。`validation.md` 新增段落只写
   「前端 AST 中文扫描」是对的，不需要改。

## 五、修改计划（beta.2 一次批量做完架构收口；todo 只留“现在做即过度工程”项）

> 本节仅调整实施计划，**目前尚未修改任何受版本控制的文件**；实际执行时按本轮范围一次改完，不排期、不切版本号、不提交。

原则：只要属于**架构优化或结构债务**，本轮全部纳入一次批量实施，不留到以后；`todo.md` 只记录「未来可能出现问题，但现在提前做属于过度工程」的内容（需要为尚未发生的情况搭框架、引入数据库迁移、或收益远低于复杂度）。不再按“风险大小 / 改动量”推迟，也不再用“先改几个文件”的口径。

### A. 本轮全部纳入（一次批量实施，按依赖顺序执行）

1. **key 体系全量语义化（不只持久化命名空间）**
   - 全部 **454 个 `msg-N`** 重命名为语义 key，覆盖 `settings` / `library` / `authenticity` / `backup` / `history` / `pin-board` / `cleanup` / `upgrade` 等所有错误命名空间；同时把 88 个 key 里的 `{value}` / `{value2}` / `{other}` 位置参数改为语义参数（`width` / `height` / `artwork` / `path` / `reason` 等）。同步 `zh-CN` / `en-US` / `ja-JP` 三张表、`src-tauri/src/i18n/keys.rs` 与全部 Rust 调用点。持久化路径（`cleanup.rs`、`schedule_repository.rs`、`verification_repository.rs`、`schema/split.rs`、`upgrade/mod.rs` 的 `encode_stored` 写入点）优先核对；因为 `v0.4.0-beta.1` 尚无已发布 `i18n:v1:` 数据，本次不需要迁移或别名，但要借机在 `docs/guides/i18n.md` 写明「已发布 key 视为持久格式，重命名需保留别名」。
   - 迁移方式：脚本只生成基于英文文案的初版 slug 与引用替换，随后**人工逐命名空间复核**语义与参数语法角色（英文、日文语序重排），不盲信自动命名；每次改完重跑 `gen-i18n-keys` 与 `check-i18n`。
   - 修复复用的借键：`settings/model.rs` 的 `write_json_atomic` 在父目录缺失时复用 `open-settings-directory` 的 key，改为独立语义 key。
   - `catalog::text` 查不到 key 时不再返回内部 key 路径，改为安全占位文案（如 `errors.common.unknown`）；原始 key 仅保留在测试 `render()` 返回值里。
2. **漏网文案全部清掉（9 处 + 探针）**
   - `authenticity/state.rs:174-194` 4 条模型中文改为 keyed 错误（`ModelStatus.error` 改 `UiText` / key）；`authenticity/c2pa.rs:381-408` 的 `explanation` 与 `note` 结构化/翻译（`IdentificationView.tsx:87` 配套改渲染）；`backup/scheduler.rs:501-508` 改用 `with_text_param` 保留底层 `UiText`；`platform/file.rs:87-115` 非 Windows 分支改为 keyed `AppError` 并做类型/条件编译检查；`pin_board/canvas_export.rs:39,318` 默认文件名按当前 locale 用 `common.label.pin-board` 渲染；`LibraryViews.tsx:32` 新增 `library.overview.kind-artwork` 三语 key；`useArtworkSummary.ts:8` 与 `LibraryModule.tsx:275` 改用 `errorMessage()`；`storage.rs:547,557` 的探针 `io::Error` 改为 ASCII 内部标识（错误类型由 `ErrorKind` 表达），不再在 `to_string()` 里漏中文。
   - **已有的诊断/CLI 债务一并纳入（不再只记 todo）**：`ChunkFileError` 已携带 `UiText`，但 `backup/chunk_file/` 与 `format/container.rs` 里约 110 条具体原因（格式损坏、块偏移溢出、容器头部不完整等）仍为中文字面量，按同样方式逐条建语义 key + 语义参数（如 `第 {index} 个块超出文件边界`）并回填三语；`restore.rs` 的 `ChainFailure.detail` / `describe_failure` 与 `From<ChainFailure> for AppError` 改传结构化 `UiText`（或 `with_text_param`）而不是源语言拼串；`headless.rs` 的用法与参数说明、路径错误也改为 keyed 文案（CLI 语言跟随同一 locale 解析），不留中文硬编码。它们触发频率低（文件损坏或 CLI 场景），但属于同一套错误文案架构债务，按本计划纳入本轮。
3. **i18n 运行时与语言登记结构整理**
   - `catalog.rs` 27 段 `include_str!` 用宏收敛（如 `locale_files!("zh-CN")`），同时保留三组 9 文件的显式清单检查；`i18n/mod.rs:215` 测试改为按 `has_plural_variants` 登记表断言；新增 `Locale::ALL` 与 `as_str` 标签、复数登记的覆盖对拍测试，防止“枚举支持但设置选不到”的静默半成品。
   - `get_app_settings` 在发现 resolved locale 变化时刷新托盘菜单，修正 `service.rs:52-61` 与 `i18n.md`「下一次读取就生效」的说法使其成立。
   - `src/shared/i18n/store.ts` 初始 `document.lang` 同步不再因状态早退跳过，去掉对 `index.html` 默认值的隐式依赖。
   - `UiText` 参数 `i18n:v1:` 前缀碰撞：在 `text.rs` 编码端对普通参数做转义（例如转义已保留前缀或加参数转义标记），`translate.tsx` 解码端保持一致，并补「用户可控标题/路径以 `i18n:v1:` 开头」的往返与嵌套回归测试；规则写进 `i18n.md`。
4. **守门脚本模块化并补齐能力**
   - 将 2040 行的 `tools/ci/check-i18n.mjs` 拆成 `catalogs / rust-scan / frontend-scan / style / self-test` 模块，保留现有 CLI 入口、命令名与退出码。
   - `frontend-scan` 的英文扫描从「JSX 文本 + 四个属性」扩到 **JSX 表达式子节点**与 **`.ts` 界面字段**（`label` / `title` / `description` / `message` / `placeholder` / `alt` 等），补 `LibraryViews` 三元回退字面量的正反自测样本。
   - 修掉已知脆弱点：`collectFrontendKeyLiterals` 把任意点分小写字符串当 key 引用（如 `"settings.json"`）改为只认文案表里真实存在的 key 命名空间；`ZH_STYLE_EXEMPTIONS` 不再用 `pattern.source.includes(word)` 匹配，改成按 key 白名单；Rust 侧 `stripRustTestItems` 改括号配对而非按行数花括号估计。
   - 新增规则：禁止新增 `\.msg-\d+$` key、禁止新增 `\{(value|value2|value3)\}` 占位符、禁止新 key 与既有 key 无语义拆分地复用（全量改名完成后存量豁免名单清零）；每条规则配 `--self-test` 正反样本。风格化措辞仍留人工指南，不继续扩大启发式规则。
5. **测试字符耦合全量收口**
   - **Rust**：52 个文件约 400 行领域测试里的中文文案断言全部改为 `ErrorCode` / `UiText` key 断言（新增 `assert_error_key(error, key)` 之类的共享测试辅助）；`i18n` 模块自身测试保留精确中文断言，作为源语言渲染结果快照。
   - **前端**：17 个文件 121 处中文文案定位改为 role / `aria-*` / `data-testid` / `t("key")` 定位；`i18n` 运行时测试保留精确译文断言；同时为历史页、素材板页补 `en-US` 与 `ja-JP` 冒烟用例，验证真实译文而不扩大中文耦合。
   - 把约定写进 `docs/guides/validation.md`：领域/交互测试断言行为与 key，只有 i18n 层测试冻结译文字符串；新测试不引入裸中文定位。
6. **文档与注释同步**
   - `CHANGELOG.md:48-61` 合并「双语」与「日语」条目为三语口径，删除「English screens no longer show Chinese fragments」过度承诺。
   - `docs/planning/todo.md` P2 更新为清理后的真实剩余项（只保留 B 节条目），已解决项移除；`docs/architecture/overview.md:268-272` 已知债务写具体位置或撤销；`docs/guides/i18n.md` 补「加一门语言」清单（含测试/脚本/复数登记）、守门能力准确描述、已发布 key 持久格式与 `i18n:v1:` 参数转义规则；`docs/planning/current-handoff.md` 修正为已有 `v0.4.0-beta.1` → `66316ca`；`catalog.rs:10`、`i18n/mod.rs:15-18` 注释同步；归档计划/记录里的「双语」措辞不改。
7. **验收**
   - `node tools/ci/gen-i18n-keys.mjs --check`、`node tools/ci/check-i18n.mjs`、`node tools/ci/check-i18n.mjs --self-test`、`npx tsc --noEmit`、`npm test`、`cargo test --lib`（非 Windows 分支改动的 `cargo check` 在可用环境做或明确说明未执行）；发布前再按仓库规则跑 `npm run ci:local`。仍不提交、不切版本号。

### B. `todo.md` 仅保留以下项（现在做属于过度工程）

- **`historyDefaultTitles.ts` 默认标题的数据库布尔标记**：需要 schema 迁移，属于为未来偶发场景提前改数据结构；当前只冻结写入用户数据的 `common.label.*` 文案并在 `i18n-zh.md` 标注，等下一次真实 schema 变更顺带做。
- **语言包代码生成器**：从语言清单自动生成 Rust / TS / 脚本登记。当前三门语言的手写登记已有守门与覆盖对拍测试，等语言数量明显增加再做。
- **持久化 key 的别名/迁移框架**：目前还没有正式发布的持久化 i18n key 存量；先立规则与安全兜底，等首个带持久化 key 的版本发布后确有需要再建机制。
- **常驻监听系统语言热切换事件**：当前在读取设置/保存设置时对齐托盘已足够；为 OS 语言热切换引入全局事件监听属于提前复杂化。
- **多语言全量页面截图基线 / 每页三语全量交互用例**：只保留关键屏冒烟，全面基线维护成本高于收益。
- **历史库旧语言默认标题迁移 / 老数据清洗**：无已发布存量，不预建迁移工具。

### C. 体量判断

全量 `msg-N` 改名前次试算已确认涉及约 61 个 Rust 文件 + 三张 `errors.json` + `keys.rs`，叠加测试收口（Rust 52 文件、前端 17 个测试文件）、守门脚本拆模块（1 → 5 文件）、运行时/文案/文档改动，总量预计 **130–160 个文件、约 2,000–4,000 行改动**，与 beta.1 以来最大的 `0ade893`（160 文件）同一量级；但改动性质以机械重命名、断言替换、规则补强与模块拆分为主，风险边界清楚，仍作为**同一个工作批次**一次完成，不拆阶段。提交时（用户另行确认后）可按「key/文案 → 漏网与运行时 → 守门脚本 → 测试 → 文档」切成若干逻辑 commit，便于阅读，不影响本轮一次做完。

## 六、附：本次核查数据

| 项 | 数值 |
|---|---|
| beta.1 以来提交 / 文件 / 行数 | 6 / 312 / +26339 −6997 |
| 其中文案表 / 生成 keys / 文档 / 守门脚本 / i18n 运行时与测试 / 向量 | +7,259 / +1,904 / +1,902 / +2,223 / +1,317 / +164 |
| 其余 Rust（133 文件）/ 前端（85 文件）改写 | +9,399 −5,068 / +1,622 −1,327 |
| zh-CN / en-US / ja-JP 文案 key（含复数变体） | 2349 / 2507（含 158 个 `_one`/`_other`）/ 2349 |
| `errors.json` key 数 / 其中 `msg-N` / 含 `{value*}` 参数 | 935 / 454 / 88 |
| `errors.backup.repository-backup.*` 中 `msg-N` | 52 / 76 |
| `AppError::*(keys::…)` 生产构造点（全量比对旧启发式） | 965（无分类退化，绝大多数是修正旧误判） |
| Rust 生产代码里按中文做比较/判断 | 0（仅测试模块 17 处命中） |
| Rust 测试中带中文字面量的断言行 / 文件 | 400 / 52 |
| 前端测试用中文文案定位 / 文件 | 121 / 17（共 78 个测试文件） |
| 文案重写后因此失败的既有测试 | 43 项（已改断言措辞） |
| 复核新增的界面漏翻 / 错语言点 | 3 处（`"Artwork"`、`useArtworkSummary`、`LibraryModule`） |
| `gen-i18n-keys --check` / `check-i18n` / `--self-test` | 全部通过（含上述漏网，说明扫描有盲区） |
| 版本字段 | 未切，仍为 0.4.0-beta.1 |
## 七、归档结论（2026-12-19）

本计划已落实并归档，随阶段收尾提交进入 `dev`，未切版本号：

- 454 个 `msg-N` 改为语义 slug，88 个位置参数改为语义角色名；所有 Rust 调用点与三语
  `errors.json` 同步，`keys.rs` 重新生成；补充 `format/container.rs`、`backup/chunk_file/`、
  恢复链失败说明、无头 CLI、TrustMark 模型错误、C2PA 旧格式说明、非 Windows 文件错误、
  素材板默认导出名、存储探针等 keyed 文案。
- 漏网文案、运行时兜底与参数转义、托盘同步、守门脚本模块化、测试去文案耦合与历史页 /
  素材板页目标语言冒烟均已完成；后续项只保留在 `docs/planning/todo.md`。
- 验收结果：`gen-i18n-keys --check`、`check-i18n`、`check-i18n --self-test`、`npx tsc --noEmit`、
  `npm test -- --run`（78 文件 / 676 用例）、`cargo test --lib -- --test-threads=1`
  （753 通过 / 2 忽略）与 `cargo check --features headless` 均通过。
- 说明：非 Windows 的 `platform/file.rs` 分支未在本机（Windows）直接编译或运行；发布前
  `npm run ci:local` 与压力测试未执行，按仓库规则留给维护者在发布前发起。
