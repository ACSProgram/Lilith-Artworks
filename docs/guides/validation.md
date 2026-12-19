# 验证策略

## 明确禁止

本项目禁止代理执行 GUI 自动化测试，包括启动桌面窗口进行操作、Playwright/Electron/Tauri 窗口驱动、截图和基于截图的视觉检查。界面视觉与交互由用户在阶段验收时手工检查。

同时禁止输入操纵：不得使用 `SendInput`、鼠标/键盘模拟、`pyautogui` 或注入式 `SendMessage` 等手段驱动真实光标与按键，也不得用自动化方式打开和操作应用窗口。允许的自动化手段只有程序化断言、HTTP 契约测试、进程外只读查询（`EnumWindows` / `GetWindowRect` 等）和纯计算复现。报告结论时只陈述断言结果，涉及视觉与手感的部分明确标注"待人工确认"。

前端不设硬性耗时门槛：`strokePerfProbe` 只验证输出结构与非负耗时，加绝对阈值会把机器噪声变成 flaky 断言；CPU 成本由维护者用手工探针复测，帧率由真实适配器人工确认。自适应强制全量（阈值分档、计数归零、重启后读取）已有 `backup/scheduler.rs` 的单元测试，不再另开无头端到端流程。

## 分层验证

- 允许 `npm run build`、`npm test`、`cargo fmt --check`、`cargo check` 和 `cargo test`，
  即依赖已经可以正常编译和运行测试，不再要求绕开重依赖。
- 不允许编译 release 产物（`cargo build --release`、`npm run tauri build`），
  也不允许启动应用本身做自动化操作；界面与手感仍由用户手工验收。
- 每次修改运行 `git diff --check`，检查补丁空白和冲突标记。
- 前端纯逻辑、请求竞态或交互状态变更运行 `npm test`；素材板范围可用 `npm run test:pin-board`。Windows CI 固定运行完整前端测试集。
- 改动涉及 `locales/` 文案表、生成的 `src-tauri/src/i18n/keys.rs`、Rust 错误通道或前端源码中的
  用户可见文案时，运行 `node tools/ci/gen-i18n-keys.mjs --check`、
  `node tools/ci/check-i18n.mjs` 与 `node tools/ci/check-i18n.mjs --self-test`；搬移中文文案到
  文案表时另跑 `node tools/ci/check-i18n.mjs --migration-audit <base-ref>`，核对旧源码
  （Rust 与前端 TS/TSX）的中文静态片段逐字保留在当前源码或 `zh-CN` 文案表中。
  `check-i18n.mjs`（实现拆在 `tools/ci/i18n/` 下）同时扫描前端生产源码 AST 中的硬编码中文
  （字符串、模板字符串、JSX 文本/表达式子节点、属性与界面字段）以及未登记的组件内联英文，
  跳过 `console.*`、`diagnosticsLog` 诊断日志与 `throw new Error(...)` 参数；前端新增界面文案必须
  进入 `locales/zh-CN/<module>.json` 并经 `src/shared/i18n` 的 `t()` / `useT()` 引用；`en-US`
  自阶段四起必须与 `zh-CN` 一一对应（缺译文即失败，不再靠中文兜底），`_one` / `_other`
  复数变体只写在 `en-US` 且必须成对。文件级豁免
  只能登记非界面文案并写明理由（当前见 `tools/ci/i18n/shared.mjs` 的 `FRONTEND_FILE_EXEMPTIONS`），不得为绕过扫描
  登记界面字符串。`--migration-audit` 与前端 AST 扫描需要 `npm ci` 安装过的 `typescript`；
  `--self-test` 会验证改一个字、占位符错配与未成对复数变体即失败以及前端扫描样本。
- **前端改动（含 `.test.ts(x)`）必须运行 `npx tsc --noEmit`**（全量约 15 秒）：vitest 用 esbuild
  转译、只剥离类型不做类型检查，测试文件里的类型错误运行时照常通过，只有 tsc 能发现；漏跑会让
  错误一直拖到 `npm run build`（tauri 的 `beforeBuildCommand`）才暴露，堵住发布流程。前端测试
  setup（`src/testSetup.ts`）用 `setPreference("zh-CN")` 固定文案语言并在用例后复位，不在用例中
  伪造 `navigator.language`。
- **多语言测试断言约定**：领域测试不把产品文案当成定位或断言依据。Rust 错误断言用
  `ErrorCode` / `AppError` / `CommandError` / `UiText` 的 `has_key` / `contains_key`（`cfg(test)`
  辅助，能递归检查嵌套 `UiText` 参数），确需验证机器生成标题时按语言取
  `catalog::text_of(locale, key)` 而不是硬编码中文 / 英文 / 日文；只有 `i18n` 模块自身的渲染
  测试与前端 `catalogSmoke.test.tsx` 保留精确译文快照。前端测试用角色、`t("key")`、
  ASCII fixture 或 `data-testid` 定位，不写用户可见的产品中文文案（内部解析器异常断言与夹具数据可保留原样）；目标语言冒烟用例在用例内
  `setPreference(locale)`，按 `UI_LOCALES` 遍历目标语言，断言 `messagesByLocale[locale]` 的表值
  且不残留源语言，结束后复位；历史页有按 `UI_LOCALES` 遍历的 locale 冒烟，素材板在
  `catalogSmoke.test.tsx` 里覆盖工具条与页提示的目标语言渲染。
