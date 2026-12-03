# 发行政策

## 版本与分支

- 版本使用语义化版本；`0.x` 阶段允许在次版本中调整尚未稳定的本地数据契约。已发布的 0.3.0 及更早版本打开旧仓库时按迁移链自动升级；`dev` 上的 0.4 起改为**显式升级**：开始界面探测旧版本、用户确认后在暂存区构建 v7（每作品一库）并单点提交，失败可回退，提交后旧版软件不能打开新仓库（见 `docs/planning/` 的 0.4 计划与 `docs/modules/library.md`）。该流程随 `0.4.0-alpha.1` 落地，GUI 新建仓库直接建 v7；高于当前支持版本的仓库被拒绝，不提供降级。
- **分支模型**：`main` 固定为 0.3 发布线（停在 `v0.3.0`），只接收 0.3 线修正，不再合入 0.4 改动；`dev` 是 0.4 开发线，承载 0.4 的全部实现与切版本准备。标签必须指向包含该版本切分、文档同步且 Windows CI 通过的提交。
- 版本字段与 `CHANGELOG.md` 的改动在 `dev` 进行；`main` 上的 0.3 线改动仍须边界清晰、文档同步且 Windows CI 通过。
- 候选版本使用 `vX.Y.Z-rc.N` 标签；正式版本使用 `vX.Y.Z` 标签。
- 版本号**滞后**于工作：`package.json`、`package-lock.json`、`src-tauri/Cargo.toml`、`src-tauri/Cargo.lock` 和 `src-tauri/tauri.conf.json` 五处版本字段始终等于最近一次切版本时的值，日常改动不改动它们。
- `CHANGELOG.md` 顶部维护唯一的 `## Unreleased` 暂存段：当前版本落定之后的全部改动都记入该段，不写回已带日期的版本小节。带日期的小节一经建立即冻结。
- 维护者决定切版本时的固定动作：把 `## Unreleased` 改名为 `## X.Y.Z - 日期`，并在顶部重新留出空的 `## Unreleased` 暂存段；同步上述五处版本字段；重跑 `npm run legal` 更新许可清单中的版本字样；同步 `README.md` 与 `docs/planning/` 中的版本引用；以 `node tools/release/verify-metadata.mjs` 验证一致性；并按「文档检查」过一遍用户文档与表层文档。
- **版本与 schema 的对应关系**由 `tools/release/verify-metadata.mjs` 中的显式版本→schema 登记表维护：切版本必须在同一提交为新版本登记映射，脚本拒绝未登记或与源码 `V7_SCHEMA_VERSION`（发布写入的仓库格式；`SCHEMA_VERSION` 仍为 v6，供 `initialize` 与无头版本判断使用）不一致的组合。0.2.x 与 0.3 的 alpha1 / alpha2 对应 repository schema v4；v4 → v5 迁移由 0.3 alpha3 落地（alpha3 / alpha4 映射到 v5）；v5 → v6 迁移由 0.3 alpha5 落地（素材板笔迹与备份检查元数据三列）；alpha6、beta.1、beta.2、rc.1 与 0.3.0 均沿用 v6，因此 0.3 有两次迁移，已在 `0.3.0` 收口。0.4 是 v7（每作品一库），已切的 `0.4.0-alpha.1`、`0.4.0-alpha.2` 与 `0.4.0-alpha.3` 均已登记；后续版本在切版本时登记。schema 升级先于切版本落库时，登记表里旧版本的映射会让 `verify-metadata` 失败——这是预期信号：切到新版本并登记映射后才算一致。
- 切版本不等于发布，也不触发任何门槛；是否打标签由维护者单独决定。一旦打上候选或正式标签，该版本即公开，必须通过「自动门槛」与「人工门槛」的全部项目。
- 有版本号但未打标签的版本是**过渡版本**（如 `0.2.0-alpha.1`、`0.2.0-alpha.4`、`0.2.0-rc.3`）：它在 `CHANGELOG.md` 中占有带日期的小节，但不是公开发布，不作为交付版本。
- 已发布的标签、安装包和版本身份不可复用或替换。标签之后的任何代码、schema、应用标识或签名声明变化都必须切到新版本并打新标签。
- 源码仓库可公开不等于安装包可正式发布。每个二进制产物必须能追溯到唯一、干净且不可变的标签。

## CHANGELOG 写法

