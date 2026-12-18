# 多语言与界面文案集中化计划（2026-12-18）

来源：维护者 2026-12-18 确认的多语言方向。状态：**已完成**——阶段一至阶段四均已落地并提交
（2026-12-18）；当前有效规则并入 `docs/guides/i18n.md`，仍未本地化的内部诊断、用户文档与
安装器登记在 `docs/planning/todo.md`。

维护者已确认的四项前提：

- **范围**：全链路——前端界面、Rust 后端错误、进度与报告文案一起处理，界面可以完整切成英文。
- **语言**：简体中文（源语言）+ English；默认跟随系统，设置里可手动选择。
- **文案表**：按模块拆分的 JSON 表，语义化 key，代码里用 key 引用。
- **运行时**：自建轻量 i18n，不引入第三方库。

## 架构复核结论（相对初稿与上一版的调整）

复核代码后的核心判断：初稿的方向正确，但需要在实施前收掉会留下双份文案源、反向分层、两个「跟随系统」真相源、不可独立验证或悄悄漂移的问题。

1. **单一文案目录，Rust 与前端读同一份 JSON**。初稿让 Rust 保留中文 `message` 字面量、之后再抄进 `zh-CN/errors.json`。这样约 1,229 条后端文案会有两份源：改一句措辞要改两处，日志/无头输出/兜底与界面可能漂移，守门脚本也只能查 key 是否存在、查不出译文不一致。改为：`locales/` 是全部用户可见文案的唯一来源；Rust 编译期 `include_str!` 嵌入同一批 JSON，按语言渲染 `message`、托盘文案与日志（日志继续中文），源码里不再保留用户可见中文散文。
2. **共享核心与中立契约分开，错误分领域 typed error 与命令信封两层**。上一版把 i18n、错误契约塞进 `contracts/`，又让 739 处领域函数直接返回 `CommandError`。`contracts/` 现在只放领域间中立契约（`ReferenceInventory`、`RepositoryIntegrityProvider`），不应变成横切工具杂物间；`CommandError` 上的 `operationId`、`data`、中文 `message` 也不该下沉到领域。改为：新增与 `platform/`、`cancel.rs`、`digest.rs` 平级的 `src-tauri/src/i18n/`（Locale、UiKey、UiText、catalog、生成索引）与 `src-tauri/src/error.rs`（`ErrorKind`、`ErrorCode`、`AppError`）；领域与用例的跨模块公开函数统一返回 `Result<_, AppError>`，模块内部允许私有错误类型但在公开边界转成 `AppError`——当前只有认证模块保留模块内 `AuthenticityError`，且可见性收窄到认证模块内，对外函数、usecases 与 commands 全部返回 `AppError`；`app/command_runtime/error.rs` 保留 `CommandError` 信封，在 coordinator/命令适配器出口一次性由 `From<AppError>` 生成（补中文 `message`、`operationId`、`data` 与事件摘要）。`ErrorCode` 是 `code → (kind, retryable)` 的唯一映射，不在构造后单独覆盖 code 导致三者漂移；分类只靠 `ErrorCode` + 文本 key，不再有 `classify_legacy` / `from_legacy` / `ClassifiedError` / 中文前缀判断。
3. **「跟随系统」只有一个解析点**。上一版让前端按 `navigator.language` 解析 `system`，Rust 托盘按 `GetUserDefaultLocaleName` + `resolve_locale` 解析同一偏好；Windows 显示语言与区域格式不一致或 WebView2 跟随浏览器语言时会出现「界面英文、托盘中文」。改为：Rust 是唯一解析点，`SettingsSnapshot` 下发 `resolvedLocale`，前端 store 只消费快照，不读 `navigator.language`；托盘构建与刷新用同一份快照/运行态的已解析值；系统语言变化在下次读取/保存设置或重启时生效（本期不监听系统语言变更事件）。
4. **DTO 字段直接改为 `UiText`，不做影子字段**。上一版让十几个字段走「加 `*Text` 影子字段 → 前端切换 → 删旧字段」三轮，DTO 改两遍。改为：阶段二直接把可本地化字段的类型从 `String` 换成 `UiText`（字段名不变；untagged 序列化让旧字符串自然成为 `Legacy`，新值为 `{ key, params? }`），同时先落最小 `translateUiText`（字符串原样返回、keyed 按 `zh-CN` 表渲染，无依赖）让前端展示点一次改完；阶段三只接入语言 store 与英文表，不再有字段删除轮次。只有两个必要例外：`CommandError.message` 永久保留作日志/兜底并新增 `text`；冻结 v1 的 `AppEvent.phase` 保留原字符串，进度事件追加可选 `phaseText`。
5. **渲染规则只有一份约定，复数只保留真实需要的部分**。Rust 与前端共用 `locales/render-vectors.json` 测试向量，规则固定为单层 `{name}` 替换、缺失参数保留占位、缺失 key 按「当前语言 → `zh-CN` → key」回退、复数只用 `_one`/`_other` 且按「`en-US` 且 `count` 等于 1 取 `_one`，其余取 `_other`」判定。不使用 `Intl.PluralRules`，`zh-CN` 只写基础 key，不写恒不生效的 `_one`。界面里确实存在带计数的句子（`{count} 个作品`、`{count} 条记录`、`{count} 个项目`、`{count} 个分组`、`{count} 个作品文件`），复数机制保留，但只在英文需要区分单复数的条目上按需展开。
6. **无头 marker 与展示文案解耦**。`stress_cancel` / `stress_authenticity` 按阶段名定位强杀与取消点，若 marker 写渲染后的中文，改一个错别字就会让压测悄悄杀错位置。改为：marker 写稳定阶段 id（进度阶段写 `UiKey` 字符串及计数，非进度检查点写固定 ASCII id 常量），界面与日志另行从表渲染；相关 `stress_support` 与用例在阶段二同步更新。
7. **守门前置、key 索引生成、搬运有自动审计**。`check-i18n.mjs` 在阶段一落地并接入本地与 Windows CI，规则随阶段启用；`keys.rs` 不再手写第二份 key，由 `gen-i18n-keys.mjs` 从 JSON 生成索引、守门校验生成物是否过期；中文「逐字不变」用一次性迁移审计 `--migration-audit <base-ref>` 对比搬表前的源码中文片段与搬表后的 zh 表值（按占位符切分静态片段做多重集比对），纳入 `--self-test`；测试 setup 不再伪造 `navigator.language`，直接用 `setPreference("zh-CN")` 控制真正影响渲染的 store 状态，阶段四补关键流程英文冒烟，新增断言优先 `code` / `key`。例外清单只按「文件 + 理由」登记少量开发者文案文件；`console.*`、`throw new Error` 由 AST 上下文判定跳过。

错误契约与文案搬表不做成割裂的两步：错误一旦 typed 就必须从文案表取 key，所以阶段一只建 `errors.json` 并逐字搬入错误文案；进度、事件、持久化与报告 DTO 文本放到阶段二（直接改 `UiText`），前端完整抽取放阶段三，英文/语言设置/托盘放到阶段四。每个阶段失败模式单一，可独立回归，中间各阶段中文界面显示文字不变。

## 目标与非目标

目标：

- 用户可见的每一条文案（界面、命令错误、进度、报告与持久化详情、托盘）都来自 `locales/` 下可检索、可手改的对照表；改一条中文描述只改表里一行。
- 任何逻辑都不再从中文句子里推断含义（当前错误分类、重试判定、进度区间、校验结论都靠中文子串/前缀匹配）。
- 用户可以在设置里切换「跟随系统 / 简体中文 / English」，界面即时生效，托盘菜单同步，界面与托盘对系统语言的判断始终一致。
- 阶段结束后中文界面的显示文字逐字不变（除后续单独改文案外），现有测试继续有效，且有自动审计证明搬运未改字。

非目标（本轮不做）：

- 不新增第三种语言；架构按多语言设计，只落中英两份表。
- 不把用户文档、README、注释、开发者日志翻成英文；运行日志正文继续用中文（由 `zh-CN` 表渲染的 `message` 或日志宏里的固定中文）。用户文档与安装器描述的本地化登记到 `docs/planning/todo.md` 长期项。
- 不改 `src-tauri/tauri.conf.json` 的安装包描述与 NSIS 语言配置（安装器语言跟随系统，登记为已知边界）。
- 不改 C2PA 清单、TrustMark 等格式标准里的固定英文字段。
- 不提升设置版本，不做数据库 schema 迁移，不接入在线翻译平台。
- 不监听操作系统语言运行期变更事件（重启或下次读取/保存设置后生效）。

## 现状摘要（2026-12-18 调查与复核）