- 数据库变更使用临时目录与临时 SQLite 文件测试，不读取或修改用户真实仓库。如引入 schema 迁移，迁移 SQL 先在仓库数据库副本上用只读脚本核对效果，再进入 `library/schema/`。
- 文件提交/恢复测试使用小型确定性样本，重点验证哈希、原子发布、不覆盖和取消边界。
- `backup` 模块的单元测试含**确定性属性测试**（固定种子随机版本链与随机提交/恢复序列，
  断言「恢复任意历史节点都与提交当时的字节逐字节一致」）与**磁盘写满注入**（注入写入器在
  真实快照写入路径上返回 `ErrorKind::StorageFull`，断言干净失败、仓库不受影响且可重试）。
  两者不引入新依赖、随 `cargo test --lib` 运行、秒级完成，因此进 Windows CI。
- **升级路径的中断矩阵与夹具冻结**：`library/upgrade/fault.rs`（只在测试构建生效）提供 11 个
  命名注入点，`upgrade/tests.rs` 逐点武装——提交路径与 `cleanup_committed` 各自的「清理中」
  都在用例里真的触发过——断言旧仓库在中断前后逐表行数与内容摘要一致（不是只看能否打开）、
  构建阶段残留可清理、移库/替换失败可重试、替换后缺少 `done.json` 按 `upgrade_batch_id` 恢复。
  迁移夹具为作品种上成品、认证、素材板、历史边、清理队列与整仓备份记录，升级后逐表比对源库
  行数、关键字段与清理队列分流；带真实 ChunkFile 容器的历史节点逐个 `restore`，容器摘要、
  块数与容器大小都与种子值等值比对，而不是只验摘要长度。注意：注入返回错误而不是强杀进程，
  磁盘中间态一致，但维护租约会在展开时释放；租约过期接管由 `repository_lock` 自己的测试覆盖。
  旧布局夹具冻结在 `src-tauri/tests/fixtures/upgrade/v1..v6.sql`，日常测试只读；确实要更新时
  运行 `cargo test --lib regenerate_frozen_migration_fixtures -- --ignored`，审阅 diff 后再提交。
- `src-tauri/tests/scope_guard.rs` 是**纯文本守护**（不启动进程、不建临时目录，因此不写
  `headless` 门控）：扫描生产源码，禁止绕过 `ArtworkHandle` 直接 `join` 作品库文件名；确属
  复制/暂存或候选目录的例外必须登记在 `ALLOWED` 并写明理由。它还带一条反向自检，保证判定
  本身不会永远通过。
- **四个解析器各有一组确定性畸形输入模糊**（`chunk_file` 快照/增量容器、`pin_board::dds`
  DDS 头、`authenticity::c2pa` 清单、`app::settings` 设置文件），生成器集中在 `src-tauri/src/fuzz_support.rs`
  （只在 `cfg(test)` 下编译，亦是 `backup::test_support::Rng` 的实现）。断言的是「不受信任的
  字节不能换来 panic / 越界 / 无界分配 / 无限循环」：被接受的容器必须自洽（块数量不超过文件容量、
  可物化且长度等于声明值），被接受的 DDS 尺寸必须落在声明上限之内，解析失败的设置文件必须被
  **原样保留**。同样零新依赖、秒级完成、随 `cargo test --lib` 进 CI。
- `app/settings/state.rs` 的单元测试覆盖「**长写任务持仓库操作锁期间，只读命令仍能作答**」这一并发
  承诺：写线程持排他锁并停住，读线程走共享读租约，断言读在超时内返回（若读路径错误地取了排他
  锁，会以超时失败而不是无限挂起）。同处还覆盖「切换仓库会等活跃租约」。
- 仓库内**主库文件本身**被改坏（非数据库内容 / 清空）时的干净失败由 `stress_damage` 的 R3/R4
  覆盖，与该组的 R1/R2（快照/增量内容损坏）互补——两层校验都打不开主库时也应给出可行动的错误。
  R7 补上「**旧快照已损坏、工作文件内容又发生变化后再提交**」这一组合：提交必须给出指向损坏
  snapshot 的可读错误、历史不推进、无半成品落盘，仓库可重开且恢复旧节点仍被拒绝。
- `backup/chunk_file/` 与 `backup/restore.rs` 只依赖 sha2、zstd、tempfile（restore 另需 history/storage 少量接口），可以在仓库外用只含这几个依赖的轻量 crate `#[path]` 引入编译并运行其测试；这是重依赖边界内验证分块与物化逻辑的标准做法。
- `trustmark` 经 `ort-sys` 的构建脚本从 pyke CDN 下载预编译 ONNX Runtime，因此**全新环境首次构建需要网络**。改动依赖版本后必须重跑 `npm run legal` 并提交 `licenses/THIRD_PARTY_LICENSES.html`。

## 压力测试：便宜的分组进 CI，昂贵的仍只在发布前运行