`CHANGELOG.md` 是给人读的改动记录，不是格式检查表，更不是任务日志。写法按改动本身的分量走：

- **只记主要变化**：读者能观察到的能力、行为与修掉的现象。实施过程、审查轮次、逐条修复清单、
  验证结论与“接下来还要做什么”属于 `docs/planning/` 与 `archive/records/`，不进 `CHANGELOG.md`。
- **篇幅随功能复杂度**：较大的功能可以写成几段（做什么、边界、代价），小功能一句概括，小到不值得
  读者知道时干脆不写。不要求每条都撑成同样长短的段落。
- **同一功能的后续修复并入原条目**：某功能 A 已写进 `Unreleased`，之后又修了 A 的问题，不再另起
  `Changed` / `Fixed` 条目——那本来就应该包含在 A 里。按情况把原条目补一句，或原样不动；只有独立
  于 A 的既有行为缺陷才单独列一条。
- `Added` / `Changed` / `Fixed` 只是粗分类，方便读者定位；同一次改动并成一条还是拆成几条，按读起来是否清楚决定，不为对齐格式强行拆分或拼接。
- 顺序按影响排，不按落地顺序：会挡住使用的修复、会影响旧仓库的迁移写在前面。
- 只写使用者能观察到的事实：新增能力、行为变化、修掉的现象。纯内部重构、测试辅助与度量细节除非是解释行为所必需，否则不写；确需记录就压成一句。纯文档澄清不改行为时同样不写。
- 依赖版本升级与 CI 门槛调整只写包名、版本号、公告 ID 和一句结果；不展开公告细节、失败时间线和影响面分析。
- 该留的具体名词要留——命令名、设置项、表名、错误文案是查证入口；成串的字段清单、调用链和逐步骤实现过程不写，代码与模块文档里已经有。
- 切版本把 `Unreleased` 落成带日期小节时，做一遍**小结与压缩**：逐条整理该小节的表述，大改多写、
  小改一两句，只保留读者需要的事实。压缩**仅针对冗余内容**——重复表述、可合并的条目、读者用不上
  的实现细节——不为压缩而压缩：行为事实、命令名、设置项、边界与代价不删，条目读起来清楚就不必
  再改短。带日期的小节一经建立即冻结，写法调整只作用于 `Unreleased` 与之后的小节。

## 文档检查

文档是交付物的一部分，和代码一样会在每次改动中腐化。以下三项在每次切版本时执行，正式版前额外做
一次全量复查：

- **用户文档面向观众**：`docs/user/` 与根 `README.md` 只写结论、关键数字与限制，按根 `README.md`
  的陈述式写法组织——以软件、仓库、作品为主语，不用第二人称。内部标识、阶段编号、实现机制与逐条
  断言编号不写进用户文档；技术明细放 `docs/guides/`（压力测试的逐组明细在
  `docs/guides/stress-test-evidence.md`）。每次更新用户文档后按这条复查一遍，技术明细与对话语气
  不得回流。
- **表层文档零历史堆积**：`docs/planning/current-handoff.md` 与 `docs/planning/todo.md` 只留当前
  状况与未完成事项。已完成批次、已通过的人工验收、被替代的计划、已落地并被模块文档吸收的维护者
  决策移入 `docs/planning/archive/` 并更新其索引，再从表层删除，不留「已通过」痕迹。
- **正式版前逐字复查**：切 `X.Y.0` 正式版前，逐字逐句通读除 `docs/planning/archive/` 外的
  全部长期维护文档，核对与代码一致，删除已失效的历史堆积（旧轮次数据、已完成批次记录、
  被替代的口径、不再成立的数字与版本引用），把复查结论与删除项写进当次归档日志。候选版本
  （alpha / beta / rc）只做与本次改动相关的同步，不做这项全量复查。

## 自动门槛

Windows CI 必须通过以下项目：

1. `npm ci` 锁定依赖安装；仓库 `.npmrc` 和锁文件固定使用 npm 官方 registry，审计与实际构建不得使用不同下载源；
2. `npm run build` 的 TypeScript 与 Vite 生产构建；
3. `npm test` 的前端纯逻辑与控制器竞态测试；
4. `cargo fmt --check --manifest-path src-tauri/Cargo.toml`；
5. `cargo test --manifest-path src-tauri/Cargo.toml --lib`。