| 位置 | 现状 |
| --- | --- |
| 前端生产源码 | 约 149 个文件；**81 个文件、约 1,514 处**带中文的代码字符串（JSX 文本 462、JSX 属性 184、字符串 716、模板字符串 152）。按模块：app 575（27 文件）、pin-board 325（23）、history 232（8）、authenticity 220（10）、library 129（5）、shared 33（8） |
| Rust 后端 | 剔除测试与日志后约 **1,229 条**中文字符串字面量（约 11,600 字、110 余个文件，不含 `headless.rs` 开发入口）；**739 个函数返回 `Result<_, String>`**（`cleanup.rs` 54、`storage.rs` 37、`backup/repository_backup.rs` 33、`projection.rs` 26、`library/repository/tree.rs` 26、`pin_board/mod.rs` 23 等）；绝大多数是用户可见错误。另有约 40 处进度标签（34 条不同文案）与 20 余个直接展示的 DTO 文本字段 |
| 命令出口 | **12 个文件、119 个 `#[tauri::command]` 返回 `Result<_, String>`**，83 处 `.map_err(String::from)` 把 `CommandError` 拍平成中文 `message`；GUI 的真实 IPC 路径上前端拿不到 `code` / `kind` / `retryable`，`useSettingsController` 的 `settings_conflict` 分支、`pendingSettle.ts` / `renderer.ts` 的 `retryable` 判断目前只在测试 mock 或字符串兜底上生效。所有命令出口收口到 `CommandError` 是本计划的前置收益 |
| 现有基础设施 | 无 i18n 库、无文案文件；`index.html` 写死 `lang="zh-CN"`；`vitest.config.ts` 无 setup 文件；`tsconfig.json` 已开 `resolveJsonModule` |
| 日期与格式 | `HistoryGraph.tsx` 两处写死 `"zh-CN"`；另有 11 处界面 `toLocaleString()` 不传 locale（`RepositoryStoragePanel.tsx`、`BackupSettingsPage.tsx`、`SpaceSettingsPage.tsx`、`RecordList.tsx`、`RecordView.tsx`、`HistoryBranchView.tsx`、`HistoryControls.tsx`（两处）、`HistoryModule.tsx`、`LibraryDialogs.tsx`、`LibraryViews.tsx`）；`diagnostics.ts` 的日志时间戳不随界面语言 |
| 靠中文做逻辑 | Rust：`app/command_runtime/error.rs` 的 `classify_legacy`（29 处生产代码中文子串匹配的主要来源）与 `From<AuthenticityError>` 里的 `contains("已取消")`，另有 `library/repository/external_admin.rs:204` 的 `classify_open_error`、`backup/repository_backup.rs:600`（拿进度文案 `发布文件` 算区间）、`history/model.rs` 的 `classify_verify_failure` 与 `VERIFY_*_MARKER`（`history/repository/branches.rs:111`、`verification_repository.rs:655` 使用）、`library/upgrade/mod.rs:827` 的 `self_check == Some("passed")`；另有若干测试断言靠中文子串（`worker.rs:929`、`scheduler.rs:1766`、`rendition/mod.rs:307` 等，随文案迁移同步调整）。前端：`pin-board/pendingSettle.ts` 与 `renderer.ts` 各一处 `message.includes("仓库正在写入")` |
| 进度通道 | `OperationObserver::progress(label: &str, …)` 把中文标签直接传出；`AppEvent.operationProgress` 的冻结字段 `phase` 实际存的就是这句中文，`useStartupController.ts:115,125` 与 `usePinBoardTransfers.ts:159` 直接显示 `event.phase`；`BackupRuntimeStatus` / `BackupRuntimeTask` 有 `progressLabel`；`repository_backup.rs:600` 按标签做区间判断；headless marker 也按阶段名写中文行（`stress_cancel` / `stress_authenticity` 按中文阶段名定位强杀与取消点） |
| 测试依赖 | 前端 75 个测试文件里 61 个含中文、**341 处** `getBy*/findBy*` 用中文定位元素；Rust 有 **178 行** `.contains("中文")` 断言错误消息 |
| 测试环境 | jsdom 的 `navigator.language` 是 `en-US`；默认「跟随系统」会让现有中文测试全挂，必须在测试 setup 显式把 store 固定为 `zh-CN` |

后端有一批文字是**跨调用持久化或放进报告对象**的，迁移时不能漏：

- SQLite TEXT 列：`branches.last_error`（`history/schedule_repository.rs:185` 等写入）、`history_nodes.verify_error`（`history/verification_repository.rs` 批量写入，`backup/restore.rs` 生成带标记文案）、`pending_file_cleanup.last_error`（`cleanup.rs:1117`）、`artworks.migration_failed_reason`（`library/schema/split.rs` / 升级流程写入）。
- 升级状态文件 `.upgrade/state.json`：`UpgradeState.failed[].reason`（`library/upgrade/state.rs:66`，旧文件里是中文；升级中断后继续时会被读回）。
- 运行期报告对象：`UpgradeReport.self_check`（`"passed"` / `"failed: …"`，被 `upgrade/mod.rs:827` 当布尔读）/ `notes` / `failed[].reason`、`StartupState.error`、`StartupSelfCheck.error`、`SettingsSnapshot.warning`、`ExternalArtworkDetail.detail`、`ExternalMoveReport.cleanup_error`、`ExternalRelocationReport.failed[].reason`、`unreadableCandidates[].reason`、`ExternalArtworkStorage.unavailable_reason`、`CleanupFailure.error`、`ScanCandidate.reason`、`PendingCleanupEntry.last_error`、`ArtworkBranch.last_error` / `verify_error`、`HistoryNode.verify_error`。
- 前端对应 DTO 在 `src/app/types.ts`、`src/modules/{library,history,authenticity,pin-board}/types.ts`、`src/shared/{fileCleanup,backupRuntime,appEvents,tauri}.ts`。

## 设计

### 文案目录与 key 体系

- **唯一位置**：仓库根 `locales/<locale>/`，`zh-CN` 与 `en-US` 各 9 个文件，文件名就是 key 的顶层命名空间：
  `common.json`、`app.json`、`settings.json`、`library.json`、`history.json`、`authenticity.json`、`pin-board.json`、`errors.json`、`progress.json`。
  前端从 `src/shared/i18n/messages.ts` 直接 import（Vite root 是仓库根，`locales/` 在 root 内；TS 跟随 import 收 JSON）；Rust 从 `src-tauri/src/i18n/catalog.rs` 用 `include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../locales/<locale>/<file>.json"))` 嵌入同一批文件。两端读同一份数据，不存在第二份中文源。
- 每个文件是**扁平点分 key** 的 JSON 对象（一行一个 key 便于 diff），顶层段等于文件 stem：如 `settings.general.language.label`、`pin-board.toolbar.brush-title`。key 全部小写、点分、段内只用 `[a-z0-9-]`，按 `<域>.<功能>.<条目>` 命名；不拿中文原文当 key。Rust 占有的命名空间各段以字母开头，保证生成脚本把 `-` 换成 `_` 后得到合法且不冲突的 Rust 标识符。
- key 归属：`errors.*` 收纳 Rust 产出的全部错误/详情 key（按来源细分，如 `errors.history.branch.title-empty`、`errors.storage.database-busy`）；`progress.*` 收纳全部进度阶段 key（后续用于持久化/状态比较的 key 归此域）；`app.tray.*` 放托盘菜单三项；其余按界面模块归属。Rust 占有的命名空间（`errors.*`、`progress.*`、`app.tray.*`）由生成脚本产出 `keys.rs` 索引，开发者只改 JSON；其余命名空间由前端 `MessageKey` 类型约束。
- **Rust key 索引是生成物，不是第二份源**：`tools/ci/gen-i18n-keys.mjs` 读取 `locales/zh-CN` 中 Rust 占有的命名空间，生成 `src-tauri/src/i18n/keys.rs`（带 `@generated` 头、按点分路径生成嵌套 `pub(crate) mod` 与 `UiKey::new("...")` 常量，`-` 转 `_`）；改文案或加 key 只改 JSON 后运行生成脚本，守门脚本以 check 模式重新生成并逐字比对，文件过期即失败。Rust 代码只引用生成的 `keys::...` 常量，裸字符串写不进错误/进度通道。
- 带参数的消息在文案里写 `{name}`，参数名用 `lowerCamelCase`，与代码传参一致；参数值一律字符串化（数字也转字符串），保证两端渲染与持久编码一致；缺失参数时保留 `{name}` 占位（不吞掉，测试能发现）。带 JSX 标签的句子整句一条消息，用 `{slot}` 占位由 `<T>` 填充，不拆成多条拼接。
- **复数键按需使用**：只有英文需要区分单复数的条目才在 `en-US` 写 `<baseKey>_one` / `<baseKey>_other`（如 `{count} 个作品`），`zh-CN` 只写基础 key，两者视为同一个逻辑 key。选择规则两端一致：仅 `en-US` 且 `count` 参数等于整数 `1` 时取 `_one`，其余取 `_other`；不使用 `Intl.PluralRules`。已确认的真实用例：`library.tree.artwork-count`、`library.tree.group-count`、`library.trash.item-count`、`settings.external-artworks.count`、`authenticity.records.count` 等计数句；其余含计数的条目若英文可用无屈折句式表达，就直接写基础 key。
- 兜底链：当前 locale 表 → `zh-CN` 表 → key 本身；开发模式对缺失 key 只 `console.warn` 一次（`Set` 去重）。`zh-CN` 是源语言与最终兜底。
- 阶段一时 `en-US` 建空对象骨架（Rust 的 `include_str!` 要求文件存在），缺英文时回落中文；阶段一至三 `en-US` 允许缺项（守门脚本只校验已存在项），阶段四写齐后收紧为完整 `Record<MessageKey, string>` 并启用严格中英对齐。
- **跨端渲染测试向量**：新增 `locales/render-vectors.json`（不参与运行时，只给两端测试读取），覆盖中英查表、`{name}` 替换、缺失参数保留、缺失 key 回退、`_one`/`_other` 选择与参数字符串化；Rust 单测与前端单测都必须逐条断言同一输出，改渲染规则先改向量。

### 共享核心：`src-tauri/src/i18n/`、`src-tauri/src/error.rs` 与命令信封

新增与 `platform/`、`cancel.rs`、`digest.rs` 平级的共享核心模块，不动 `contracts/`：

新增目录 `src-tauri/src/i18n/`：