`src-tauri/tests/` 下的十二组压力测试（`stress_cancel` 取消边界、`stress_crash` 跨进程强杀、
`stress_large` 大文件端到端与大文件中断（含 C9 并行管道中间强杀与残留自动清扫、过期孤儿
快照的「扫描 → 确认清理 → 再扫描为 0」闭环、C10 的 4 MiB 管道切换边界）、`stress_scale`
规模与灾备与参数边界、`stress_cleanup` 崩溃孤儿
回收闭环、`stress_pin_board` 画板 DDS 完整性、笔迹 BLOB 边界与批量读写、`stress_authenticity`
认证发布内存与回读、`stress_damage` 快照/增量/主库的损坏检测与恢复（含随机化单点损坏、画板
DDS 损坏与损坏后内容变化再提交 R7）、`stress_format` ChunkFile 格式矩阵——合成 `.clip`
容器感知分块（tile 结构 / 无 tile / 截断回退 CDC）与 v1/v2 混存仓库的提交、恢复、检查点与
跨格式物化，断言用磁盘事实（ChunkFile 公共头的版本 / chunker / adapter 字节，delta 先过 zstd
解压）逐提交核对、`stress_concurrency` 多进程哨兵锁、高频命令与多操作交错（写 + 读、读 + 读、
真并发结构写 + 全库校验、写哨兵持有期间全库校验的明确拒绝）、`stress_input` 输入域极值与路径
边界、`stress_bench` 核心算法性能基准（含笔迹批量读写））都以**真实可执行文件**驱动，只通过
命令行、stdin 与磁盘事实断言。

- **由 `headless` feature 门控**：所有会启动子进程的测试目标（当前就是全部 `stress_*.rs`）
  都以 `#![cfg(feature = "headless")]` 开头，不带该 feature 时它们编译为空目标。因此
  `cargo test`（包括裸跑）既不会构建无头二进制、也不会启动任何被测进程。原因：`cargo test`
  会自动发现并运行 `tests/` 下的**每一个** `.rs` 文件，文件放在那里就等于默认参与裸
  `cargo test`；而在没有该 feature 的构建上 `--headless` 会被忽略、应用直接以 GUI 启动
  （debug 档加载 `devUrl`，没有 `npm run dev` 时就是一个「找不到网页」的窗口）。被测二进制
  在启动子进程前会做一次 `--headless help` 探针，指向未启用该 feature 的构建会立即报错终止，
  而不是把 GUI 拉起来。
  **新增会启动子进程的集成测试时必须同样在文件开头写 `#![cfg(feature = "headless")]`**：
  `tests/gate_guard.rs` 会扫描 `tests/` 顶层全部 `.rs`（守护自身除外），对出现
  `stress_support`、`CARGO_BIN_EXE_` 或 `Command::new` 的目标断言这一行存在；不带门控的纯逻辑
  集成测试不受此限制（否则它们会在裸 `cargo test` 下被编译为空、永远不运行）。缺了会直接失败
  （该守护测试自身不带门控，因此在裸 `cargo test` 下就运行），把「漏写门控 → 裸 `cargo test`
  拉起 GUI」这类事故挡在提交前。
- **交互检查点只出现在边界，热循环只做静默观察**：取消观察分两层（`CancelToken::is_cancelled`
  与 `CancelToken::observed`）。显式边界（提交、恢复、精简、检查点、灾备的阶段边界）仍发一枚
  交互检查点，写一行 marker、并在 `--cancel-on-stdin` 下阻塞等判定；分块主循环（`ChunkTask`）
  只读「取消是否已被判定」，不发 marker、不阻塞。因此**检查点序号与阶段数量由边界决定、与
  文件分成多少块无关**，marker 文件也不会随处理字节数膨胀（进度驱动的 `stage` 行同理，只在
  阶段名切换时写，不按块追加）——测试因此可以按固定序号强杀/取消，
  且删除或新增一处边界时会同时改变序号（改测试的定位断言时要连注释一起核对）。边界判定的取消
  会被热循环在下一次静默查询时立刻看到，取消延迟不回退。
- **提交路径的检查点序号集中在一处，并由测试自己守护**：`tests/stress_support/mod.rs` 的
  `COMMIT_AFTER_PUBLISH_CHECKPOINT` / `COMMIT_TRANSACTION_CHECKPOINT` / `COMMIT_CHECKPOINTS`
  是强杀与取消用例的唯一定位来源（依次为：载入分支后、快照落盘后、缩略图提取后、发布前、
  发布后、事务内标记点）。`stress_cancel` 的 A0 会在边界数量或最后一枚的阶段 id 变化时先失败，
  提示同步这几个常量与相关注释；事务内标记点由 B4 按稳定阶段 id（`commit.uncommitted`）定位，
  不依赖序号。2026-10-19 的缩略图边界就是因为只改产品、没改序号而让 B1/B4/B5 杀错了位置。