此外，`validate` 作业还检查发布元数据、许可清单一致性、平台分支限制、无头入口门控，并运行九组便宜的无头压力测试；`dependency-audit` 作业运行两条 npm 审计、RustSec 审计与 SBOM 生成。完整口径见 `docs/guides/validation.md` 的「持续集成」与本地预检小节。

CI 使用 Node 24。npm 生产与完整依赖审计固定访问官方 registry；Rust 依赖审计固定使用 `rustsec/audit-check@v2.0.0`，精确忽略一组固定告警，忽略列表在 `.github/workflows/windows-ci.yml` 与 `.github/workflows/release.yml` 中逐字一致。`RUSTSEC-2023-0071` 因 PS256 已在前后端禁用且有直接回归测试而忽略。`RUSTSEC-2026-0620` 仅在 Windows CI 的支持构建未启用 AVX-512 后端时忽略，原因是 `c2pa 0.91.10` 仍通过 `ed25519-dalek 2.x` 固定使用受影响的 `curve25519-dalek 4.x`；另一条使用 `curve25519-dalek 5.x` 的依赖已更新到 5.1.0。升级 C2PA 并移除 4.x 依赖后应删除该忽略项。`RUSTSEC-2026-0459` 暂时忽略，因为修复版 `libsqlite3-sys` 需要升级到 `rusqlite` 0.41，其 API 已不兼容仓库查询使用的 `u64` 转换（项目当前固定 0.37）；待迁移这些转换并完成测试后应删除该忽略项。其余 unmaintained/unsound/yanked 提示保留在日志中，忽略列表之外的漏洞仍使作业失败。`c2pa 0.91.10` 已把 zip 9 与 `c2pa_raw_crypto 0.2.x` 带进依赖树，原先的 zip 8 四条（`RUSTSEC-2026-0367/0368/0369/0429`）与 crypto-bigint 0.5 一条（`RUSTSEC-2026-0387`）已随升级移除；旧清单由 `authenticity/legacy.rs` 只读兼容覆盖。

正式候选版还必须通过：

6. 使用 npm 官方 registry 的生产与完整依赖漏洞审计；
7. RustSec 审计，并对无修复版本或仅影响非 Windows 目标的告警留下书面处置；
8. Windows 目标第三方许可清单、SBOM 和安装包资源完整性检查；
9. 从发布标签构建 NSIS，验证版本、schema、应用标识、校验和与标签一致；
10. 解包检查根许可证、第三方许可包和 Adobe TrustMark 模型许可证均存在。

推送候选或正式标签前，维护者还需在本机运行 `npm run ci:local` 并通过。它覆盖日常检查之外的审计、许可证一致性、发布元数据、平台分支检查与九组便宜压力测试，口径见 `docs/guides/validation.md` 的「本地 CI 预检」；该命令与昂贵压力测试同级，日常开发不调用。

依赖更新、Tauri 权限、schema、迁移、清理队列、路径校验、C2PA 或 TrustMark 变更必须单独说明风险和针对性测试。Actions、Node、Rust 工具链和 release workflow 应固定到受支持且可复现的版本；发布测试使用锁文件。

自动化压力测试（`src-tauri/tests/`；九组便宜的分组随 Windows CI 运行，`stress_large`/`stress_scale`/`stress_bench` 仍在发布前手动运行；其中 `stress_large` 的 `manual` 档（8 GiB）**只在正式发布前跑一次**，开发阶段与候选版本切分都不跑，需先把磁盘预算调到 40 GiB）接管了人工门槛中「使用正式支持上限附近的图片与工作文件验证内存、取消、退出和错误恢复」里可程序判定的部分：取消边界、跨进程强杀与事务中途崩溃、8 GiB 工作文件端到端、16K 大图发布内存、规模与参数边界、画板 DDS 完整性与损坏文件的检测与恢复、`.clip` 容器感知分块与 v1/v2 混存仓库的端到端恢复。界面视觉、交互手感与桌面集成仍由人工门槛覆盖。**断电持久性不做自动化验证**——测试用 `Child::kill()` 终止进程，不触及操作系统与磁盘的缓存、也不保证目录项落盘，该保证由操作系统、磁盘与 SQLite `synchronous = FULL` 声明承担。运行方式与实测见 `docs/guides/validation.md`、`docs/guides/stress-test-evidence.md` 与
`docs/user/stress-test-report.md`。