- `mod.rs`：导出 `Locale`（`ZhCn` / `EnUs`，`as_str()` 为 `"zh-CN"` / `"en-US"`）、`resolve_locale(preference: &str, system_tag: Option<&str>) -> Locale`（显式值优先；`"system"` 时 `system_tag` 忽略大小写以 `"zh"` 开头取 `ZhCn`，否则 `EnUs`，`None` 回退 `ZhCn`）、`UiKey`、`UiText`、`catalog`、`keys`。
- `catalog.rs`：`OnceLock` 懒加载两份表为 `HashMap<&'static str, &'static str>`（9 份 JSON 合并，启动解析约两千条的代价在毫秒内且只做一次）；`render(locale, key, params) -> Option<String>` 按兜底链渲染，做单层 `{name}` 替换，并按「英文且 `count` 为 1 取 `_one`，否则 `_other`（有变体时）」选择复数形式；`text(locale, key, params) -> String` 找不到任何译文时返回 key。编译产物内嵌文案表，locale 改动会经 `include_str!` 的依赖记录触发 Rust 重编译。
- `keys.rs`（生成物）：`#[derive(Clone, Copy)] pub(crate) struct UiKey(&'static str)`，提供 `pub(crate) const fn new(id: &'static str) -> Self` 与 `as_str()`；常量由 `gen-i18n-keys.mjs` 按 JSON 点分路径生成嵌套模块，不手写。错误构造函数、进度回调、`UiText::keyed` 只接受 `UiKey`，漏登记 key 由生成步骤、编译器和守门脚本共同拦截。无头进度 marker 直接用 `UiKey::as_str()` 作稳定阶段 id；非进度检查点的 stage id 放在 `src-tauri/src/stage_markers.rs` 的固定 ASCII 常量里，不进文案表。
- `text.rs`：
  - `UiText` 是唯一的跨边界结构化文本，`#[serde(untagged)]`：`Keyed { key: String, #[serde(default, skip_serializing_if = "BTreeMap::is_empty")] params: BTreeMap<String, String> }` 或 `Legacy(String)`。线上 JSON 形态因此是 `{ "key": "...", "params": { ... } }` 或纯字符串；前者用于新文案，后者用于旧持久值/无法解析的旧数据。
  - 构造：`UiText::keyed(UiKey)`、`.with_param(name, value)`、`.with_params(...)`；查询：`is_keyed()`、`key()`、`params()`；渲染：`render(locale) -> String`（`Legacy` 原样返回），`Display` 输出 `zh-CN` 渲染结果（供日志、headless、测试断言）。`Display` 保留中文输出，现有 `.contains("中文")` 断言与日志格式无需改写。
  - 持久编码：`StoredText` 编解码函数；新值编码为 `i18n:v1:` + 紧凑 JSON（`BTreeMap` 保证同值同串）；`decode_stored(raw: &str) -> UiText` 前缀不存在或 JSON 解析失败一律回落 `Legacy(raw.to_owned())`，绝不丢原文；编码只写 `Keyed`，新代码不再往这些列写明文中文。

新增 `src-tauri/src/error.rs`（领域与用例的 typed error）：

- `ErrorKind`（由 `CommandErrorKind` 上移改名，语义与序列化名不变；`app/command_runtime/error.rs` 重导出旧名保持既有导入可用）。
- `ErrorCode`：枚举或静态规格表，是 `code → (kind, retryable, 线上字符串)` 的唯一映射；每个 code 唯一决定分类和是否可重试，保留现有线上 code 字符串（`cancelled`、`shutting_down`、`repository_busy`、`settings_conflict`、`operation_failed`、`invalid_input`、`artwork_offline`、`repository_not_configured`、`repository_invalid`、`not_found`、`conflict`、`io_failed`、`repository_needs_upgrade`、`upgrade_decision_required` 等）不变；新增 code 只映射一次。
- `AppError { code: ErrorCode, text: UiText }`：`kind()` / `retryable()` 从 code 派生，不单独存可被覆盖的字段；不携带 `operationId`、`data`，不保存渲染后的 `message`（`Display` 按 `zh-CN` 渲染 `text`，仅供日志与现有中文断言）。
- 构造器按语义选 code（`invalid_input(key)`、`not_found(key)`、`conflict(key)`、`busy(key)`、`repository_invalid(key)`、`io(key)`、`unauthorized(key)`、`cancelled(key)`、`internal(key)` 等）；`.with_param` / `.with_params` 填参数；特殊 code 用命名构造或 `.with_code(ErrorCode::ArtworkOffline)`，不提供字符串版 `.with_code("...")`，不存在改了 code 却不同步 `kind`/`retryable` 的路径。
- 删除 `from_legacy`、`classify_legacy`、`From<String>` / `From<&str>`。`storage::ErrorClass` 与 `ClassifiedError` 退休：`storage.rs` 的数据库/IO 错误直接映射成 `AppError`（`DatabaseBusy`/`DatabaseLocked` → `repository_busy`，身份/版本问题 → `repository_invalid`，其余 `errors.storage.*` key 与 `{detail}` 参数）；`repository_lock` 的 `ARTWORK_OFFLINE_MESSAGE` / `ARTWORK_BUSY_MESSAGE` 等文案常量改为 keyed 错误构造（`artwork_offline`、`repository_busy`），调用点不再用文案判断离线/占用。
- **跨模块边界规则**：跨模块公开函数（被 app/usecases、命令或其他模块调用的领域公开 API）统一返回 `Result<_, AppError>`；模块内部实现可以使用模块私有错误类型，但必须在本模块公开边界转换为 `AppError`，不得越过模块边界，也不新增跨模块的第二套错误类型。当前唯一的模块内类型是认证模块的 `AuthenticityError`：枚举保留 `InvalidInput`/`Io`/`Image`/`Trustmark`/`C2pa`/`Json`/`Task`/`Other` 的内部语义，`#[error]` 不写中文前缀，提示文案由 `UiText`/`UiKey` 构造，取消用显式变体/构造点表达；类型可见性收窄为 `pub(in crate::authenticity)`（编译器阻止外部引用），`authenticity` 对外公开函数、`authenticity/commands.rs` 与 `app/usecases/authenticity.rs` 全部返回 `AppError`，在认证模块边界 `impl From<AuthenticityError> for AppError` 按变体映射 code 与 key。

命令与事件出口保留在 `app/command_runtime/error.rs`：

- `CommandError` 保留 crate 内既有字段与线上形态：`code`、`kind`、`message`、`retryable`、`operationId`、`data`，追加 `text: UiText`；`CommandErrorSummary` 同样追加 `text`（`AppEvent` v1 允许追加可选字段，`None` 时省略）。`kind`/`code`/`retryable` 从 `AppError` 的 code 映射复制；`message` 在 `From<AppError>` 时由 `text.render(ZhCn)` 生成，永远保留作日志、无头与前端兜底；`operationId` 由 `OperationCoordinator` 附加，`data` 只由需要附带结构化结果的适配器（目前是 headless 升级决策）附加。
- `From<AppError> for CommandError` 是唯一转换；`shutting_down()`、`settings_conflict()` 这类应用层专用错误在命令层构造（用对应 `ErrorCode` 配 keyed `text` 后包成 `CommandError`，测试保持原 code）。删除 `From<CommandError> for String` 与所有 `.map_err(String::from)`，命令出口只返回 `Result<_, CommandError>`。
- **全模块统一 typed 错误通道**：把 739 处 `Result<_, String>` 改为 `Result<_, AppError>`（领域模块只依赖 `crate::error` 与 `crate::i18n`，不依赖 `app::command_runtime`，也不把错误/i18n 放进 `contracts/`）；`app/usecases/*` 返回 `Result<_, AppError>`，删除 `map_err(CommandError::from)`；`backup::worker::BackupRunError::Failed(String)` 改带 `AppError`，`BranchFailure` 的 `error` 改 `AppError`、`reason` 改 `UiText`（阶段二），`RepositoryIntegrityProvider` / 进度回调等跨模块契约同步换 `UiText` / `UiKey`（进度在阶段二）。`storage::open_repository` 等公共入口签名一起换，编译器帮我们找齐全部调用点。`OperationCoordinator` 的执行闭包与 `backup::runtime` 的 typed 入口统一改为返回 `AppError`，coordinator 在 `execute_with_operation_id` 出口一次性转成 `CommandError` 并盖章 `operationId`、生成事件摘要与中文日志；需要直接返回命令错误的薄适配器（设置保存、启动路由等）自己做 `CommandError::from(app_error)`。
- **命令边界返回结构**：`app/workflows.rs`（20 个命令）、`app/cleanup_commands.rs`（4）、`app/settings/commands.rs`（9，含 `set_automatic_backups_paused`）、`app/startup.rs`（9）、`app/storage_commands.rs`（3）、`authenticity/commands.rs`（4）、`backup/commands.rs`（10）、`history/commands.rs`（5）、`lib.rs`（3）、`library/mod.rs`（17）、`pin_board/mod.rs`（23）、`pin_board/canvas_export.rs`（12）的 `Result<_, String>` 全部改为 `Result<_, CommandError>`，删除 `.map_err(String::from)`；命令适配器里的文件选择器授权、参数校验等 `String` 错误同步换成 `AppError`/`UiKey` 错误（`invalid_input(key)`）。headless 仍用 `Display` 的中文输出，行为不变；其适配器也走 `AppError` → `CommandError` 转换，CLI 参数与序列化等开发入口错误以 legacy 中文文本保留原消息，升级决策错误用 keyed 文案。前端 `src/shared/tauri.ts` 的 `CommandErrorFields` 增加 `text?: UiText`，`normalizeCommandError` 复制 `text`；`shared/errors.ts` 的 `errorMessage()` 阶段一继续用 `error.message`（中文显示不变），阶段三改为优先翻译 `error.text`、没有时回退 `error.message`，最终兜底 `errors.common.unknown`（中文表仍是「发生了未知错误」）。

### 成功态、DTO 与持久化文本

统一约定：DTO 上可本地化的文本字段直接就是 `UiText`（可空处 `Option<UiText>`），字段名不变；线上 untagged JSON 让旧字符串自然读成 `Legacy`，新值是 `{ key, params? }`。前端阶段二用最小 `translateUiText` 一次改完展示点，阶段三把同一函数接到语言 store；不存在 `*Text` 影子字段，也没有阶段三删除旧字段的轮次。例外只有两处：`CommandError.message` 永久保留作日志/兜底并新增 `text`；冻结 v1 的 `AppEvent.phase` 保留原字符串，进度事件追加可选 `phaseText`。除 `CommandError` 行在阶段一落地外，其余 DTO 与持久化改动在阶段二落地。