- **无头 marker 的阶段 id 是稳定 ASCII 键**：无头检查点的固定阶段 id 常量集中在
  `src-tauri/src/stage_markers.rs`（`headless.rs`、认证发布与投影调用点共用）：
  `commit.uncommitted`、`auth.render`、`auth.encode`、`auth.sign`、`projection.after-apply`、
  `projection.before-clear`，`stress_support` 与各 `stress_*.rs` 按这些 id 匹配，不随中文
  文案调整；进度驱动的 `stage` 行使用进度 key 本身（如
  `stage progress.backup.copying-files 0/total`、`stage progress.backup.full-scan 2/3`），
  测试按 `progress.*` 键前缀匹配，不按中文阶段名。改 `progress.json` 的文案不影响测试；改
  `stage_markers.rs` 的常量或进度 key 时必须同步 `stress_support` 和各压力测试。
- **投影重放的标记点默认关闭，只给专用用例**：`projection.rs` 的 `apply_split_artwork` 有两枚
  测试专用边界（根库投影已应用、待处理行未删除；待处理行已删除、脏标记未清除），是重放唯一
  可能留下半应用状态的位置。它们与其他标记点同一机制，但只在测试显式传
  `--projection-checkpoints`（`stress_support::Spawn::projection_checkpoints`）时写 marker：
  投影重放发生在每条命令的仓库打开路径上，默认发 marker 会让所有按序号定位的取消用例整体错位。
  打开后它们接在提交的 6 枚检查点之后（`PROJECTION_AFTER_APPLY_CHECKPOINT` /
  `PROJECTION_BEFORE_CLEAR_CHECKPOINT`，阶段 id 为 `projection.after-apply` /
  `projection.before-clear`）。A7 钉住这条序号契约，A8 用同一组常量按序号定位，B6/B7 按阶段
  id 强杀并只在首轮核对序号，`stress_crash` 里各重复 20 次以确认不依赖时序运气。
- **按成本分层**：**九组便宜的分组（`stress_cancel` / `stress_crash` / `stress_cleanup` /
  `stress_damage` / `stress_format` / `stress_pin_board` / `stress_authenticity` /
  `stress_concurrency` / `stress_input`，2026-12-06 本地实测约 26 秒；含投影重放窗口
  B6/B7 的 20 次重复后仍在这个量级）进 Windows CI**，日常改动因此获得自动回归保护；
  **`stress_large`（数十分钟到两小时，视档位）、`stress_scale`（约 1 分钟）与 `stress_bench`
  仍只在发布前手动运行**
  ——前两组依赖大量磁盘与时间，`stress_bench` 是性能基准，
  数值需要人工解读（见其文件头与本节的环境变量）。
- **`stress_baseline` 已于 2026-10-21 退役删除**：它是 0.3 阶段 0 的一次性采集，不是长期门槛；
  历史数值归档在 `docs/planning/archive/records/2026-10-18-0.3-baseline.md`，长期回归对照用 `stress_bench`。
- **日常开发只在改动范围内运行轻量检查**：`npm test`、`npx tsc --noEmit`（前端改动时）、
  `cargo fmt --check`、`cargo check`、`cargo test --lib`、`git diff --check`，以及文案表/错误通道
  改动时的 `node tools/ci/check-i18n.mjs` 与 `node tools/ci/gen-i18n-keys.mjs --check`；
  改动触及 `headless` feature 门控文件（`headless.rs` 或 usecases 等）或共享错误契约时，
  加跑 `cargo check --features headless`（提交前建议 `cargo build --features headless`，
  与 CI 的 headless 构建一致）。`cargo clippy --all-targets --features headless` 当前零告警，
  改 Rust 时可以顺手跑一次；它还不是门禁，零告警是现状而不是新增门槛。CI 已覆盖的九组
  不必在本地反复跑；**其余分组不要顺手运行**——即使到了收尾、整理、提交前的阶段也一样。
- **昂贵分组的耗时与磁盘是设计属性而不是卡住**：测试以真实落盘路径执行，覆盖「逻辑文件大小 ×
  单次改动量」的四象限；`stress_large` 的 `large` 及以上档位单次运行常以十分钟计，峰值磁盘占用
  可达数 GiB，`extreme` 档（4 GiB 文件、每次改 1 GiB）接近十几 GiB，`manual` 档（8 GiB 文件、
  每次改 2 GiB）约 25–32 GiB、0.2.0 实测单次约两小时（2026-10-25 在 0.3.0-beta.1 上为
  3770.9 s，约 62.8 分钟）。2026-10-17 那一轮（当时十一组，`stress_baseline`
  尚未加入）+ C 组五个档位整轮实测约 3 小时（一个 16 逻辑核 / 32 GiB 内存的桌面机，空闲磁盘
  ≥ 77 GB；自该轮起 C7 随五个档位并行运行、与其余场景争用磁盘，是耗时较此前约 95 分钟上升的
  主因）。2026-10-25 在 0.3.0-beta.1 的 release 无头构建上完成含 `manual` 的全量复跑：五档各
  10/10 通过，`manual` 在 40 GiB 磁盘预算内跑完；各档墙钟与 C 组数值见
  `docs/guides/stress-test-evidence.md` 的「2026-10-25 复跑摘要」。
- **昂贵的分组只在准备发布、需要产出或更新 `docs/user/stress-test-report.md` 的实测数据时运行**，
  并由维护者显式发起；需要跑时先确认档位与磁盘预算。
