# RGV for Julia 开发路线图

[English roadmap](ROADMAP.md)

从**读一份已有 Manifest，用 Rust 安装其中的源码和 Artifact，再让目标 Julia 跑通一个脚本**开始。这样可以用一份已经过 Pkg 验证的锁，单独判断错误出在安装路径、平台匹配还是加载阶段。首版用户可以直接恢复已有项目，开发者随后可以用同一个安装器检验新求解器写出的锁。最终由 rgv 的 Rust 代码管理 Julia 依赖，Julia 负责加载、预编译和执行。

## 1. 当前基线

「已实现」指当前 CLI 有这条调用路径，「仅实验验证」指在记录的输入和机器上观察到的结果。第 2～5 节中的 rgv 命令示例描述**目标行为**。原型的构建及回归入口见 [README](README.md) 和[原型架构说明](docs/architecture.md)。

| 状态 | 能力 | 接手时要知道的事实与证据 |
| --- | --- | --- |
| 已实现 | Rust 试算 | `resolve` 读取本地 Julia 版本、stdlib、Project、所选 Manifest 和注册表，用 PubGrub 试算，输出变更或冲突。`--add`、`--update` 都是试算参数。它排除 yanked 候选，处理有条件的弱依赖，先保留已有版本，冲突时再放宽。当前读取器对 workspace、声明的 sources、路径、显式 Git 来源和 pin 有拒绝分支。[分派与求解](src/resolver.rs) · [运行时](src/resolver/runtime.rs) · [环境读取](src/resolver/environment.rs) · [CLI 回归](tests/resolve.py) |
| 已实现 | 元数据与可选源码预取 | 可读注册表目录、描述文件或压缩快照。归档按 SHA-256 缓存为 SQLite，远程 General 按指定 GitHub commit 缓存访问过的文件。原型 `resolve --fetch` 把选中的名称、UUID、树哈希交给一个 Julia 子进程，由 Pkg 下载并校验源码。该选项有 depot 写入副作用。[注册表](src/resolver/registry.rs) · [SQLite](src/resolver/registry/cache.rs) · [GitHub](src/resolver/registry/github.rs) · [Rust 调用点](src/resolver/fetch.rs) · [Pkg 脚本](src/resolver/fetch.jl) |
| 已实现 | 同步、预热、执行 | `sync` 调用 `Pkg.instantiate()` 并关闭自动预编译。`sync --locked` 先要求 `Pkg.is_manifest_current` 返回 true，再调用 `Pkg.instantiate(; manifest=true)`。`precompile --jobs N` 设置 worker 数并调用严格的 `Pkg.precompile`。`run` 直接启动指定 Julia，传递项目、脚本参数和退出状态。可指定首个可写 depot，再追加可信共享 depot。[CLI 与 depot 拼装](src/main.rs) |
| 已实现 | 独立 Julia 运行时 | Linux x86-64 上，`rgv provision` 用 Rattler 安装所选 Manifest 指定的 Julia 1.12 发行版和系统依赖，再用安装后的标准库校验 Manifest。[运行时安装](src/resolver/provision.rs) · [命令行测试](tests/provision.rs) |
| 仅实验验证 | 固定快照的试算、元数据和源码复用 | Linux x86-64、Julia 1.13.2 下，StochParticles 的 304 个非标准库包在该快照上与 Pkg 选出的 UUID、版本一致。另一组 JSON 实验验证了四棵源码树的离线复用。可重放成功与冲突两类输入。[报告](profiles/2026-12-10/report.md) · [重放材料和测量条件](profiles/README.md) |
| 仅实验验证 | 加载、缓存和跨语言环境 | StaticArrays 的五组冷热试验校验了计算、参数和缓存写入。另有 Linux x86-64 上 Zstd 原生 Artifact 与手工 Conda 覆盖的实际加载记录，以及 Pixi 在已有 Conda 缓存、预热 depot 上运行 CodecZstd 的往返测试。三者分别检验 Julia 缓存、二进制来源和任务调用。[StaticArrays 夹具与数据](profiles/precompile/README.md) · [Zstd 和 Pixi 实验摘要](docs/native-design.md#observations-used-to-design-acceptance-tests) |
| 内部接口 | Rust 按锁恢复 Zstd | Linux x86-64/glibc 上，安装器从已校验的包源码中选择非 lazy 的 Artifact，支持从已校验的树离线恢复。[安装器](src/resolver/install.rs) · [Julia 加载测试](zstd-smoke/README.md#check-the-rust-installer) |
| 待开发 | 严格恢复命令、求解、写锁 | 尚需将原生安装器接入 CLI，并实现通用 resolvo 的 Julia 适配器、Manifest 写入、`instantiate` 同义入口、`lock` 和独立的 `update` 命令。[子命令定义](src/main.rs) · [当前 provider](src/resolver.rs) · [目标命令契约](docs/native-design.md#commands-and-locks) |
| 待开发 | Rattler、Pixi 入口与 Pkg 退出 | 尚需实现 Conda 锁与离线重建、Pixi 自动绑定及无 Pkg 的批量预热。[Cargo 清单](Cargo.toml) · [当前 Julia 调用点](src/main.rs) · [组件复用表](docs/native-design.md#installing-and-running) |

**开发起点。** 先按 README 构建 release 二进制并运行 `cargo test --locked` 和 `python3 tests/resolve.py`。Python 夹具生成的小注册表适合检验求解，但源码树哈希是占位值。安装器开发从第 5 节的第 5 项继续，使用已有的[原生安装器](src/resolver/install.rs)和 [Zstd 夹具](zstd-smoke/README.md)。历史基准所需的特定 General 压缩包另行准备。[试算夹具](tests/resolve.py) · [基准重放说明](profiles/README.md)

## 2. 第一个可交付版本：从已有锁运行 Zstd

**用户与支持范围。** 首版面向已有匹配 Manifest 和外部 Julia 的用户。发布验收限于 Linux x86-64/glibc、Julia 1.12.7，覆盖 `Zstd_jll 1.5.7+1`、其锁定的注册表依赖闭包和该发行版自带的标准库。支持包服务器按 UUID 和树返回的源码，以及静态声明的非 lazy 原生 Artifact。首批输入使用该 Julia 生成的 v2 Manifest，支持普通文件名及适用的 `Manifest-v1.12.toml`。Git、开发路径、workspace、自定义平台选择脚本、构建脚本、lazy 和 Overrides 等留到后续里程碑。遇到范围外的来源或钩子，原生入口报出包名、UUID 和原因。过渡期保留的 Pkg 入口须显式标识后端，原生失败即返回错误。

**参考夹具。** [zstd-smoke](zstd-smoke/README.md) 记录了 Julia 构建、注册表快照、完整 Manifest 和归档摘要。重放脚本用 Pkg 做参考安装。Rust 安装器使用同一份[对象清单](zstd-smoke/objects.sha256)和[加载断言](zstd-smoke/smoke.jl)验收。

**原生恢复验证。** [镜像测试](src/resolver/install/tests/mirror.rs)对三份包源码和选中的 Zstd Artifact 各请求一次。复用只读共享 depot、删除原始归档后离线重建空 depot，两个步骤都没有新增请求。清空缓存后，Julia 1.12.7 分别从两个 depot 加载预期的库，版本函数均返回 10507，压缩解压后还原全部 256 个字节。测试还与 Julia 对照了 musl 平台的选择结果，目前仅在 glibc 上运行二进制文件。

| 步骤 | 首版实现方案 |
| --- | --- |
| 下载 | 使用 `rattler_networking`，离线时启用 `OfflineMiddleware`。用 `rattler_digest` 核验声明的 SHA-256。用 `rattler_build_source_cache` 从无扩展名的包服务器 URL 下载原始归档（Rust 1.92 实测版本为 0.1.18）。按 URL 缓存的归档与按 Git 树哈希保存的已校验目录分开管理。 |
| 解压与核验 | 显式设置 `UrlSource.file_name` 取得原始归档。自动解压在测试中移除了唯一的顶层目录。对 gzip 归档用 `flate2` 和 `tar` 保留完整目录结构，按 Julia 的文件模式和符号链接规则遍历，用 `gix-object` 编码并计算 Git 树哈希。树哈希不符时丢弃损坏的缓存归档，联网重试时重新下载。 |
| 发布 | `rattler_package_streaming::fs::extract` 拒绝了无扩展名的归档，`rattler_cache` 校验时要求 Conda 元数据。在目标文件系统上创建临时 prefix，逐文件构造条目并调用 `rattler::install::link_file`。校验后只把包内容所在的子目录原子移入 depot。原型在每个 depot 复制了 97 个文件，重建了 8 个符号链接，`conda-meta` 留在临时目录中。 |

**目标行为。** 在夹具目录执行，令 `JULIA_BIN` 指向上述 Julia，`rgv` 在 PATH 中。工作目录、缓存和首个 depot 均可换位置。

```sh
work=$(mktemp -d)
export RGV_CACHE_DIR="$work/cache"
sha256sum Project.toml Manifest.toml > "$work/inputs.sha256"
rgv --project . --julia "$JULIA_BIN" --depot "$work/depot" sync --locked
rgv --project . --julia "$JULIA_BIN" --depot "$work/depot" run smoke.jl
sha256sum -c "$work/inputs.sha256"
```

1. Rust 先按目标 Julia 选择 Manifest、验证包标识、依赖闭包及 Project 时效。`project_hash` 按该版本的 Pkg 语义计算。严格恢复跳过注册表查询与求解。缺锁、过期或不支持的格式在安装前返回非零。
2. 缺源码时从 `/package/<uuid>/<git-tree-sha1>` 取树，验证后放入 `depot/packages/<name>/<slug>/`，slug 由 UUID 和源码树哈希按 Julia 规则计算。读取包内 `Artifacts.toml`，按目标平台选择 `Zstd`。从 `/artifact/<tree>` 或声明的下载地址取包。使用直接下载条目时核对其归档 SHA-256，所有来源均核对解包后的 Git 树。
3. `smoke.jl` 在新 Julia 进程中执行 `using Zstd_jll, Libdl`。断言 `pathof(Zstd_jll)` 位于锁定的源码目录，`realpath(Libdl.dlpath(Zstd_jll.libzstd_handle))` 位于 `depot/artifacts/4db1e58d71ac6bbb35ecc832033264c630d5d3b3/` 下，`ccall((:ZSTD_versionNumber, Zstd_jll.libzstd), Cuint, ()) == 10507`。用该包提供的 zstd 压缩并解压固定字节串，比较原文，成功返回 0。记录实际路径，可识别误载系统同名库。
4. 同一输入用 `instantiate --locked` 重放，得到相同结果。项目仅消费原有 Project 和 Manifest，无需生成 `rgv.lock`。安装阶段不预热，首次加载需要的 `compiled/v1.12/` 由 Julia 写入。发布前还须通过第 4 节的空 depot、离线、同树共享、严格恢复和损坏重试用例。

## 3. 后续里程碑与依赖

首版打通后，Julia 组可以扩展来源、平台与求解。运行时组可以并行实现 Conda 锁和 Pixi 集成。两组向安装器传入 Julia 可执行文件及其版本、目标平台、Julia 项目根、有序 depot。预编译可以用已安装的首版夹具提前开发。**生产切换须等写出的锁能被按锁安装器恢复，Pkg 退出须等独立与 Pixi 入口、构建和预热都通过验收。** 以下模块名是建议的代码位置。[目标模块与迁移验收](docs/native-design.md)

### A · 扩展原生安装

从首版已能安装的注册表包闭包扩展到更多来源。

用户可以在另一目录恢复带相对路径包或固定 Git 源的项目，按目标平台安装 JLL，显式准备离线工作负载所需的 lazy Artifact。

**实现与复用。** 在 `project.rs` 和 `native/` 扩充来源、workspace 根、构建步骤、平台标签（含 libc、ABI、扩展标签）、平台选择脚本和 Overrides。沿用[环境选择逻辑](src/resolver/environment.rs)及首版的树校验与发布流程。

**验收。** 第 4 节的路径、双平台及共享用例通过。固定 Git 版本恢复到锁定树。用本地镜像核对所需 lazy 对象在断网前已物化。运行平台脚本、构建成功和构建失败夹具，核对所选树、错误归属和重试结果。

### B · 原生求解与写锁

**前置。** 首版可读回生成的锁，复杂来源依赖 A。

纯 Julia 项目用 `resolve` 查看变化或冲突，用 `lock` 生成或刷新原生 Manifest。普通 `instantiate` 与 `sync` 共用恢复流程。有效锁直接安装，缺锁或漂移先走 `lock`。

**实现与复用。** 在 `native/` 以注册表 UUID 和树哈希寻址 General 或私有注册表原始快照，复用[注册表 TOML 规则](src/resolver/registry.rs)、[版本排序](src/resolver/versions.rs)、[compat 解析](src/resolver/compat.rs)和 stdlib 识别。为通用 resolvo 提供 UUID 候选、Julia/JLL 版本、弱依赖、compat 及保留顺序，按原生格式写 project_hash、树、来源、依赖、weakdeps、extensions、pin 与 workspace 信息。

**验收。** 固定 Julia 和快照，以 Pkg 作独立对照：比较已知解的 UUID、版本、树，报告冲突链。覆盖同名不同 UUID、JLL 构建号、弱依赖可缺席、扩展可加载，以及 Git、开发包声明变化和 workspace。预览前后项目字节不变且不安装。有效锁再次 `lock` 保持原字节。修改 compat 只改必要条目。新锁由 Julia 加载，并经 Pkg 在项目副本读取、恢复。串行提交写锁。在写临时文件和替换文件时注入故障，重试后原生锁及适用的附加锁绑定必须一致。

### C · 定向更新与原型退役

复用 B 的求解器和 Manifest 写入接口。

`update CoreLib` 放开指定包与必须调整的依赖，`update` 放开全部可升级包。遵守 compat、pin、来源约束。写 Manifest 和适用的附加锁绑定，用户审查差异后再同步。

**实现与复用。** 与 B 共用 resolvo、差异展示和原子写锁路径。迁移[保留策略用例](tests/resolve.py)和[对照脚本](profiles/2026-12-10/compare.py)。B、C 可先在测试入口并行对照，待保留原锁和主动升级两种策略齐备，一次切换生产 CLI。

**验收。** 固定注册表含可升级包、必须联动包和无关包。比较定向/全量更新差异，检查无关锁项与 pin、校验新锁可安装。冲突退出后原锁可用。**在生产切换的同一改动**删除 [PubGrub provider](src/resolver.rs)、[SQLite 归档缓存](src/resolver/registry/cache.rs)、[逐文件 GitHub 缓存](src/resolver/registry/github.rs) 和专属 Cargo 依赖，更新 Cargo.lock。旧试算参数有迁移提示，尤其不能把旧 `resolve --update` 悄悄变成写锁，或继续以 `--fetch` 安装。空缓存分别执行成功、冲突、离线缺项及补齐后重试，只产生新格式对象。将原来断言 SQLite 文件头的回归改为检查快照身份、缓存命中与离线缺项，保留旧报告作历史基线。

### D · Rattler 独立运行时

**前置。** 运行时安装已提前实现，完整交付还需接入原生恢复。

在有对应渠道构建的平台锁定 Julia 和一个系统包，从冷缓存安装到 rgv 自有 `.rgv/env/`，按锁重建并运行相同项目。

**实现与复用。** `provision.rs` 依次用 `rattler_conda_types`、`rattler_repodata_gateway` 查询目标平台和 noarch，探测 `rattler_virtual_packages`，用 `rattler_solve` 求 Conda 构建。Installer 复用 `rattler_cache` 和 `rattler_package_streaming` 完成缓存、下载和安装。后续用 `rattler_lock` 保存记录，按需用 `rattler_shell` 激活。[Rattler 组件与接口](docs/native-design.md#installing-and-running)

**验收。** 独立 `rgv.lock` 绑定所选 Manifest 摘要，并嵌入版本化的完整 Conda 锁（平台、渠道、精确构建、URL、摘要）。清空 prefix 后禁网，用准备好的 Rattler 包缓存严格恢复，核对 Julia 路径、精确构建、系统包及运算结果。缺平台记录、渠道声明漂移或必需锁缺失均在安装前失败。无渠道构建时报告具体约束，用户可显式选外部 Julia。

### E · Pixi 入口和可选二进制映射

**前置。** 任务入口依赖首版，映射另需 A 和附加锁模型。

先由 Pixi 安装并激活命名环境，再由任务启动同一个 rgv。工作流稳定后才提取 `pixi-rgv`。需要指定 JLL 二进制来源时绑定已验证的 Conda 构建。

**实现与复用。** `project.rs`、`julia.rs` 接受实际 prefix/Julia 和独立的项目目录，复用现有 [CLI 参数转发](src/main.rs)与 [Pixi 任务实验](docs/native-design.md#observations-used-to-design-acceptance-tests)。映射按 JLL UUID、Artifact 名、包装包版本和平台匹配，生成项目专用首个 depot 的 `artifacts/Overrides.toml`。

**验收。** 第 4 节的 Pixi 所有权用例通过。普通项目仅需 Pixi 锁和 Manifest。有映射才写精简 `rgv.lock`，绑定 Manifest、Pixi 锁摘要及环境，引用已锁构建。原生和映射版各跑 Zstd，核对实际库路径、版本函数、配套程序和往返字节。映射版冷装时服务端无该 Artifact 请求。缺产品、映射或绑定漂移均失败。

### F · Julia 预热与 Pkg 退出

**前置。** 预热依赖已安装环境，退出依赖 A～E。

`precompile --jobs N` 显式预热，`run` 在新进程执行脚本并转发参数和退出码。用户也可以直接运行，由 Julia 按需编译。

**实现与复用。** `julia.rs` 沿用[进程、项目、depot 和退出码处理](src/main.rs)。Rust 按包身份及依赖关系调度构建、加载与适用扩展，将预热和执行交给目标 Julia。复用 [StaticArrays 断言](profiles/precompile/StaticArrays/smoke.jl)。

**验收。** 测扩展触发、初始化副作用、失败的构建和预热、源码或编译期 preferences 变化后缓存失效。错误须定位到包，保留子进程失败状态。执行下述退出检查，再删过渡后端并以发布构建重跑。

**Pkg 退出检查（目标行为）。** 准备两套输入：只有 Project 和固定注册表快照的项目，以及已锁定的项目。预先备齐所需对象，再断网，分别使用空的首个可写 depot，走完“求解并写锁 / 直接读锁 → 安装 → 预热 → 执行断言”。独立、Pixi 模式均记录所选运行时、锁摘要和后端。用自身不依赖 Pkg 的小包，在每个受管理的 Julia 进程入口和结束时检查已加载模块并记录加载事件。结合子进程参数追踪和生产源码审计，确认管理路径未导入或调用 Pkg。故意损坏对象、制造冲突和提供不支持的钩子，均须报告原生错误，追踪中不得出现切换后端。删除 `LOCKED_INSTANTIATE`、普通实例化及批量预热的 Pkg 片段，移除仍可达的 [fetch 辅助脚本](src/resolver/fetch.jl) 与回退开关。测试可独立启动 Pkg 作兼容性对照。用户脚本或第三方构建钩子显式依赖 Pkg 时单列包名与调用方。[退出条件与兼容界限](docs/native-design.md)

## 4. 路径与锁的验收

项目持有 Project 和目标 Julia 选中的 Manifest。可搬迁的锁只记录依赖选择、摘要和相对引用。源码与 Artifact 安装进 depot，Julia 管理 `compiled/vX.Y/`。机器上的 prefix、depot、缓存绝对路径和编译产物不写入项目锁。拟建缓存使用 `registries-v1/<uuid>/<tree>/`、`trees-v1/<tree>/` 和临时目录。恢复时依次查有序 depot、对象缓存、网络。缓存与目标 depot 各自在本文件系统内校验并原子发布，跨设备可复制，清缓存后安装仍可用。缓存根依次取显式 `--cache-dir`、`RGV_CACHE_DIR`、集成入口传入的有效 Pixi 根下的 `rgv-cache/`、平台默认目录。独立调用的 Pixi 任务要共享位置时显式传入。[路径设计](docs/native-design.md) · [锁的职责](docs/native-design.md#commands-and-locks)

| 用例（目标行为） | 操作与通过条件 | 现有证据 / 需新增的夹具 |
| --- | --- | --- |
| 空 depot 与离线重建 | A 用空 depot、空缓存在线严格恢复 Zstd。B 复制项目到另一根，换空 depot，仅保留对象缓存并断网。请求计数为零，运行结果、树哈希相同。删除下载缓存，两份安装仍可运行。另删一个所需对象并用新 depot 重试，报 UUID 或 Artifact 名与树哈希。 | 通过两个严格恢复命令重跑[原生镜像测试](src/resolver/install/tests/mirror.rs)。现有 [JSON 预取实验](profiles/2026-12-10/report.md) 仅覆盖源码。 |
| 两个项目共享源码 | A、B 各有 Project 和 Manifest，共用只读的后置 depot，各有首个可写 depot。新进程比较同 UUID、同树的 `pathof`，应指向同一文件，项目根无逐包链接。只更新 B 后加载两种版本并存的不同 slug。A 的路径和锁均不变。 | 已有[共享 depot 实验记录](docs/native-design.md)与[多 depot 入口](src/main.rs)。新增两项目、两个真实源码树及路径断言。首版先用两个预生成的锁，C 再测更新命令。 |
| 相对路径依赖 | Manifest 记录 `../LocalPkg`，整体搬迁项目与兄弟目录，从别的工作目录启动。检查 `pathof` 指向新位置的工作树，编辑源码后新进程读到新值。移动或删去依赖时错误标出缺失路径。修改开发包依赖声明时严格恢复拒绝漂移，普通写锁更新依赖图。 | [试算读取器](src/resolver/environment.rs)当前拒绝 path。新增可搬迁开发包、Git 固定树和 workspace 夹具。 |
| 平台选择与完整性 | 首版固定 Linux/glibc 的树和实际库路径。随后给相同 Artifact 名至少两个目标条目，比较目标 Julia 与 Rust 选择的树。无匹配项报平台和标签。每个宣称支持的平台都在对应 runner 加载并调用库。篡改归档、执行位或链接目标须使相应校验失败。并发安装同树、中途终止再重试，只发布完整对象。 | [Zstd 实验](docs/native-design.md)给出一个平台的预期。保留[完整性和重试测试](src/resolver/install/tests/artifacts.rs)，并在跨文件系统的环境验证并发安装。支持新平台前需在对应环境实测。 |
| 严格恢复与版本化锁 | 普通 Manifest 与 `Manifest-vX.Y.toml` 故意锁不同树，另测仅有普通锁。用目标 Julia 对照选取，两个严格入口恢复前后逐字节比较 Project、所有 Manifest 及适用的附加锁（备份后 `cmp`）。缺少所需锁、改变 compat、改动引用锁摘要或指定错误目标时，安装前非零退出，无写锁、求解或新包落盘。 | [CLI 测试](tests/resolve.py)有文件选择与试算只读断言，[StaticArrays](profiles/precompile/StaticArrays/)有真实锁。新增双锁不同树、缺锁及跨文件绑定漂移。 |
| Pixi prefix 所有权 | 先运行 `pixi install --locked`，记录 prefix 文件清单、内容摘要和 `pixi.lock`，再用 `pixi run --as-is` 在选定环境执行 rgv 任务。核对 `Sys.BINDIR`、活动项目和实际库路径。对照前后清单、锁字节、`conda-meta/`，rgv 只向其缓存和 Julia depot 安装。换命名环境、任务工作目录和外置 prefix 重测，禁止 rgv 在 Pixi prefix 调 Installer。 | 已有 [Linux 缓存命中实验](docs/native-design.md#observations-used-to-design-acceptance-tests)。新增带任务和两份锁的可重放项目、空缓存及只读 prefix 测试。 |
| 预热是否有效 | 分开计时同步、预热和首次正确执行，记录 Julia 构建、CPU 目标、preferences、编译选项、worker 数和实际缓存写入。每轮新建可写 depot，冷热交替。跨机器另计传输、解包和重编译，用同一计算断言判定可用。 | 可直接复用 [StaticArrays 项目与步骤](profiles/precompile/README.md)和[五轮原始样本](profiles/precompile/samples.csv)。历史条件为 Linux x86-64、Julia 1.13.2、CPU 目标 generic、4 workers、相同源码缓存且 Pkg 离线。跨机器数据需另采。 |

## 5. 首批安装任务

第 1 至 4 项已有[参考夹具](zstd-smoke/README.md)、[Manifest 读取器](src/resolver/environment/locked.rs)、[树安装器](src/resolver/install.rs)和 [Artifact 选择器](src/resolver/install/artifacts.rs)。[镜像测试](zstd-smoke/README.md#check-the-rust-installer)直接调用安装器。下一步是第 5 项，将两个严格恢复命令接入原生安装器。

| Issue | 输入 | 交付物 | 前置依赖 | 完成定义 |
| --- | --- | --- | --- | --- |
| 1 · Julia：制备 Zstd 参考项目 | 第 2 节的 Julia 构建、UUID、版本与 Linux 实验 | 原生 Project/Manifest、`smoke.jl`、真实对象清单、制备步骤和本地测试服务输入 | 外部 Julia 与一次可联网的制备环境 | 在隔离 depot 用参考 Pkg 恢复。记录锁摘要、源码树、Artifact 树与加载路径，版本函数返回 10507，压缩往返逐字节一致。 |
| 2 · Rust：选择 Manifest 并检查时效 | [环境读取器](src/resolver/environment.rs)、[运行时定位](src/resolver/runtime.rs)、普通及版本化锁 | 不依赖注册表或求解器的严格读取接口，返回所选锁路径、目标及完整安装条目 | 可先用手写选择用例，最终接入 issue 1 的真实锁 | 在目标 Julia 的副本上用 Pkg 对照选锁与时效。缺锁、过期、重复 UUID 和不支持的来源报错，无写入。两份同存时选择正确，保留原始字节。 |
| 3 · Rust：取得、校验和发布树 | 锁中的 UUID、包名、树哈希、包服务 URL 及有序 depot | 按第 2 节的 Rattler 方案实现下载、Julia slug 计算，以及与第 4 项共用的树校验和发布函数 | 第 1、2 项 | slug 与 Julia 一致。命中共享 depot 时零下载。保留唯一顶层目录，拒绝被篡改的树。缓存归档损坏、并发发布或中途打断后均可重试，无残缺成品。清缓存后 depot 中源码可读。 |
| 4 · Rust / Julia：选择并物化 Zstd Artifact | 已解包的 `Zstd_jll/Artifacts.toml`、目标标签、锁定树及直接下载摘要 | 原生平台选择、Artifact 获取及可定位的错误信息 | 选择器可独立开发。落盘复用 issue 3，对照值取自 issue 1 | 正例选择第 2 节的树，校验后发布到 `artifacts/<tree>/`。直接下载 SHA-256 错误、树哈希错误、平台不匹配或不支持的钩子分别返回非零，报出包与 Artifact。 |
| 5 · Rust / Julia：接通两个严格恢复入口 | issues 1～4 的参考项目、安装计划与对象接口。现有 [run 入口](src/main.rs) | `sync --locked` 和 `instantiate --locked` 共用 Rust 安装器，串起冷装、离线重建与脚本执行 | 1～4 | 第 2 节命令可复现。第 4 节首版用例通过，包括失败重试。记录文件差异、后端、请求与子进程，证明两入口均未启动 Pkg 或求解器，且 Julia 从预期 depot 加载并返回正确结果。 |

## 6. 维护公开原型

rgv 采用 [MIT 许可证](LICENSE)。[贡献说明](README.md#contributing-and-license)和 [Linux CI](.github/workflows/ci.yml) 使用相同的锁定构建和 CLI 检查。[夹具来源说明](profiles/README.md#fixture-sources)列出第三方输入。重放步骤提供了原始 General 压缩包的下载地址与校验和。

保留已有历史，便于比较性能实验。`profile-2026-12-09` 标签标识引入缓存前的实现，`v0.1.0` 标识最初的原型快照。原生安装版本通过第 2 节的验收后，再打新的发布标签。将行为变更和相应回归测试放在同一提交；提交性能样本时附上输入和测量条件。