| 位置 | 阶段二（直接替换类型 / 结构化） |
| --- | --- |
| `CommandError` / `CommandErrorSummary` | 阶段一：加 `text: UiText`；`message` 保留中文并永久作为日志/兜底 |
| `SettingsSnapshot.warning`（`app/settings/state.rs`） | `AppState.warning` 与快照的 `warning: Option<UiText>`（`settings/model.rs` 的加载告警用 keyed 构造，`{detail}` 带原始错误）；前端用 `translateUiText` 渲染 |
| `StartupState.error`、`StartupSelfCheck.error`（`app/usecases/startup.rs`） | 改为 `Option<UiText>`；错误来自 `library::inspect_path` / 升级自检等 keyed 错误；`StartupSelfCheck.passed` 仍保留布尔语义 |
| `UpgradeReport.self_check` / `notes` / `failed[].reason`（`library/upgrade/mod.rs`） | `self_check` 改结构化 `Option<UpgradeSelfCheck { passed: bool, error: Option<UiText> }>` 直接替换字符串形式（前端未读取该报告字段，仅同步 `app/types.ts`）；`notes: Vec<UiText>`；`UpgradeFailure.reason` 直接为 `UiText`；`upgrade/mod.rs:827` 改读 `passed` |
| `ExternalArtworkDetail.detail` / `RelocationFailure.reason` / `UnreadableCandidate.reason` / `ExternalMoveReport.cleanupError` / `ExternalArtworkStorage.unavailableReason` | 字段类型直接改为 `UiText`（可空处 `Option<UiText>`），构造点换 keyed `UiText`；`external_admin.rs` 的 `classify_open_error` 改匹配 `AppError`/`UiKey` 的 key/code，不再 `contains` 中文 |
| `CleanupFailure.error`、`PendingCleanupEntry.last_error`、`ScanCandidate.reason`（`cleanup.rs`、`contracts/reference.rs`、`storage_overview` 扫描候选） | 字段直接改 `UiText` / `Option<UiText>`；`ScanCandidateFile.reason` 从 `&'static str` 改 `UiKey`（提供方如 `contracts/reference.rs` 用 key 常量），候选展示按当前语言渲染 |
| `ArtworkBranch.last_error` / `verify_error`、`HistoryNode.verify_error`（`history/model.rs`、`branches.rs`、`verification_repository.rs`） | 字段直接改 `Option<UiText>`（旧持久值读成 `Legacy` 显示原文，新值 keyed）；Rust 测试中依赖 `Option<String>` 的 `.contains` 改成 `to_string().contains` 或断言 key/code |
| 持久化写入点 | `branches.last_error`：`history/schedule_repository.rs` 的 `record_branch_failure` 两个分支（`BranchFailure` 改带 `UiText`，Ineligible 的相等比较见下）；`history_nodes.verify_error`：`VerificationWriter::record_error` 改收 `UiText`，`backup/restore.rs` 写校验错误处用 key 构造；`pending_file_cleanup.last_error`：`cleanup.rs:1117` 写 `StoredText` 编码，读取处（`:539`、`:653`）解码成 `UiText` 并直接输出；`artworks.migration_failed_reason`：`library/schema/split.rs` / 升级流程写编码值，`library/mod.rs`、`external_admin.rs` 读取处解码为 `UiText` |

持久化文本的三条细节：

- **校验结论分类不新增列**：`backup/restore.rs` 的校验失败文案按类别使用 `errors.history.verify.missing.*`、`errors.history.verify.unverifiable.*`、`errors.history.verify.damaged.*` 三组 key。`history/model.rs` 的 `classify_verify_failure` 改为 `classify_verify_issue(text: &UiText)`：`Keyed` 按 key 前缀判定类别，`Legacy` 保留现有 `VERIFY_MISSING_MARKER` / `VERIFY_UNVERIFIABLE_MARKER` / `os error 2` 兼容分支（旧行仍能正确归类）。`VERIFY_*_MARKER` 字符串不再参与新写入，旧标记只留在兼容函数和测试里；`SQL ... verify_error IS NULL` 的 SQL 语义不变。
- **升级状态文件向后兼容**：`UpgradeState.failed[].reason` 的持久类型改为 `UiText`，靠 untagged 反序列化旧字符串为 `Legacy`、新写入 keyed 对象；报告视图的 `UpgradeFailure.reason` 直接是 `UiText`。`UpgradeReport.self_check` 的 `"passed"` / `"failed: …"` 字符串与 `starts_with("failed:")` 判断全部删除，改结构化对象。
- **相等比较不依赖 SQL 字符串**：`record_branch_failure` 的 `Ineligible` 分支先把当前 `last_error` 解码成 `UiText`，在 Rust 里按 `UiText` 相等比较，再以编码后的 `StoredText` 写回；SQL 的 `last_error <> ?2` 只作并发下的幂等保护，不作为语义相等的唯一依据。`StoredText` 的 `BTreeMap` 保证同值同串，方便日志与排查。

### 进度与事件

- 进度回调从 `&str` 换为 `UiKey`（阶段二）：`app/command_runtime/events.rs` 的 `OperationObserver::progress(&self, key: UiKey, current, total)`、`app/command_runtime/coordinator.rs` 的 `report_progress` 与日志/事件发送、`backup/restore.rs`（含 `ensure_checkpoint_with_progress`、导出/重建进度闭包）、`backup/repository_backup.rs`、`library/schema/split.rs` 的 `before_artwork` 及其调用、`library/upgrade/mod.rs` 的 `run` 进度参数、`app/contracts.rs` 的 `RepositoryIntegrityProvider` / `progress` 回调、`app/usecases/{authenticity,backup,history,startup}.rs` 的闭包、`headless.rs` 的进度适配全部跟随。标签常量由 `gen-i18n-keys.mjs` 从 `zh-CN/progress.json` 生成到 `src-tauri/src/i18n/keys.rs` 的 `progress` 模块（如 `progress.restore.exporting`、`progress.backup.copying-files`、`progress.upgrade.checking`）。
- **无头 marker 写稳定阶段 id，不写展示文案**：进度阶段写 `stage <UiKey::as_str()> <current>/<total>`（`UiKey` 字符串本身是稳定 id）；`commit_marker`、`auth_checkpoint`、`projection_checkpoint` 改用固定 ASCII stage id 常量（如 `commit.uncommitted`、`auth.render`、`auth.encode`、`auth.sign`、`projection.after-apply`、`projection.before-clear`），不经过文案表。界面、日志与事件仍按当前语言从表渲染；日志继续中文。阶段二同步把 `tests/stress_support/mod.rs` 的 `Policy::at_stage`、`stress_cancel.rs` 最后一枚检查点的 `last_stage.contains("尚未提交")`、`stress_authenticity.rs` 的阶段匹配改成稳定 id，`stress_cancel` A0 继续由测试守护检查点数量与最后一枚 id；压测按 `docs/guides/validation.md` 只在发布前运行，但用例代码与 `validation.md` 的 marker 契约同步更新。
- `repository_backup.rs:600` 的 `label.contains("发布文件")` 改成 `key == keys::progress.verify.published-files`。
- 运行态：`BackupRuntimeStatus` 与 `BackupRuntimeTask` 的 `progressLabel` 字段类型直接改为 `Option<UiText>`（字段名保留，避免无谓协议改名；任务内部保存 `UiText::keyed(key)`）；前端阶段二用 `translateUiText` 渲染，阶段三随语言切换。`src/shared/backupRuntime.ts`、`shared/runtimeProgressContext.ts`、`app/RepositoryWriteBanner.tsx`、`shared/repositoryWriteState.ts`、`RuntimeProgressProvider` 同步更新。
- 进度事件：冻结的 `AppEvent.operationProgress.phase` 保留现有中文字符串（v1 兼容），追加可选 `phaseText: UiText`；事件节流比较按 key 做，日志里的 `label` 用 zh 渲染。`shared/appEvents.ts` 增加 `phaseText`；`useStartupController.ts:115,125`、`usePinBoardTransfers.ts:159` 的阶段文案与兜底（「正在备份仓库」「正在升级」「正在处理图片」）在阶段三改为用 `phaseText` 经 `translateUiText` 渲染，缺失时再回退 `phase`（这三个兜底也进 `zh-CN` 表）。
- `src-tauri/src/app/contracts.rs` 与 `contracts/backup.rs` 中把进度标签传给回调的签名同步改为 `UiKey`；`repository_backup.rs` 内传给 `progress` 的所有静态阶段也换成 key 常量。

### 前端 i18n 运行时

阶段二先落最小文本底座（零新依赖）：`src/shared/i18n/messages.ts` 只加载 `zh-CN` 表并提供 `getMessage`；`src/shared/i18n/uiText.ts` 导出 `UiText` 类型与 `translateUiText(text, locale = "zh-CN")`（字符串/`Legacy` 原样返回，keyed 按 `zh-CN` 渲染、缺失回退原文）。DTO 字段改为 `UiText` 的同时，前端展示点一次改完，不需要影子字段。阶段三在它之上补齐完整运行时：