- **大文件档按磁盘预算并发执行**：`stress_large` 的场景通过 `scenario_slot` 按「预计峰值磁盘」
  准入，可多个并行，但保留峰值之和不超过 `LILITH_STRESS_DISK_BUDGET`（默认 24 GiB），并发数
  不超过 `LILITH_STRESS_JOBS`（默认可用核数）。这样在有磁盘余量的机器上充分利用多核——
  被测子进程是单线程的，串行只会用一个核——同时避免盲目并行把磁盘写满。
- **墙钟不能作为跨版本性能标准**：正因为上面这条与 `cargo test` 默认并行跑测试函数，同一台机器
  上会同时跑多个单线程被测进程，「整机 CPU 占用」随并发场景数变化、「单次操作墙钟」被调度拉长。
  2026-10-18 的实测差异是 2.3–4.1 倍（同一基准并行时 P1 单次提交 121.6 ms、P3 导入 1450.7 ms；
  `--test-threads=1` 后 53.7 ms / 353.0 ms）。因此：`stress_bench` 的数字**只认
  `--test-threads=1` 采集**，且只在同一机器、同一构建档内比较；跨版本谈快慢不要引用群跑墙钟。
- **`stress_bench` 同时记录子进程 CPU 时间**：每次子进程调用在退出后、句柄关闭前读一次
  `GetProcessTimes`（用户 + 内核），与墙钟一起写进 `<target>/stress/report.jsonl` 和
  `tests/perf-baseline.json`（`场景::标签` 是墙钟，`场景::标签#cpu` 是 CPU 时间）。CPU 时间
  不含进程被剥夺的时间，因此不受调度排队影响（整机饱和时的缓存争用仍会抬高它）；但它**看不见
  磁盘等待**，所以只能回答「是不是更费 CPU」，不能替代墙钟回答「用户等了多久」，两者都要看。
  两个已知限制：一是 Windows 的 CPU 时间按 15.625 ms 的时钟中断记账（实测同一操作报出
  `0 / 15.6 / 31.3` 这类离散值），因此**基线低于 50 ms 的测量只记录、不参与严格比对**；二是
  多线程阶段（认证发布的 TrustMark / 编解码）的 CPU 时间是各线程之和，会**大于**墙钟，这是
  「总算力」口径而不是错误。周期计数（`QueryProcessCycleTime`）只随失败诊断输出，不进基线
  ——跨机器不可比，混合核机器上还受调度到哪类核影响。度量只用已有的 `windows-sys`（为此开启
  `Win32_System_WindowsProgramming` 这一 feature），**不引入新 crate**，也不改产品代码。
- **基线绑定机器**：`tests/perf-baseline.json` 的顶层 `machine` 字段记录采集基线的机器
  （CPU、内存、系统版本与构建档组合），由维护者维护——`LILITH_STRESS_PERF_UPDATE=1` 只改写对应
  构建档的表，不动这个字段。仓库里当前的一份是维护者本机（i5-13490F / 32 GB / Windows 11）
  上的 release 测量；换机器后请核对严格门是否仍通过，而不是把它当成跨机器标准。
- 运行方式（构建无头入口、档位选择、环境变量与输出文件）见下方「运行方式」；各档位的实测数据、
  磁盘需求与墙钟见 `docs/guides/stress-test-evidence.md` 的「运行成本」一节。
- **断电持久性不做自动化验证**：测试用 `Child::kill()` 终止进程，它不触及操作系统与磁盘的
  缓存、也不保证目录项落盘，结构上无法覆盖「断电后已提交数据是否仍在」。该保证由操作系统、
  磁盘与 SQLite `synchronous = FULL` 声明承担，保留为声明/人工项，不列入自动化目标。

### 运行方式

被测对象是**带无头入口的二进制**，必须先用 `--features headless` 构建出来（该入口不进发布
产物）。运行命令由 `headless` feature 统一开闸：它既构建无头入口，也让 `tests/stress_*.rs`
参与 `cargo test`。

**无头构建与 GUI 构建共用同一个 `src-tauri/target/`，不单独占目录，也不复制产物。**
`headless` 是空 feature（不改变任何依赖的特性），因此开关它**只重编本仓库的 lib、bin 与引用
lib 的测试目标，依赖的指纹不变、不会被重编**；代价只是每次在 `tauri dev` 与
`cargo test --features headless` 之间切换时付一次本 crate 的重编译。不带该 feature 的构建里
无头入口整体不存在，发布产物逐位不变；带该 feature 的二进制则是**超集**——不传 `--headless`
时它就是正常 GUI 程序，因此不存在「同名文件被无头版本覆盖、拿错产物」的风险。真要隔离编译
缓存，用 `--target-dir` 或 `CARGO_TARGET_DIR` 即可，测试产物会跟着本次 target 目录自动走
（见下）。