## 人工门槛

每个公开候选版本必须在干净的 Windows 用户环境完成一次桌面验收：

- 安装、首次启动、仓库创建/打开、关闭到托盘与显式退出；
- Artwork 创建、树操作、回收站、分支、提交、创建分支、恢复、精简和检查点；
- 进入/取消发布、认证导出、再次导出、识别与跨 Artwork 溯源；
- 使用第三方工具回读 C2PA，并用项目随包模型验证 TrustMark；
- 确认取消发布保留首次导出 JPG，且仓库内副本、记录和保存配置已清除（副本在取消前被替换或已
  不存在时不删除、留在仓库里等垃圾扫描，见 `docs/modules/authenticity.md`）；
- 在副本上升级前一 schema（含旧设置），验证数据保留、`integrity_check`、`foreign_key_check` 和不可降级提示；
- 使用正式支持上限附近的图片与工作文件验证内存、取消、退出和错误恢复；
- 从上一公开候选版执行安装升级与卸载，确认仓库、配置目录和当前版本行为符合发布说明；旧仓库与旧设置的迁移纳入验收，旧应用标识的迁移不支持、不纳入（如涉及需另行说明）；
- 用普通用户账户验证安装包、主程序和时间戳签名，并确认法律文件可从安装目录或 About/Legal 页面取得；
- 验收环境需具备支持 WebGPU 与 BC7 纹理压缩的图形适配器（近年核显通常即可；虚拟机需开启 3D 加速并装好显卡驱动），因为素材板依赖它。没有可用适配器的环境（如未开启 3D 加速的虚拟机、部分远程桌面）仍可完成清单其余项目，但素材板只会显示一条常驻的不可用说明，该模块的验收必须另找具备可用适配器的环境补做。
- 虚拟机等受限环境只能覆盖清单中的其余项目：多显示器与缩放档位、SMB 慢盘/网络盘、整机断网、
  物理断电，以及正式签名安装包与 SmartScreen 需在相应环境补测，未覆盖项不得记为通过。

人工结果直接记入 `docs/planning/archive/handoff/` 下当日批次的验收小节，同时从
`docs/planning/todo.md` 删除对应待验收项；`current-handoff.md` 只保留当前批次状态。未经人工验收
的构建只能标记为内部测试包。

## 产物与发布

- Windows 发行产物为 Tauri NSIS 安装包；版本必须与 `package.json`、`src-tauri/Cargo.toml` 和 `src-tauri/tauri.conf.json` 一致。
- 发布说明由 `tools/release/write-release-notes.mjs` 从 `CHANGELOG.md` 的带日期版本段生成，并列出 schema 版本、已知限制和人工验收结果；`Unreleased` 不参与生成，因此打标签前必须先在切版本动作中把 `Unreleased` 落为带日期的小节。
- 公布安装包前记录 SHA-256。Authenticode 签名为可选项：配置了证书输入时安装包和主程序必须完成签名、可信时间戳和签名复核；未配置时允许未签名发布，但发布说明必须显著披露未签名状态及 SmartScreen 影响。
- 发布资产应同时包含校验和、目标依赖许可包、SBOM 和构建来源证明；release workflow 必须由标签触发并在干净 Windows 环境构建。
- `.github/workflows/release.yml` 校验标签、版本、标识和 schema，构建后静默安装 NSIS 并断言版本及法律资源，生成 CycloneDX SBOM、SHA-256 和 GitHub artifact attestation，最后创建草稿 release。缺少签名输入时走未签名构建，发布说明披露未签名；签名输入为 `WINDOWS_CERTIFICATE_BASE64`、`WINDOWS_CERTIFICATE_PASSWORD` 和 `WINDOWS_TIMESTAMP_URL`，三者必须同时提供。
- 不把私钥、证书、测试仓库、用户 Artwork 或未确认再分发许可的模型文件上传为发行资产。
- 项目贡献者创作的代码以 `LICENSE`（GPL-3.0-only）发布；第三方软件与 Adobe TrustMark 模型保留各自许可。分发完整应用时必须交付 `LICENSE`、目标专用第三方许可包和 `src-tauri/resources/models/LICENSE`。
- 正式版前必须启用并实测 GitHub 私密漏洞报告，或提供另一条已验证的私密报告渠道；公开 issue 只能用于请求建立私密联系，不得承载漏洞细节。