- `messages.ts`：import `locales/en-US/*.json`，合并导出 `zhMessages`、`enMessages`（阶段三为 `Partial<Record<MessageKey, string>>`，阶段四收紧为 `Record<MessageKey, string>`）与 `export type MessageKey = keyof typeof zhMessages`。提供只读 `getMessage(locale, key)`。
- `store.ts`：模块级状态 `{ preference: "system" | "zh-CN" | "en-US", locale: "zh-CN" | "en-US" }`。`locale` **只由 Rust 下发**：`applySettings(language, resolvedLocale)` 用 `SettingsSnapshot.settings.language` 与 `SettingsSnapshot.resolvedLocale` 同步设置状态；不读 `navigator.language`，不在前端自行解析 `system`。`setPreference("zh-CN" | "en-US")` 只用于测试与需要固定语言的场景，直接设置 preference 与对应 locale，不接受 `"system"`。提供 `getLocale()`、`getPreference()`、`subscribe(listener)`、`useLocale()`（`useSyncExternalStore`）、同步写 `document.documentElement.lang = locale`；`resetI18nForTests()` 复位状态。不建 Provider，组件与直接渲染组件的测试无需包裹。
- `translate.tsx`：纯函数 `translate(locale, key, params)`（查表、复数 `_one`/`_other` 选择规则与 Rust 共用向量、单层 `{name}` 替换、缺失告警与兜底）；`useT()` 返回随 locale 换身份、可直接放进 `useMemo` 依赖的 `t(key, params?)`；事件处理器与 controller 用模块级 `t()`（基于当前 store 快照）；`<T id={key} params={...} slots={{ name: <node/> }} />` 渲染带嵌入标签的整句（把 `{slot}` 分段成 React 节点）。
- `format.ts`：`formatDateTime(ms, locale, options?)`、`formatDate`、`formatTime`（内部绑 `Intl.DateTimeFormat(locale)`）与可选 `formatNumber`；组件用 `useLocale()` 取 locale 传入。替换全部 11 处界面 `toLocaleString()` 与 `HistoryGraph.tsx` 的两处写死 `zh-CN`；`diagnostics.ts` 的日志时间戳保持不变。
- `uiText.ts`：阶段二的 `translateUiText(text, locale, fallback?)` 接入 store 的当前 locale，供所有 DTO 字段、`progressLabel`、`phaseText` 与 `CommandError.text` 渲染。`shared/errors.ts` 的 `errorMessage()` 阶段三读结构化 `text` 后在当前 locale 翻译，`error.message` 保留兜底。诊断日志里需要固定中文错误文本的调用点改取 `error.message`/后端中文，不经 UI 翻译。
- `index.ts`：统一出口（组件只从 `src/shared/i18n` 导入，不深挖内部文件）。
- 测试基建：新增 `src/testSetup.ts`，在 `vitest.config.ts` 配 `setupFiles`；**不伪造 `navigator.language`**，而是在每个测试前 `resetI18nForTests()` 并 `setPreference("zh-CN")`、每个测试后复位，直接控制真正影响渲染的 store 状态，使现有 341 处中文定位继续解析为 `zh-CN`。需要英文的测试用 `setPreference("en-US")`；涉及设置快照的测试 mock 补上 `resolvedLocale`（默认 `"zh-CN"`）。

代码侧约定：

- 组件内 `const t = useT()`；`useMemo`/派生标签把 `t` 放进依赖；不在 render 以外缓存旧语言字符串。模块顶层常量映射（如 `fileCleanup.ts` 的 `CLEANUP_REASON_LABELS`、`useSettingsController.ts` 的 `SETTINGS_PAGES`、各工具栏/菜单的 label 映射）改存 `MessageKey`，渲染时翻译；controller 事件处理用模块级 `t()`。
- 跨渲染周期保存的**后端结构化状态**（DTO 的 `UiText`、启动错误、校验错误、清理失败等）在 state 里保留 `UiText` 对象，render 时翻译，切换语言即时更新；命令失败上报的瞬时错误由 `errorMessage()` 当次翻译成 string 上报，若提示条停留期间切换语言，下一次刷新/操作即更新，不为此重写全部 controller 的错误状态类型。
- `title`/`aria-label`/`placeholder`/`alt` 等可访问性文案同样入表，不漏。
- 开发者文案不入表：`throw new Error("useAppRuntime 必须在…")`、`console.*`、`shared/diagnostics.ts` 的诊断日志正文保持中文，由守门脚本的上下文判定与少量文件级例外覆盖。

### 语言设置、启动与原生面

- `AppSettings`（`src-tauri/src/app/settings/model.rs`）加 `language: String`，默认 `"system"`，依赖 `#[serde(default)]` 容器级兼容旧设置文件，不升设置版本；`validate_settings` 校验取值在 `"system" | "zh-CN" | "en-US"` 内（错误 key `errors.settings.language.invalid`）。前端 `src/app/types.ts` 的 `AppSettings` 同步。
- **语言解析与下发**：`SettingsSnapshot` 增加 `resolvedLocale: String`（`"zh-CN"` / `"en-US"`）。Rust 在构建设置快照时（`app/settings/state.rs`）调用一次 `i18n::resolve_locale(&settings.language, platform::system_locale().as_deref())` 得到它并存进快照与运行态；`platform::system_locale()` 只在 Rust 这一处读取，前端与托盘都不各自取系统语言。托盘 `build_tray` / `refresh_tray_menu` 从同一份 `AppState`/快照读取 `resolvedLocale` 取 `app.tray.*` 文案，不再单独调用系统 API；前端 `useSettingsController` 收到快照后调用 i18n store 的 `applySettings(snapshot.settings.language, snapshot.resolvedLocale)`。系统语言变化后，两端都沿用上次快照的解析结果，直到下次读取/保存设置或重启，保证界面与托盘始终一致。
- 设置页：`src/app/settings/GeneralSettingsPage.tsx` 在「常规」新增「界面语言」下拉（选项「跟随系统 / 简体中文 / English」），写入 `draft.language`；保存走既有 `saveSettings`。
- 前端应用与启动顺序：`useSettingsController` 的初始 `load()` 成功拿到快照后，先 `applySettings(snapshot.settings.language, snapshot.resolvedLocale)` 再 `setSnapshot`（同一同步批次，避免子组件先用旧语言渲染一帧）；`save()` 成功拿到新快照后同样立即调用。`AppRuntimeProvider`（`src/app/AppRuntimeProvider.tsx`）在首次设置加载完成前不挂载 `AppShell`，只渲染无文字的启动底色（`src/styles/startup.css` 已有加载态样式可复用为纯容器）；首次加载失败时按 `zh-CN` 继续（不猜系统语言）。切换保存成功后界面即时重渲染，并同步 `document.documentElement.lang`；`index.html` 的 `lang="zh-CN"` 保留作初始值，运行期由 store 更新。
- Rust 侧系统语言与托盘平台能力：新增 `src-tauri/src/platform/locale.rs`，`system_locale() -> Option<String>`（Windows 用 `GetUserDefaultLocaleName`，`Cargo.toml` 的 `windows-sys` 增加 `Win32_Globalization`；非 Windows 返回 `None`，按平台层「能力缺失显式返回」规范在 `docs/guides/platform.md` 能力表登记）。托盘文案不再放 `tray_text` 硬编码表：阶段四把「显示窗口 / 自动备份 / 退出」三项中文搬入 `app.json`，`build_tray`（`src-tauri/src/lib.rs`）用运行态 `resolvedLocale` 经 `catalog::text(locale, keys::APP_TRAY_*, &empty)` 取三项文字；`TrayMenuState` 保存 `show`、`automatic_backups`、`quit` 三个句柄，`refresh_tray_backup_menu` 扩展/更名为 `refresh_tray_menu` 同时刷新勾选与三项文字；`build_tray`、`save_app_settings`（`app/settings/commands.rs`）、`set_automatic_backups_paused` 都走它。托盘提示 `Lilith Artworks` 是品牌名不动。

### 守门与测试基建

- `tools/ci/check-i18n.mjs`（Node，无新依赖；前端 TS/TSX 解析用已有 `typescript` 编译器 API 的 AST，避免正则误判注释/模板）。**阶段一就落地并接入 `tools/ci/local-ci.mjs` 与 `.github/workflows/windows-ci.yml` 的 `validate` 作业**，规则组按阶段启用：
  1. **JSON 完整性（阶段一启用）**：读取 `locales/zh-CN` 与 `locales/en-US` 全部 JSON，扫描原始文本查文件内重复 key（`JSON.parse` 会静默覆盖），校验 key 顶层段等于文件名 stem、key 格式合法、无空值；阶段一至三 en 只校验已存在项，阶段四起校验中英 key 完整对齐（含复数族规则：每个 zh 基础 key 在 en 有同名项或同时有 `_one` 与 `_other`；en 多出的 key 只能是某个 zh 基础 key 的复数变体）。
  2. **占位符一致（阶段一启用）**：每个已在 en 存在的 key 与 zh 的 `{name}` / `{slot}` 集合完全一致，阶段四覆盖全部 key。
  3. **生成 key 索引新鲜（阶段一起随 key 增加）**：运行 `node tools/ci/gen-i18n-keys.mjs --check`，按 `locales/zh-CN` 中 Rust 占有命名空间重新生成内容并与仓库里的 `src-tauri/src/i18n/keys.rs` 逐字比对，不一致即失败并提示重新生成；不再解析手写 key 声明。
  4. **Rust 通道扫描（阶段一/二）**：阶段一检查生产源码中错误通道不再含 `Result<_, String>` 用户错误、`contains("中文")` / `starts_with("中文")`、`classify_legacy` / `from_legacy`，错误构造点不出现中文字面量；阶段二加入进度回调与报告/持久化构造点不出现中文用户文案（运行日志宏延续中文，豁免）；测试文件豁免。
  5. **前端 AST 扫描（阶段三启用）**：扫描 `src/` 生产源码（排除 `*.test.*`、`testSetup.ts`），AST 中字符串字面量、模板字符串、JSX 文本/属性若含中文且不在例外清单则失败。例外只允许两类：AST 可判定为非用户可见的开发者上下文（`console.*` 参数、`throw new Error(...)` 参数）与少量文件级登记（`src/shared/diagnostics.ts`，条目必须写理由）；不为绕过扫描而逐条登记界面字符串。原计划在阶段三引入临时基线 `tools/ci/i18n-baseline.json` 逐模块棘轮；实际实现一次性完成抽取，未创建基线文件，直接按零违规强制。
  6. **搬运逐字审计（阶段一至三的搬表提交使用）**：`node tools/ci/check-i18n.mjs --migration-audit <base-ref>` 读取 `<base-ref>` 的旧源码与当前工作区源码/文案表，提取旧源码（Rust 与 TS/TSX，剔除测试与日志）中含中文的字符串/模板/JSX 片段，与当前源码新引用 key 对应的 `zh-CN` 值按 `{name}` / `{slot}` 切分后的静态片段做多重集比对（空白规范化后逐条比对）：漏搬、改字、多字、占位符吞字都会失败并列出文件与 key。该模式含在 `--self-test` 中：对合法样例通过，并验证把任意 zh 值改一个字后审计失败。
  7. 输出未使用 key 报表（告警不失败）。