```text
# 1. 构建带无界面入口的二进制（该入口不进发布产物）
cd src-tauri
cargo build --release --features headless

# 2. 建议把测试指向发布档：峰值内存、存储放大与耗时才有参考价值
LILITH_STRESS_BIN=target/release/lilith-artworks.exe \
  cargo test --features headless --test stress_large

# 3. 选择档位（默认 default；大文件档需要相应磁盘与时间）
LILITH_STRESS_TIERS=extreme LILITH_STRESS_BIN=... \
  cargo test --features headless --test stress_large

# 4. 便宜的分组（MiB 级文件，秒级）：这些已在 Windows CI 中，本地一般不重复跑
cargo test --features headless --test stress_cancel
cargo test --features headless --test stress_crash
cargo test --features headless --test stress_cleanup
cargo test --features headless --test stress_damage
cargo test --features headless --test stress_format
cargo test --features headless --test stress_pin_board
cargo test --features headless --test stress_authenticity
cargo test --features headless --test stress_concurrency
cargo test --features headless --test stress_input
cargo test --test gate_guard

# 5. 规模（约 1 分钟，数百子进程）与性能基准（数值需人工解读；基线/比对用单线程采集）
cargo test --features headless --test stress_scale
cargo test --features headless --test stress_bench -- --nocapture

# 6. 性能基线的更新与回归门（默认只记录，见「可调环境变量」）
#    脚手架是 debug、被测二进制是 release 时必须显式指定 PROFILE，否则数字记到 debug 档
LILITH_STRESS_PERF_UPDATE=1 cargo test --features headless --test stress_bench -- --test-threads=1
LILITH_STRESS_PROFILE=release LILITH_STRESS_PERF_UPDATE=1 \
  cargo test --features headless --test stress_bench -- --test-threads=1
LILITH_STRESS_PERF_STRICT=1 cargo test --features headless --test stress_bench -- --test-threads=1
LILITH_STRESS_PROFILE=release LILITH_STRESS_PERF_STRICT=1 \
  cargo test --features headless --test stress_bench -- --test-threads=1

# 7. 认证大图（16K 源图）：只在 extreme 及以上档位运行，否则 G1/G2 明确跳过
LILITH_STRESS_TIERS=extreme cargo test --features headless --test stress_authenticity
```

可调环境变量：

- `LILITH_STRESS_TIERS`：档位（`default`/`large`/`heavy`/`extreme`/`manual`），默认 `default`。
- `LILITH_STRESS_BIN`：被测可执行文件，建议指向发布档。
- `LILITH_STRESS_DISK_BUDGET`：磁盘峰值上限（接受字节数或 `KiB/MiB/GiB/TiB` 后缀，默认 24 GiB）。
  **跑 `manual` 档必须显式调高**：该档的 `peak_disk_floor` 本身（3 × 8 GiB + 64 MiB ≈ 24.06 GiB）
  就已超过默认的 24 GiB，不改会把整个 C 组记为**跳过**（`record_skip`，报告里是 `skipped`）而不是
  失败。用 `LILITH_STRESS_DISK_BUDGET=40GiB`——C6 大改动场景的预计峰值约 32.2 GiB，是五档里的上界。
- `LILITH_STRESS_JOBS`：并发场景数上限（默认可用核数）。
- `LILITH_STRESS_PERF_UPDATE=1`：`stress_bench` 把本次测量写入 `src-tauri/tests/perf-baseline.json`
  对应构建档（`debug` / `release`）的条目。基线与构建档绑定——两者绝对耗时相差一个数量级。
  仓库里**只保留 `release` 档**：`debug` 档的 0.2.0 时代数据已于 2026-10-21 删除，在 debug
  脚手架下开严格比对会因「无基线」逐项跳过，需要时用 `UPDATE=1` 重新采集并提交。
- `LILITH_STRESS_PROFILE`：`stress_bench` 把基线条目记到哪个构建档，默认按测试脚手架自身的
  `debug_assertions` 推断。用 debug 脚手架驱动 `LILITH_STRESS_BIN` 指向的 **release** 二进制时
  必须设 `release`，否则数字会被记进 `debug` 档（基线上限、严格比对随之失去意义）。
- `LILITH_STRESS_PERF_STRICT=1`：`stress_bench` 与基线比对，超过 `LILITH_STRESS_PERF_FACTOR`
  倍（默认 `2.5`）即失败。默认**只记录不比对**，因为绝对耗时依赖机器，把机器差异变成
  flaky 断言没有意义；跨机器比对时按需放宽 factor。比对同时覆盖墙钟与 CPU 时间，但 CPU 一侧
  只在基线值 ≥ 50 ms 时生效（见上文对记账粒度的说明）。墙钟的比较方向按指标语义区分
  （`stress_bench` 的 `WallGate`）：延迟类要求 `实测 ≤ 基线 × factor`；吞吐量类（恢复
  MiB/s）要求 `实测 ≥ 基线 / factor`，否则恢复变快反而会被判成回归；分辨率不足的派生指标
  （每笔耗时：0.045 ms 在 0.1 ms 的写入分辨率下取整成 0，任何非零实测都「超阈值」）标为
  **只记录**，严格门改看同场景的整批总量。基线里现有吞吐量键 `P1 segment reads::
  restore*MiBPerSecond` 与只记录键 `P9 stroke io::writePerStrokeMs*`。
  **门的灵敏度是「2 倍级退化」**：同机同二进制连跑十轮，多数场景的墙钟波动 1.1–1.5 倍，
  2.5× 门抓不到 1.5 倍这类小幅退化，只用于发现数量级错误。单轮采样的短操作尤其不稳
  （2026-10-19 实测签名 8–50 ms、孤儿扫描 51–203 ms，曾使 6 次比对误报 2 次），因此
  P1B、P2、P4–P8 一律取 `REPEATS`（`stress_bench.rs` 的常量，当前为 3）轮最小值；新增场景请沿用
  这一口径，不要引入单轮测量的基线。P9（笔迹批量读写）目前只跑单轮：每档要单独新建一块画板
  才读得出该档规模，重复写入会把三块画板越堆越大；它只拦数量级失控，计划指标仍需在 release
  档上人工对照。

结果写入 `<target>/stress/report.jsonl`（每场景一行 JSON）与 `<target>/stress/ledger.jsonl`
（磁盘账本）；工作区位于 `<target>/stress/workspaces/`，正常结束后自动回收。被测子进程是单线程的
（内容定义分块、SHA-256 与 zstd 都是单核路径），因此串行执行只会用一个核、磁盘远未跑满；
`stress_large` 按磁盘预算准入并行正是为了在有磁盘余量的机器上吃满多核，同时避免盲目并行把
磁盘写满。

### 产物布局与清理

- **唯一落点**：压力测试产物一律放在**本次构建的 target 目录**下——`<target>/stress/report.jsonl`
  （每场景一行 JSON）、`<target>/stress/ledger.jsonl`（磁盘账本）、`<target>/stress/workspaces/`
  （临时工作区，`TempDir` 在正常结束（含断言失败展开）时自动回收）。路径由 `stress_support`
  从 cargo 给集成测试的 `CARGO_TARGET_TMPDIR` 反推，**不硬编码 `src-tauri/target`**，所以换
  target 目录时产物整体跟着走。
- **不进版本控制、可随时清掉**：`target/` 已被 gitignore，`cargo clean` 一次清掉全部测试残留；
  强杀或 Ctrl-C 留下的 `<target>/stress/workspaces/.stress-*` 也属于可删的构建残渣。因此
  target 下的数值只是**本次运行**的记录：要长期引用的数值必须摘录进 `docs/`（交接文档、
  `docs/guides/stress-test-evidence.md`），或写进随版本控制的 `tests/perf-baseline.json`。
- **新增测试的纪律**：临时空间必须经 `stress_support::Workspace`，报告与账本必须经
  `stress_support::record*` / `append_ledger`；不要在 `tests/` 下自建临时目录、不要直接用
  `%TEMP%`（系统会回收它，实测出现过工作区中途消失导致场景失败），也不要在仓库其他位置新增
  输出文件。`tests/gate_guard.rs` 会扫描 `tests/` 顶层全部 `.rs` 并断言它们没有使用系统临时
  目录。
- **短生命周期的单元测试**：`src-tauri/src/**` 里的 `tempfile::tempdir()` 落在系统临时目录，
  进程正常结束时自动回收，是可接受用法；**跨进程、大文件或长时间的场景必须放 target 下**，
  不要把它们挪到 `%TEMP%`。
- **一次性探针不留仓库**：一次性的验证程序/脚本（例如历史上仓库根出现过的 `target/probe/`
  探针）放 `target/` 下或直接编译到系统临时目录，用完即删；仓库根与 `src-tauri/` 下不应出现
  任何非源码文件。

## 本地 CI 预检（只在发布前运行）

`npm run ci:local`（`tools/ci/local-ci.mjs`）在推送候选版本或打标签前，复现 Windows CI 中
**日常检查不会覆盖**的门槛。它和昂贵压力测试同级：日常开发、收尾与整理阶段都不运行，
也不替代本文前面的轻量检查。

覆盖范围：

- 两个 workflow 的审计 ignore 列表逐字一致，并作为本地 RustSec 审计的 ignore 列表；
- 平台分支只出现在 `platform/` 内（与 `windows-ci.yml` 的 grep 同规则，Node 实现）；
- i18n 生成 key 索引一致、文案表与 Rust 错误通道守门，以及守门自测（`gen-i18n-keys.mjs --check`、
  `check-i18n.mjs`、`check-i18n.mjs --self-test`）；
- `npm ci`、生产与完整两条 `npm audit`（官方 registry）、RustSec `cargo audit`
  （缺失时自动 `cargo install --locked cargo-audit`）；
- Windows ONNX Runtime DLL 复制回退的目录前置条件，并运行默认配置的
  `cargo test --lib`；CI 和本地预检都会在 Rust 编译前创建
  `target/debug/examples` 与 `target/debug/deps`，本地复现检查先验证目录缺失时复制会报
  `ENOENT`，再验证准备步骤能解除失败；
- `npm run verify:release-metadata`；
- `npm run legal` 后与运行前文件比对，确认许可证清单与当前依赖一致；
- 一次 `cargo test --features headless --no-run` 预编译 `gate_guard` 与九组便宜压力测试，
  再串行运行它们。