- 测试：Rust 单测覆盖 `catalog`（中英查表、参数替换、缺失回退、缺失参数保留占位、与 `locales/render-vectors.json` 向量一致）、`UiText` serde（keyed/legacy 线形态）、`StoredText` 编解码往返与损坏输入回落 `Legacy`、`resolve_locale` 矩阵、`ErrorCode` → `kind`/`retryable` 全映射、`AppError` 构造与 `From<AppError> for CommandError`（`message` 为中文且 `text` 完整、code/kind/retryable 保持一致）、`AuthenticityError` 变体映射、旧持久值与旧 `state.json` 兼容、`verify_issue` 新旧规则；前端新增 i18n 单测（查表、参数、缺失回退、与同一份渲染向量一致、`<T>`、`useT` 切换重渲染、`translateUiText`、`errorMessage`、日期格式化、`resetI18nForTests`）与 `testSetup` 固定 `setPreference("zh-CN")`；前端还要有命令错误归一化后 `code` / `retryable` 生效的测试（`pendingSettle` / `renderer`）。新增或修改错误/进度分类断言优先断言 `ErrorCode`/`code`/`UiKey`/`text.key()`，不新增依赖中文消息子串的分类断言；现有 341 处中文定位与 178 行中文消息断言保持原样通过（中文表逐字搬运、`AppError`/`CommandError` 的 `Display` 仍输出中文）。阶段四补关键流程英文冒烟（见阶段四）。

## 阶段划分

四个大步，每步结束都能独立验证、界面保持可用；前三个阶段中文界面显示逐字不变，阶段四才暴露语言切换。

### 阶段一：错误契约、文案表骨架与命令出口

- **目标**：所有领域函数与用例的跨模块公开出口返回 `AppError`（带生成 `UiKey` 文本与稳定 `ErrorCode`），命令边界返回 `CommandError` 且 `code` / `retryable` / `text` 真正到达前端；错误通道不再读中文分类；界面中文显示不变。
- **范围与顺序**：
  1. 新建 `locales/{zh-CN,en-US}/` 九文件骨架（zh 的 `errors.json` 搬入现有 Rust 错误文案，其余 zh 文件暂为空对象；en 全部为空对象 `{}`）；新增 `src-tauri/src/i18n/{mod,catalog,keys,text}.rs`、`src-tauri/src/error.rs`（`ErrorKind`、`ErrorCode`、`AppError`）、`tools/ci/gen-i18n-keys.mjs` 生成 `keys.rs`；改 `app/command_runtime/error.rs` 保留 `CommandError` 信封并实现 `From<AppError>`，重导出旧类型名；删除 `from_legacy` / `classify_legacy` / `From<String>` / `From<&str>`。
  2. 按模块迁移 `Result<_, String>` → `Result<_, AppError>`（先 `storage.rs`、`contracts/`、`repository_lock.rs`，再 `library/`、`history/`、`backup/`、`authenticity/`、`pin_board/`、`cleanup.rs`、`storage_overview/`、`projection.rs`、`app/`）：退休 `ClassifiedError` / `ErrorClass`，认证模块保留模块内 `AuthenticityError` 并收窄可见性，对外公开函数/usecases/commands 改返回 `AppError`；删除错误通道里的中文子串分类（`classify_legacy`、`From<AuthenticityError>` 的 `contains("已取消")`）；每个错误点选对应 `UiKey` 与 `ErrorCode`，中文文案移入 `zh-CN/errors.json`。`classify_open_error`、校验结论分类与 `UpgradeReport.self_check` 属于报告/持久化文本，留到阶段二处理。
  3. 命令适配器全部改返回 `CommandError`（12 个文件、119 个命令），删除 `.map_err(String::from)`；`OperationCoordinator` / usecases 在出口统一转 `AppError` → `CommandError` 并盖章 `operationId`；前端 `shared/tauri.ts` 复制 `text`、`shared/errors.ts` 仍取 `message`，`pin-board/pendingSettle.ts` 与 `renderer.ts` 改判 `code === "repository_busy"` / `retryable` 并补测试（此前真实路径拿不到 code 的问题在此收口）。
  4. 守门脚本 v1 落地并接入 `tools/ci/local-ci.mjs` 与 CI `validate`（JSON 完整性、占位符、生成 key 索引检查、Rust 错误通道扫描、`--migration-audit` 与 `--self-test`）；用迁移审计核对阶段一每个搬表提交的 Rust 错误中文片段与 `errors.json` 逐字一致。
- **规模**：净新增约 1,500–2,200 行（以调用点改写与 `errors.json` 搬运为主，约三成机械替换）。
- **验证**：`cargo fmt --check`、`cargo test --lib`、`cargo build --features headless`（覆盖 headless 门控下的共享用例与适配器编译）、`npx tsc --noEmit`、`npm test`、`node tools/ci/check-i18n.mjs`、`node tools/ci/gen-i18n-keys.mjs --check`，搬表提交加跑 `node tools/ci/check-i18n.mjs --migration-audit <base-ref>`；新增 `AppError` / `ErrorCode` / `CommandError` / `catalog` / `UiText` 单测；现有 Rust `.contains("中文")` 断言只改依赖旧启发式分类的条目，其余保持通过以证明中文输出未变。
- **完成标志**：Rust 错误通道不再有 `Result<_, String>`、`contains("中文")` / `starts_with("中文")` 分类、`classify_legacy` / `from_legacy`；所有错误 key 在 `zh-CN` 表存在且 `keys.rs` 与表一致；GUI 命令失败时前端能拿到 `code` / `kind` / `retryable` / `text`；中文界面与现有测试无可见差异。

### 阶段二：进度、事件、持久化文本与报告 DTO 结构化

- **目标**：进度标签、事件阶段文案、持久化文本列与报告 DTO 全部换成 `UiKey` / `UiText`；校验结论与升级自检按 key 和结构判定；旧数据可读；DTO 字段直接改类型并以最小 `translateUiText` 渲染，界面仍显示中文且无影子字段。
- **范围**：
  - 进度通道改 `UiKey`（上节各文件），`progress.*` 文案搬入 `zh-CN/progress.json` 并重新生成 `keys.rs`，`repository_backup.rs:600` 按 key 比较；运行态 `progressLabel` 直接改 `Option<UiText>`、事件追加 `phaseText`、日志 zh 渲染；无头 marker 改稳定阶段 id 并同步更新 `tests/stress_support/mod.rs` 与 `stress_cancel` / `stress_authenticity` 的定位；`validation.md` 的 marker 契约同步。
  - 持久字段与报告 DTO 按上表直接把字段改为 `UiText` / 结构化形态，落地 `StoredText` 编解码、旧值兼容、校验 key 命名空间、`UpgradeReport.self_check` 结构化、`UpgradeState.failed[].reason` 兼容、`record_branch_failure` 解码后语义比较；`external_admin.rs` 的 `classify_open_error` 改为匹配 `AppError`/`UiKey` 分类，删除中文子串判断与相应旧测试断言。
  - 前端最小文本底座：`src/shared/i18n/{messages,uiText}.ts`（仅 zh 表 + `translateUiText`，字符串原样返回）；同步 `types.ts`、`shared/{appEvents,backupRuntime,fileCleanup}.ts` 与各展示点用 `translateUiText` 渲染，mock 里的旧字符串本身可作 `UiText` 继续使用；不建影子字段、不做字段删除。
  - 守门脚本阶段二规则：生成 key 索引检查覆盖 `progress.*`/`app.tray.*`（托盘在阶段四入表）、进度/报告 key 对齐与 Rust 进度/持久化通道无中文用户文案扫描；搬表提交跑迁移审计。
- **规模**：净新增约 700–1,100 行（含前端最小 `uiText` 与展示点修改）。
- **验证**：`cargo fmt --check`、`cargo test --lib`（新增 `StoredText` 往返/损坏回落、旧 `state.json` 兼容、`verify_issue` 新旧规则、DTO 字段 UiText 序列化测试）、`npx tsc --noEmit`、`npm test`、`node tools/ci/check-i18n.mjs`、`node tools/ci/gen-i18n-keys.mjs --check`、`--migration-audit`；压测用例代码同步更新但不在此阶段运行（按 `docs/guides/validation.md` 只在发布前执行）。
- **完成标志**：Rust 所有用户可见文案 key 在 `zh-CN` 表存在且生成索引一致；生产代码不再靠中文子串判断错误、进度、校验结论或自检状态；旧持久行与旧升级状态文件读取不失败；DTO 字段没有并存影子字段；中文界面与现有测试无可见差异。

### 阶段三：前端自建 i18n 与全量文案抽取

- **目标**：前端每一处用户可见文字都从 `locales/zh-CN/*.json` 查表；后端 `text` / `phaseText` / `progressLabel` / DTO `UiText` 的展示接到同一张表与 store；界面仍是中文，语言偏好暂不暴露到设置页。
- **范围**：
  - 在阶段二最小底座上补齐 `src/shared/i18n/{messages,store,translate,format,index}` 与 `<T>`，配套单测；`vitest.config.ts` 加 `setupFiles: ["./src/testSetup.ts"]`，setup 用 `setPreference("zh-CN")` 固定中文并在用例后复位；补齐 `locales/zh-CN/{common,settings,library,history,authenticity,pin-board}.json` 与 `app.json` 的前端文案（把前端约 1,514 条界面文案逐字搬入，仅补 `{slot}` / 参数命名；阶段一/二已建的 `errors.json` / `progress.json` 保持）。
  - 迁移 81 个前端文件（app 27、pin-board 23、authenticity 10、history 8、shared 8、library 5）与生成文案的 controller/model/常量映射文件（`fileCleanup.ts` 的原因映射、`repositoryWriteState.ts`、`useStartupController.ts`、`usePinBoardTransfers.ts`、`useSettingsController.ts` 的 `SETTINGS_PAGES`、`shared/format.ts` 周边等）；`HistoryGraph.tsx` 与 11 处日期调用换 `format.ts`；`errors.ts` 切到优先翻译 `text`；`uiText.ts` 接入 store 的 locale，`phaseText` 等展示按当前语言渲染。
  - 守门脚本启用前端 AST 扫描与临时基线棘轮，按模块迁移单调下调基线，阶段末删除基线并要求零违规；每个前端搬表提交跑 `--migration-audit <base-ref>` 证明中文逐字未改。
  - 保留例外：开发者错误、`console.*`、`shared/diagnostics.ts` 诊断日志不动。
- **规模**：净新增约 2,500–3,300 行（`zh-CN` 其余文案约 600–800 行，运行时与测试约 500–700 行，页面改写净增约 300–500 行）。
- **验证**：`npx tsc --noEmit`、`npm test`（现有 341 处中文定位全部保持通过）、`npm run build`、`cargo test --lib`、`node tools/ci/check-i18n.mjs`、搬表提交 `--migration-audit`；界面中文显示不变。
- **完成标志**：前端没有硬编码界面中文（守门零违规、基线已删除）；所有 error/progress/详情走表；测试 setup 用 store 显式固定中文且不再伪造 `navigator.language`；未引入任何新依赖；后端无字段删除遗留工作。

### 阶段四：英文文案、语言设置、托盘外围、文档与守门收口

- **目标**：界面可完整切到 English；设置里可切换语言并即时生效；界面与托盘共享 Rust 下发的 `resolvedLocale`；布局适配英文长度；英文冒烟与自动化守门、文档就位。
- **范围**：
  - `locales/en-US/` 九个文件写齐译文（约 1,600–1,800 条，含阶段一/二 Rust key 与阶段三界面 key），类型收紧为 `Record<MessageKey, string>`；需要单复数的条目写 `_one` / `_other`，中文表保持基础 key；建立术语表（如 branch=分支、history=历史、artwork=作品、pin board=素材板、final artifact=最终成品、repository=作品仓库）与译文自查清单；保持参数名、占位符、`{slot}` 一致；守门脚本切到严格中英对齐。
  - 语言设置：Rust `AppSettings.language` + `validate_settings` + 单测（旧设置缺字段默认 `system`、非法值拒绝）；`SettingsSnapshot.resolvedLocale`（Rust 唯一解析点）与前端类型；`platform::system_locale()` 仅由 Rust 快照构造调用；`GeneralSettingsPage` 下拉；`useSettingsController` 首载与保存时 `applySettings(language, resolvedLocale)`；`AppRuntimeProvider` 首屏门控与 `zh-CN` 失败兜底；设置页与 controller 测试（含 `system` 时界面与托盘使用同一 resolvedLocale）。
  - 托盘与平台：`platform/locale.rs`、`windows-sys` 加 `Win32_Globalization`、`resolve_locale`、`app.json` 托盘三项、`refresh_tray_menu` 从运行态读取 `resolvedLocale`；Windows API 单测/可降级测试与 `docs/guides/platform.md` 能力表更新；Rust 单测验证 `system` + `zh`/`en`/未知系统标签解析结果与快照一致。
  - 布局复核：按英文逐页走查（开始界面、通用/仓储/空间/外置作品/备份/素材板/调试设置页、作品树与对话框、历史、认证、素材板工具栏/右键菜单/空态/提示条），复核 `src/styles/` 下现有 `white-space: nowrap` 与固定像素宽度，修正换行、截断与最小宽度；不新增大改版式。
  - 英文冒烟测试（不必全量页面，覆盖关键路径）：`setPreference("en-US")` 或快照 `resolvedLocale: "en-US"` 后断言通用/仓储设置页文案、开始界面/启动错误、`errorMessage()` 走 `CommandError.text`、进度事件 `phaseText`、作品树与回收站对话框、历史分支状态与确认框、认证记录页、素材板工具栏/空态/传输提示条显示英文表值；错误断言同时检查 `code` / `kind` / `key`；新增测试不再用中文消息子串做分类断言。
  - 守门脚本全量严格运行，`tools/ci/local-ci.mjs` 与 CI `validate` 继续执行 `check-i18n`、`gen-i18n-keys --check` 与 `--self-test`。
  - 文档：新建 `docs/guides/i18n.md`（文案目录结构、key 命名与生成索引、Rust `UiKey`/`UiText`/`StoredText`/`ErrorCode` 约定、语言解析与 `resolvedLocale`、加文案/加语言流程、持久化编码与旧值兼容、渲染规则与测试向量、守门规则、迁移审计与例外边界）；`AGENTS.md` 与 `docs/architecture/ai-reading-guide.md` 加路由；`docs/README.md` 加索引；`docs/architecture/overview.md` 更新共享核心列表（新增 `i18n/` 与 `error.rs`，`contracts/` 仍只列出 provider 契约）与错误契约（跨模块 `AppError`、命令信封 `CommandError`、`ErrorCode` 唯一映射）、进度事件 `phaseText`、文本契约、语言解析单一真相源；`docs/modules/{library,history-and-backup,authenticity,pin-board}.md` 更新受影响 DTO 字段（直接 `UiText`）、错误字段、进度字段、持久化文本编码与「前端按中文分类」旧说明；`docs/guides/{platform,validation,logging}.md` 相应补充（`validation.md` 记录无头 marker 的稳定 stage id 契约）；根 `README.md` 用户向一句说明支持中英界面；`CHANGELOG.md` 的 `## Unreleased` 补一条。
  - 已知边界登记：在 `docs/planning/todo.md` 的长期项登记「用户文档/README、安装器描述与 NSIS 语言的本地化」，并写明以后 About/帮助页若加文档链接必须指向按语言提供的文档或不加链接。
  - 人工验收：按 `docs/guides/validation.md` 不做 GUI 自动化，由维护者在中文与英文/英文系统、手动切系统与手动切语言几种组合下逐页走查；确认界面与托盘语言一致；需要用户确认的仅「英文译文措辞」与「英文界面下的布局观感」。
- **规模**：净新增约 2,300–3,100 行：`en-US` JSON 约 1,600–1,800 行（含审校）、语言设置/托盘/平台约 300–450 行、守门脚本与测试约 200–300 行、布局约 50–150 行、文档约 200 行。
- **验证**：`npx tsc --noEmit`、`npm test`、`npm run build`、`cargo fmt --check`、`cargo test --lib`；本地跑 `node tools/ci/check-i18n.mjs --self-test` 与严格检查、`node tools/ci/gen-i18n-keys.mjs --check`；Windows CI 通过（不跑发布产物与压力测试组）；英文冒烟通过；人工走查清单由维护者签收。

## 已知债务与边界（明确接受）

| 事项 | 代价与边界 | 处理与后续 |
| --- | --- | --- |
| 持久化文本用 `i18n:v1:` + keyed JSON | key 名与参数序列化成为持久格式的一部分：改名 key 或改变参数结构会让旧值不再与当前期望相等；字段顺序靠 `BTreeMap` 固定，只保证同进程同值同串 | `Ineligible` 分支解码后按 `UiText` 语义比较再写回，SQL `last_error <> ?2` 只作幂等保护；key 改名要保留旧 key 别名或按 `Legacy` 读回；写入 `docs/guides/i18n.md` |
| `UiText::Legacy` 旧明文中文长期存在 | 旧行在英文界面仍可能显示中文；`migration_failed_reason` 等很少被覆盖的字段可能直到作品库重写都不变 | 接受，原因是不改 schema；新写入一律 keyed；未来若需要可在一次维护升级里做已知旧文案回填或一次性列迁移，本次不做 |
| 用户文档/README、安装器描述与 NSIS 语言 | 英文界面用户仍看到中文 README 与中文安装器描述；当前 About 页只打开 `licenses/` 目录「查看许可」，没有指向中文用户文档的链接 | 阶段四在 `docs/planning/todo.md` 长期项登记；以后 About/帮助要加文档链接时，必须指向按语言提供的文档，或不加链接 |
| 运行日志保持中文 | 英文界面用户的诊断日志仍是中文 | 接受：日志面向维护排查，`errors` 的 `message` 也固定中文以支撑日志与旧断言；诊断日志时间戳不随界面语言 |
| 事件 `phase` 字段冻结为中文 | v1 事件消费者仍读中文 `phase`，新字段 `phaseText` 并存 | 新前端读 `phaseText`，缺失时回退 `phase`；是否在 v2 移除 `phase` 留待以后评估 |
| 系统语言运行期变化 | 界面与托盘沿用上次设置快照的 `resolvedLocale`，不监听 OS 语言事件 | 需要下次读取/保存设置或重启生效；保证两端一致优先于即时跟随 OS 变更，以后需要再接入系统事件并同时刷新两端 |

## 风险与处理