不重复日常检查：`npm test`、`cargo test --lib`、`cargo fmt --check`、`npm run build` 与
`npx tsc --noEmit` 仍按「分层验证」在改动时运行。`stress_large` / `stress_scale` /
`stress_bench` 也不在本地 CI 内，仍按上一节单独发起。

失败策略：独立门槛互不阻断，最后一次性汇总；只有 `npm ci`、Rust 编译这类前置失败才会
跳过依赖它的步骤。这样一次能看到所有要修的门槛，而不是按单个红点反复推送。

并行边界与产物：

- `npm ci`、Rust 编译、两条 npm 审计、RustSec 审计与元数据检查同时启动；
- cargo 命令共用同一个 target 目录，**必须串行**；不要在脚本外并行跑多个 cargo；
- 九组压力测试**串行**：`stress_support` 的 `report.jsonl` / `ledger.jsonl` 只有进程内锁，
  跨进程并行写入会交错并破坏报告证据；
- 日志与汇总写在 `<target>/ci/`（默认 `src-tauri/target/ci`，跟随 `CARGO_TARGET_DIR`），
  已被 `/src-tauri/target/` 与 `*.log` 忽略，不进入版本控制，`cargo clean` 会一并清掉；
- 许可证检查以**运行前的工作区文件**为基准，不要求先提交；失败时清单已被重新生成，
  审查 diff 后随本次改动提交；
- 首次运行要安装 `cargo-audit`（约 3–5 分钟）；热缓存一轮约 2 分钟（2026-10-21 实测
  124 秒），其中九组压力测试 2026-12-06 实测约 26 秒。全新 target 或依赖刚更新时，
  Rust 编译会明显更长。

本地 CI 不替代 CI：SBOM、NSIS 打包、签名与安装包检查仍由 `release.yml` 负责。

### 为什么需要它（2026-10-21 的三连失败）

- 审计门槛由外部公告库驱动，代码没变也可能在新公告发布后变红；
- `dependency-audit` 的步骤串行，一次推送只暴露第一层问题，修好 npm 后才看到 RustSec；
- 依赖版本一变，`npm run legal` 必须重跑；这是本地可确定性复现的步骤，漏掉会让 `validate`
  在许可证一致性处失败；
- 因此修复时先跑完整集合，再决定改什么，不要按 CI 报出的单个红点逐轮推送。

## 持续集成

- `windows-ci.yml`：`dependency-audit`（ubuntu，npm audit、`rustsec/audit-check`、SBOM）与
  `validate`（windows，发布元数据、许可证一致性、前端构建与测试、i18n 生成索引与守门/自测、
  `cargo fmt --check`、`cargo test --lib`、`cargo test --test gate_guard`、以及**九组便宜的无头压力测试**——构建
  headless 二进制后依次运行 `stress_cancel` / `stress_crash` / `stress_cleanup` /
  `stress_damage` / `stress_format` / `stress_pin_board` / `stress_authenticity` /
  `stress_concurrency` / `stress_input`）。
  把便宜分组前置到 CI 是为了让日常改动也有回归保护：它们此前只在发布前手动跑，问题会在
  「准备发布」时集中爆发。`stress_large` / `stress_scale` / `stress_bench` 不进 CI。
- `release.yml`：推送 `v*` tag 时运行，含同样的审计，Rust 侧为 `cargo fmt --check` +
  `cargo test --lib`（不含压力测试——发布前的候选版验收另有一套完整重跑，见本文与
  `docs/user/stress-test-report.md`）。Rust 测试使用 debug profile，NSIS 打包会重新执行
  release profile；两条路径都在首次构建前准备 `ort-sys` 的 DLL 复制目录。本地 CI 的回退
 复现同时检查这两个 profile，防止只验证测试构建而漏掉发行构建。
- 三处易踩的坑：
  1. `rustsec/audit-check` 的 `ignore` 输入**只按逗号切分**。用 YAML 块标量每行写一个
     advisory ID 会被当成**单个**非法参数传给 `cargo-audit`，报错后 stdout 为空，action
     最终失败并只显示 `Unexpected end of JSON input`。必须写成单行逗号分隔。
  2. `trustmark` 用 `=` 精确锁定 `ort` / `ort-sys` 版本，无法单独 `cargo update`。升级前先
     确认目标 ort 版本使用的下载地址（rc.10 起为 `cdn.pyke.io`，rc.9 及更早的
     `parcel.pyke.io` 已失效）。
  3. Windows runner 的默认 shell 是 PowerShell；一个 `run: |` 步骤里串多条命令时，只有
     **最后一条**的退出码决定步骤成败。多命令步骤必须显式写 `shell: bash`（GitHub 的
     bash 以 `-eo pipefail` 运行），否则前面的失败会被后面的成功掩盖。必须留在
     PowerShell 的步骤要在每条原生命令后检查 `$LASTEXITCODE`。2026-10-24 的
     `stress_authenticity` 栈溢出就是这样在 10 月 22 日被记成成功的：九组测试串在一个
     PowerShell 步骤里，最后一条 `stress_input` 通过，整步返回 0。

当接口跨越重依赖边界且静态检查无法提供足够保证时，停止阶段并请用户执行一次完整编译和针对性手工测试；收到结果后再继续，避免错误跨阶段累计。