- **双份文案源回流**：单一 `locales/` 是唯一来源，Rust 用 `include_str!` 读同一文件；`keys.rs` 由 JSON 生成并受 `--check` 守门，不再手写第二份 key；`UiKey` 类型让裸中文无法进入错误/进度通道；守门脚本卡中英 key 对齐、占位符一致与源码中文扫描。
- **翻译串到不该翻的地方**：key 只在 `locales/`，Rust 只引用生成的 `keys.rs` 常量；前端只引用 `MessageKey` 类型；开发者日志与异常由 AST 上下文判定与少量文件级例外豁免，例外清单不得膨胀成逐条界面字符串白名单。
- **界面与托盘语言不一致**：Rust 是 `system` 唯一解析点，`SettingsSnapshot.resolvedLocale` 下发前端，托盘读同一份运行态/快照；前端不读 `navigator.language`，不使用 `Intl.PluralRules` 等隐式 locale 行为；测试 mock 快照统一带 `resolvedLocale`。
- **两端渲染不一致**：同一套规则写进 `locales/render-vectors.json`，Rust 与前端测试都跑同一批向量；复数只用 `_one`/`_other` 简单规则，后续加语言时先扩充向量再改实现。
- **文案搬运改字或遗漏**：`--migration-audit <base-ref>` 对比旧源码中文静态片段与新 zh 表值做逐条多重集比对，搬表提交必跑；`--self-test` 验证审计能抓到单字改动；现有 341 处中文定位与 178 行中文断言作为界面回归补充。
- **无头 marker 漂移**：marker 使用稳定 stage id（`UiKey` 字符串或固定 ASCII 检查点 id），展示文案改动不影响压测定位；阶段二同步更新压测用例与 `validation.md`。
- **旧数据里的中文详情**：读取侧保留 `Legacy` 兼容，旧行在英文界面下仍显示中文，直到被新记录覆盖；这是不改 schema 的代价，已登记为债务。
- **旧升级状态文件**：`UpgradeState.failed[].reason` 用 untagged serde 兼容旧字符串；新增单测读取旧格式 JSON 不失败，避免升级中断后继续时报解析错。
- **测试只覆盖中文路径**：阶段四补关键流程英文冒烟；新增断言优先 `code`/`key`；测试 setup 用 `setPreference("zh-CN")` 直接控制渲染状态，不再伪造 `navigator.language` 或依赖 jsdom 默认 `en-US`。
- **英文变长撑破布局**：阶段四集中走查，允许给密集工具栏/弹窗增加最小宽度或允许换行，不重排版式。
- **启动闪语言**：`AppRuntimeProvider` 在首次设置加载完成前只渲染无文字底色；`useSettingsController` 在应用设置状态前同步调用 `applySettings`。
- **阶段规模大**：每阶段结束界面可用、测试全绿；阶段一先换错误通道、阶段二换进度/持久化/DTO（字段直接改 `UiText`，不产生删除轮次）、阶段三换前端文案，失败时能按通道定位，不把 178 行中文断言、739 处签名和 1,514 处界面文案混成一次回归。阶段一内部不留 `From<String>` 一类永久过渡：转换只在 `From<AppError> for CommandError` 一处，阶段一结束由编译器保证没有漏网字符串错误。
- **Rust 嵌入文案表的构建依赖**：`include_str!` 依赖仓库根 `locales/`，必须随源码一起提交；`locales/` 目录不允许被 `.gitignore` 或打包忽略规则排除；守门脚本与 `cargo test --lib` 都验证 JSON 可解析。

## 实施记录（2026-12-18）

- 阶段一至三：结构化 `AppError` / `CommandError` 与 `locales/` 文案表、进度/持久化/报告 DTO
  改为 `UiText`、前端 `src/shared/i18n/` 运行时与全量界面文案抽取。计划经两轮架构复核与
  第二轮审核报告整改定稿后进入阶段四。
- 阶段四：英文全量译文（`en-US` 收紧为编译期完整表）、语言设置与首屏门控、托盘多语言、
  守门脚本严格模式、错误文案里的文件角色标注 key 化、英文冒烟测试与英文长度加固。
- 收尾时补修英文界面仍露出中文的通道：仓库状态 `error` 字段改为 `UiText`，嵌套的
  `AppError` / `UiText` 参数统一走 `with_text_param`，转到库内回滚说明与目标目录清理结果
  改为 keyed 文案。
- 验证：`cargo fmt --check`、`cargo check --all-targets`、
  `cargo clippy --all-targets --features headless`（零告警）、`cargo test --lib`（745 通过、
  2 忽略）、`npx tsc --noEmit`、`npm test -- --run`（78 个文件、661 项通过）、
  `node tools/ci/gen-i18n-keys.mjs --check`、`node tools/ci/check-i18n.mjs` 与
  `--self-test` 均通过。
- 未纳入本轮：内部诊断文案（分块/容器格式、恢复链说明、无头 CLI）、用户文档 / README /
  安装器本地化与英文界面人工复核，登记在 `docs/planning/todo.md`。

## 附：落实位置索引

- 前端核心：`src/shared/i18n/`（阶段二先落 `messages.ts`/`uiText.ts`，阶段三补齐 `store.ts`/`translate.tsx`/`format.ts`/`index.ts`）、`src/shared/{tauri,errors,appEvents,backupRuntime,fileCleanup,format,runtimeProgressContext,repositoryWriteState}.ts`、`src/testSetup.ts`、`vitest.config.ts`、`index.html`、`src/app/types.ts`、`src/modules/{library,history,authenticity,pin-board}/types.ts`。
- 前端页面：`src/app/`（27 个含中文文件，含 `AppRuntimeProvider.tsx`、`useSettingsController.ts`、`SettingsDialog.tsx`、`settings/GeneralSettingsPage.tsx`、`startup/StartupScreen.tsx`、`startup/useStartupController.ts`、`RepositoryStoragePanel.tsx`）、`src/modules/pin-board/`（23，含 `pendingSettle.ts`、`renderer.ts`、`usePinBoardTransfers.ts`）、`src/modules/authenticity/`（10，含 `RecordList.tsx`、`RecordView.tsx`）、`src/modules/history/`（8，含 `HistoryGraph.tsx`、`HistoryControls.tsx`、`HistoryBranchView.tsx`、`HistoryModule.tsx`）、`src/modules/library/`（5，含 `LibraryDialogs.tsx`、`LibraryViews.tsx`）、`src/shared/`（8，含 `ConfirmDialog.tsx`）；样式 `src/styles/{index,startup,history,authenticity,pin-board}.css` 英文长度复核。
- Rust 核心：`src-tauri/src/i18n/{mod,catalog,keys,text}.rs`（新增；`keys.rs` 由脚本生成）、`src-tauri/src/error.rs`（新增：`ErrorKind`、`ErrorCode`、`AppError`）、`src-tauri/src/app/command_runtime/{mod,error,events,coordinator,types}.rs`（`error.rs` 保留 `CommandError` 信封与 `From<AppError>`）、`contracts/{backup,reference}.rs`（保持 provider 契约）、`src-tauri/src/storage.rs`、`repository_lock.rs`、`authenticity/error.rs`（保留模块内 `AuthenticityError` 并收窄可见性、映射 `AppError`）。
- Rust 领域：`src-tauri/src/library/`（`mod.rs`、`repository/{tree,discovery,external_admin,trash,import}.rs`、`schema/{split,probe}.rs`、`upgrade/{mod,state}.rs`）、`history/`（`model.rs`、`repository/{branches,graph,schedule_repository,storage}.rs`、`verification_repository.rs`、`schedule_summary.rs`）、`backup/`（`mod.rs`、`runtime.rs`、`worker.rs`、`restore.rs`、`repository_backup.rs`、`scheduler.rs`、`commands.rs`）、`authenticity/`（`mod.rs`、`error.rs`、`rendition/mod.rs`、`repository.rs`、`commands.rs`）、`pin_board/`（`mod.rs`、`canvas_export.rs`、`repository/*.rs`）、`cleanup.rs`、`storage_overview/mod.rs`、`projection.rs`、`contracts/reference.rs`。
- Rust 应用与原生：`src-tauri/src/app/workflows.rs`、`app/cleanup_commands.rs`、`app/storage_commands.rs`、`app/startup.rs`、`app/usecases/{startup,settings,backup,history,authenticity,library,pin_board,external_artworks,storage,cleanup}.rs`、`app/settings/{model,service,state,commands}.rs`、`app/contracts.rs`、`src-tauri/src/lib.rs`（托盘）、`src-tauri/src/headless.rs`（阶段 id 常量与 marker）、`src-tauri/src/platform/locale.rs`（新增）、`src-tauri/src/platform/mod.rs`、`src-tauri/Cargo.toml`（`windows-sys` 的 `Win32_Globalization`）。
- 文案表与生成物：`locales/zh-CN/{common,app,settings,library,history,authenticity,pin-board,errors,progress}.json` 与 `locales/en-US/` 同名九文件（新增）；`locales/render-vectors.json`（新增，跨端渲染测试向量）；`src-tauri/src/i18n/keys.rs`（由 `tools/ci/gen-i18n-keys.mjs` 生成的索引）。
- 工具与文档：`tools/ci/check-i18n.mjs`（新增，含 `--migration-audit` 与 `--self-test`）、`tools/ci/gen-i18n-keys.mjs`（新增）、`tools/ci/local-ci.mjs`、`.github/workflows/windows-ci.yml`、`src-tauri/tests/stress_support/mod.rs` 与 `stress_{cancel,authenticity}.rs`（marker 阶段 id 同步）、`docs/guides/{i18n,validation,platform,logging}.md`、`docs/architecture/{overview,ai-reading-guide}.md`、`docs/modules/{library,history-and-backup,authenticity,pin-board}.md`、`docs/README.md`、`docs/planning/todo.md`（边界登记）、`AGENTS.md`、`README.md`、`CHANGELOG.md`。
