# RGV for Julia 开发路线图

[English roadmap](ROADMAP.md)

**C7 之后先做 D1。** [定向升级已修正](https://github.com/VANvonZHANG/rgv/pull/93)。现在 `rgv provision` 能在没有 Julia 的机器上安装 Julia，但每次都重新选择 Conda 构建。下一步要证明，删掉项目运行环境后，即使渠道新增了构建，RGV 仍能装回原来的每一个包。[D 阶段的交付顺序](#d--按锁重建独立运行时)

**设计目标。** 普通 Julia 项目只需维护 `Project.toml`。Julia 包继续由所选 Manifest 锁定。需要独立运行时时，RGV 用 Rattler 锁定 Julia 发行包及其 Conda 依赖。已有 Pixi 工作区继续由 Pixi 管理环境。三种用法都保留原生 JLL，用户无需查找对应的 Conda 包。

## 1. 当前基线

「已实现」指当前 CLI 有这条调用路径，「仅实验验证」指在记录的输入和机器上观察到的结果。第 2～5 节中的 rgv 命令示例描述**目标行为**。构建及回归入口见 [README](README.md) 和[当前架构说明](docs/architecture.md)。

| 状态 | 能力 | 接手时要知道的事实与证据 |
| --- | --- | --- |
| 已实现 | 试算、写锁与升级 | `resolve` 用 resolvo 只读试算。Julia 1.13 上，`lock` 生成或刷新 Manifest 2.1，`update [NAME]` 定向或全量升级。三个命令均保留已固定的注册表包，安装需单独执行。工作区、来源覆盖、路径及 Git 依赖仍用 Pkg 求解。[求解器](src/resolver/resolvo.rs) · [写锁](src/resolver/manifest.rs) · [CLI 回归](tests/workflow.py) |
| 已实现 | 注册表快照 | 按 UUID 和 Git 树哈希校验快照。离线复用时重新校验，损坏后可联网补齐。[快照](src/resolver/registry/snapshot.rs) · [示例](README.md#reuse-a-verified-registry-snapshot) |
| 已实现 | 同步、预热、执行 | 不带 `--locked` 的 `sync` 调用 `Pkg.instantiate()` 并关闭自动预编译。`precompile --jobs N` 设置 worker 数并调用严格的 `Pkg.precompile`。`run` 直接启动指定 Julia，传递项目、脚本参数和退出状态。可指定首个可写 depot，再追加可信共享 depot。[CLI 与 depot 拼装](src/main.rs) |
| 已实现 | 独立 Julia 运行时 | Linux x86-64 上，`rgv provision` 用 Rattler 安装所选 Manifest 指定的 Julia 1.12 发行版和系统依赖，再用安装后的标准库校验 Manifest。[运行时安装](src/resolver/provision.rs) · [命令行测试](tests/provision.rs) |
| 仅实验验证 | 固定快照的试算、元数据和源码复用 | Linux x86-64、Julia 1.13.2 下，StochParticles 的 304 个非标准库包在该快照上与 Pkg 选出的 UUID、版本一致。另一组 JSON 实验验证了四棵源码树的离线复用。可重放成功与冲突两类输入。[报告](profiles/2026-12-10/report.md) · [重放材料和测量条件](profiles/README.md) |
| 仅实验验证 | 加载、缓存和跨语言环境 | StaticArrays 的五组冷热试验校验了计算、参数和缓存写入。另有 Linux x86-64 上 Zstd 原生 Artifact 与手工 Conda 覆盖的实际加载记录，以及 Pixi 在已有 Conda 缓存、预热 depot 上运行 CodecZstd 的往返测试。三者分别检验 Julia 缓存、二进制来源和任务调用。[StaticArrays 夹具与数据](profiles/precompile/README.md) · [Zstd 和 Pixi 实验摘要](docs/native-design.md#observations-used-to-design-acceptance-tests) |
| 已实现 | Rust 按锁恢复 Zstd | Linux x86-64 和 ARM64（glibc）上，`sync --locked` 和 `instantiate --locked` 共用 Rust 安装器。安装器从已校验的包源码中选择非 lazy 的 Artifact，支持从已校验的树离线恢复。[安装器](src/resolver/install.rs) · [Julia 加载测试](zstd-smoke/README.md#check-the-rust-installer) |
| 待开发 | 普通恢复 | `instantiate` 目前要求 `--locked`。两个普通恢复入口尚需接入原生写锁与安装流程。[子命令定义](src/main.rs) · [目标命令契约](docs/native-design.md#commands-and-locks) |
| 待开发 | Rattler、Pixi 入口与 Pkg 退出 | 尚需实现 Conda 锁与离线重建、Pixi 自动绑定及无 Pkg 的批量预热。[Cargo 清单](Cargo.toml) · [当前 Julia 调用点](src/main.rs) · [组件复用表](docs/native-design.md#installing-and-running) |

**开发起点。** 先按 README 构建 release 二进制并运行 `cargo test --locked` 和 `python3 tests/resolve.py`。Python 夹具生成的小注册表适合检验求解，但源码树哈希是占位值。用 [Zstd 夹具](zstd-smoke/README.md#check-the-rust-installer)验证两个严格恢复命令。历史基准所需的特定 General 压缩包另行准备。[试算夹具](tests/resolve.py) · [基准重放说明](profiles/README.md)

## 2. 首版验收基线 · 从已有锁运行 Zstd

这里保留最初的验收范围。后续已扩展的能力见 [README](README.md#allow-a-package-to-select-artifacts)。第 5 节记录当时的任务拆分。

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

A～C 记录原生安装、求解和更新的验收目标。C7 已完成，普通恢复与复杂来源求解仍有独立的收尾工作。D 从已有 Manifest 开始。E1 可以用现成的 Pixi 环境并行开发。所有入口向安装器传递同一个 Julia 可执行文件、平台、项目根和有序 depot。[运行时与锁的设计取舍](docs/native-design.md#runtime-ownership)

### A · 扩展原生安装

从首版已能安装的注册表包闭包扩展到更多来源。

用户可以在另一目录恢复带相对路径包或固定 Git 源的项目，按目标平台安装 JLL，显式准备离线工作负载所需的 lazy Artifact。

**实现与复用。** [原生安装器](src/resolver/install.rs)已处理多种来源、workspace 根、受信任的构建步骤、平台标签（含 libc、ABI、扩展标签）、平台选择脚本和 Overrides。沿用[环境选择逻辑](src/resolver/environment.rs)及首版的树校验与发布流程。

**验收。** 第 4 节的路径、双平台及共享用例通过。固定 Git 版本恢复到锁定树。用本地镜像核对所需 lazy 对象在断网前已物化。运行平台脚本、构建成功和构建失败夹具，核对所选树、错误归属和重试结果。

### B · 原生求解与写锁

**前置。** 首版可读回生成的锁，复杂来源依赖 A。

纯 Julia 项目用 `resolve` 查看变化或冲突，用 `lock` 生成或刷新原生 Manifest。普通 `instantiate` 与 `sync` 共用恢复流程。有效锁直接安装，缺锁或漂移先走 `lock`。

**实现与复用。** [快照读取器](src/resolver/registry/snapshot.rs)以注册表 UUID 和树哈希寻址 General 或私有注册表原始快照，复用[注册表 TOML 规则](src/resolver/registry.rs)、[版本排序](src/resolver/versions.rs)、[compat 解析](src/resolver/compat.rs)和 stdlib 识别。为通用 resolvo 提供 UUID 候选、Julia/JLL 版本、弱依赖、compat 及保留顺序，按原生格式写 project_hash、树、来源、依赖、weakdeps、extensions、pin 与 workspace 信息。

**验收。** 固定 Julia 和快照，以 Pkg 作独立对照：比较已知解的 UUID、版本、树，报告冲突链。覆盖同名不同 UUID、JLL 构建号、弱依赖可缺席、扩展可加载，以及 Git、开发包声明变化和 workspace。预览前后项目字节不变且不安装。有效锁再次 `lock` 保持原字节。修改 compat 只改必要条目。新锁由 Julia 加载，并经 Pkg 在项目副本读取、恢复。串行提交写锁。在写临时文件和替换文件时注入故障，重试后原生锁及适用的附加锁绑定必须一致。

### C · 定向更新与原型退役

[生产命令已切换到 resolvo](https://github.com/VANvonZHANG/rgv/pull/91)。[C7](https://github.com/VANvonZHANG/rgv/pull/93) 使定向升级按 UUID 和当前 Manifest 中的必需依赖关系选择可变范围。`update NAME` 允许目标及其间接依赖升级，保留其他直接依赖和固定版本。`update` 考虑全部可升级包。用户可以在安装前审查差异。

保留[试算](tests/resolve.py)与[公开命令回归](tests/workflow.py)。验证重命名、共享间接依赖、固定版本和冲突。升级失败时旧锁仍可用。离线缺项后能够补齐重试，旧试算参数给出迁移提示，不再创建旧版缓存。

### D · 按锁重建独立运行时

**目标。** 在 Linux x86-64/glibc 上，从已有的 [Zstd 项目](zstd-smoke/README.md) 和 Julia 1.12.7 开始。新机器只装 RGV。联网备齐缓存后，在另一个目录断网重建运行时和 Julia 包，再运行同一脚本。RGV 目前用 Julia 1.13 写 Manifest 2.1。D 直接读取已有的 Manifest 2.0，另行验收从零求解和更多平台。

| 使用方式 | 用户维护 | 复现依据 | 谁安装 Julia |
| --- | --- | --- | --- |
| 已有 Julia | `Project.toml` | 所选 Manifest | 用户提供 Julia，RGV 校验匹配性 |
| 独立运行时 | 同一个 Project，可在其中声明直接使用的 Conda 包 | Manifest 和 RGV 自动生成的 `rgv.lock` | Rattler 安装到 `.rgv/env/` |
| 已有 Pixi 工作区 | Julia 项目及工作区已有的 Pixi 配置 | Manifest 和 `pixi.lock` | Pixi 安装到命名环境，RGV 只读使用 |

**为何先保留两份锁。** Manifest 已经锁定 Julia 包。`julia_version` 帮助 RGV 选择发行版本，但无法确定具体的 Conda 构建。独立模式只补充缺少的运行时记录，保留 [`provision` 不改写 Julia 文件的约定](tests/provision.rs)。用户无需编写 `pixi.toml`。是否能把运行时信息安全嵌入 Manifest，取决于 Pkg 和 RGV 在更新、重写和恢复时能否共同维护它。[备选方案与验证条件](docs/native-design.md#runtime-ownership)

| 交付项 | 依赖 | 可单独验证的结果 |
| --- | --- | --- |
| D1 · 记录并重放一次安装 | 可立即开始 | 首次联网安装记录全部选定的 Conda 包。删除环境，换空包缓存，只允许访问锁定的包地址。严格重建不查渠道索引、不求解。逐项比较安装记录，检查实际 Julia 路径、版本、标准库和 `6 × 7 = 42`。 |
| D2 · 断网重建运行时 | D1 | 仅保留准备好的 Rattler 包缓存和项目文件，断网重建空环境，网络请求为零。缺包或缓存损坏时指出具体构建，补齐后可重试。 |
| D3 · 在 Project 声明外部工具 | D1 | 在项目根声明一个直接调用的工具，例如 `jq`，与 Julia 一起求解并锁定。从重建的环境调用它，检查路径和输出。约束无解时报告冲突并保留旧锁。 |
| D4 · 安全刷新运行时锁 | D3 | 修改 Manifest、工具约束或渠道顺序后，严格重建在安装前指出变更。显式刷新后可以重建。仅 Julia 包变化且运行时输入相同时，复用已锁构建，更新 Manifest 绑定。 |
| D5 · 一次恢复整个项目 | D2、D4 | `sync --locked` 与 `instantiate --locked` 共用运行时重建与 Julia 安装流程。断网换目录，清空环境和 depot，保留两类缓存。`run` 使用恢复出的 Julia，通过下述验收。 |

**D1 的验收条件。** 复用 `rattler_lock` 表示版本化的 Conda 锁，绑定所选 Manifest 的相对路径和摘要，记录平台、有序渠道、宿主约束及每个包的精确构建、URL 和校验值。严格模式从第一步就拒绝缺锁、过期、未知格式、平台或宿主不匹配。锁定包损坏时停止。整个过程不改写输入，也不切换到系统 Julia。[当前安装路径](src/resolver/provision.rs) · [锁的写入与校验](docs/native-design.md#standalone-replay)

**D5 验收。** 在 `PATH` 中没有 Julia、Pixi 或 Conda 的环境中执行。核对实际加载的 `libzstd` 和程序均来自原生 Artifact，版本函数返回 10507，全部 256 个字节往返一致。比较 Project、Manifest 与运行时锁的原始字节，确认分别缺少 Conda 包和 Julia 对象时都能准确报错。另测显式外部 Julia 仍可用。无需 JLL 映射即可完成 D。

### E · 接入 Pixi 并复用外部库

- **E1 · Pixi 运行入口。** 用已有的[任务实验](docs/native-design.md#observations-used-to-design-acceptance-tests)重放第 4 节的只读环境用例。Pixi 负责安装和激活。RGV 使用实际 Julia 和独立的项目根，只向自己的缓存和 Julia depot 安装。普通项目无需第三份锁。任务接口稳定后再考虑单独的 `pixi-rgv` 入口。
- **E2 · 传递 Conda 依赖（D3 后实验）。** 新包作者可声明自己直接调用的 Conda 库。用两个 Julia 包共同依赖一个库的项目验证，应用只声明 Julia 包，RGV 汇总约束、只安装一次，两个包都加载锁定的库。冲突时列出两条依赖链。发布前须说明纯 Pkg 用户如何运行。Pixi 模式只校验环境是否满足要求。
- **E3 · 复用已有二进制（可选）。** 在 D1 或 E1 提供锁定环境后，保留 JLL 包，先在已锁环境中查找满足其全部文件要求的候选。用 Zstd 验证库、`zstd` 和 `zstdmt`。文件同名不足以证明兼容。按平台和具体构建验证后才可选择覆盖。原生与映射测试分别检查真实路径、版本和往返结果。映射冷装不请求原始 Artifact。严格恢复遇到映射漂移必须失败。[验证规则](docs/native-design.md#native-libraries-and-jlls)

### F · Julia 预热与 Pkg 退出

**前置。** 预热依赖已安装环境，退出依赖 A～D 的核心路径、普通原生恢复与 E1。E2、E3 可独立推进。

`precompile --jobs N` 显式预热，`run` 在新进程执行脚本并转发参数和退出码。用户也可以直接运行，由 Julia 按需编译。

**实现与复用。** 沿用[进程、项目、depot 和退出码处理](src/main.rs)。Rust 按包身份及依赖关系调度构建、加载与适用扩展，将预热和执行交给目标 Julia。复用 [StaticArrays 断言](profiles/precompile/StaticArrays/smoke.jl)。

**验收。** 测扩展触发、初始化副作用、失败的构建和预热、源码或编译期 preferences 变化后缓存失效。错误须定位到包，保留子进程失败状态。执行下述退出检查，再删过渡后端并以发布构建重跑。

**Pkg 退出检查（目标行为）。** 准备两套输入：只有 Project 和固定注册表快照的项目，以及已锁定的项目。预先备齐所需对象，再断网，分别使用空的首个可写 depot，走完“求解并写锁 / 直接读锁 → 安装 → 预热 → 执行断言”。独立、Pixi 模式均记录所选运行时、锁摘要和后端。用自身不依赖 Pkg 的小包，在每个受管理的 Julia 进程入口和结束时检查已加载模块并记录加载事件。结合子进程参数追踪和生产源码审计，确认管理路径未导入或调用 Pkg。故意损坏对象、制造冲突和提供不支持的钩子，均须报告原生错误，追踪中不得出现切换后端。删除普通实例化及批量预热的 Pkg 片段，移除回退开关。测试可独立启动 Pkg 作兼容性对照。用户脚本或第三方构建钩子显式依赖 Pkg 时单列包名与调用方。[退出条件与兼容界限](docs/native-design.md)

## 4. 路径与锁的验收

项目持有 Project 和目标 Julia 选中的 Manifest。可搬迁的锁只记录依赖选择、摘要和相对引用。源码与 Artifact 安装进 depot，Julia 管理 `compiled/vX.Y/`。机器上的 prefix、depot、缓存绝对路径和编译产物不写入项目锁。拟建缓存使用 `registries-v1/<uuid>/<tree>/`、`trees-v1/<tree>/` 和临时目录。恢复时依次查有序 depot、对象缓存、网络。缓存与目标 depot 各自在本文件系统内校验并原子发布，跨设备可复制，清缓存后安装仍可用。缓存根依次取显式 `--cache-dir`、`RGV_CACHE_DIR`、集成入口传入的有效 Pixi 根下的 `rgv-cache/`、平台默认目录。独立调用的 Pixi 任务要共享位置时显式传入。[路径设计](docs/native-design.md) · [锁的职责](docs/native-design.md#commands-and-locks)

| 用例（目标行为） | 操作与通过条件 | 现有证据 / 需新增的夹具 |
| --- | --- | --- |
| 空 depot 与离线重建 | A 用空 depot、空缓存在线严格恢复 Zstd。B 复制项目到另一根，换空 depot，仅保留对象缓存并断网。请求计数为零，运行结果、树哈希相同。删除下载缓存，两份安装仍可运行。另删一个所需对象并用新 depot 重试，报 UUID 或 Artifact 名与树哈希。 | 通过两个严格恢复命令重跑[原生镜像测试](src/resolver/install/tests/mirror.rs)。现有 [JSON 预取实验](profiles/2026-12-10/report.md) 仅覆盖源码。 |
| 两个项目共享源码 | A、B 各有 Project 和 Manifest，共用只读的后置 depot，各有首个可写 depot。新进程比较同 UUID、同树的 `pathof`，应指向同一文件，项目根无逐包链接。只更新 B 后加载两种版本并存的不同 slug。A 的路径和锁均不变。 | 已有[共享 depot 实验记录](docs/native-design.md)与[多 depot 入口](src/main.rs)。新增两项目、两个真实源码树及路径断言。首版先用两个预生成的锁，C 再测更新命令。 |
| 相对路径依赖 | Manifest 记录 `../LocalPkg`，整体搬迁项目与兄弟目录，从别的工作目录启动。检查 `pathof` 指向新位置的工作树，编辑源码后新进程读到新值。移动或删去依赖时错误标出缺失路径。修改开发包依赖声明时严格恢复拒绝漂移，普通写锁更新依赖图。 | 复用按锁恢复的[相对路径](tests/locked_paths.py)、[固定 Git 树](tests/locked_git.py)和 [workspace](tests/locked_workspace.py) 夹具。复杂来源的重新求解单独验收。 |
| 平台选择与完整性 | 首版固定 Linux/glibc 的树和实际库路径。随后给相同 Artifact 名至少两个目标条目，比较目标 Julia 与 Rust 选择的树。无匹配项报平台和标签。每个宣称支持的平台都在对应 runner 加载并调用库。篡改归档、执行位或链接目标须使相应校验失败。并发安装同树、中途终止再重试，只发布完整对象。 | [Zstd 实验](docs/native-design.md)给出一个平台的预期。保留[完整性和重试测试](src/resolver/install/tests/artifacts.rs)，并在跨文件系统的环境验证并发安装。支持新平台前需在对应环境实测。 |
| 严格恢复与版本化锁 | 普通 Manifest 与 `Manifest-vX.Y.toml` 故意锁不同树，另测仅有普通锁。用目标 Julia 对照选取，两个严格入口恢复前后逐字节比较 Project、所有 Manifest 及适用的附加锁（备份后 `cmp`）。缺少所需锁、改变 compat、改动引用锁摘要或指定错误目标时，安装前非零退出，无写锁、求解或新包落盘。 | [CLI 测试](tests/resolve.py)有文件选择与试算只读断言，[StaticArrays](profiles/precompile/StaticArrays/)有真实锁。新增双锁不同树、缺锁及跨文件绑定漂移。 |
| Pixi prefix 所有权 | 先运行 `pixi install --locked`，记录 prefix 文件清单、内容摘要和 `pixi.lock`，再用 `pixi run --as-is` 在选定环境执行 rgv 任务。核对 `Sys.BINDIR`、活动项目和实际库路径。对照前后清单、锁字节、`conda-meta/`，rgv 只向其缓存和 Julia depot 安装。换命名环境、任务工作目录和外置 prefix 重测，禁止 rgv 在 Pixi prefix 调 Installer。 | 已有 [Linux 缓存命中实验](docs/native-design.md#observations-used-to-design-acceptance-tests)。新增带任务和两份锁的可重放项目、空缓存及只读 prefix 测试。 |
| 预热是否有效 | 分开计时同步、预热和首次正确执行，记录 Julia 构建、CPU 目标、preferences、编译选项、worker 数和实际缓存写入。每轮新建可写 depot，冷热交替。跨机器另计传输、解包和重编译，用同一计算断言判定可用。 | 可直接复用 [StaticArrays 项目与步骤](profiles/precompile/README.md)和[五轮原始样本](profiles/precompile/samples.csv)。历史条件为 Linux x86-64、Julia 1.13.2、CPU 目标 generic、4 workers、相同源码缓存且 Pkg 离线。跨机器数据需另采。 |

## 5. 首批安装任务

第 1 至 4 项已有[参考夹具](zstd-smoke/README.md)、[Manifest 读取器](src/resolver/environment/locked.rs)、[树安装器](src/resolver/install.rs)和 [Artifact 选择器](src/resolver/install/artifacts.rs)。第 5 项涵盖[两个严格恢复命令](https://github.com/VANvonZHANG/rgv/issues/12)、[离线重建与共享 depot](https://github.com/VANvonZHANG/rgv/issues/13) 和[失败恢复](https://github.com/VANvonZHANG/rgv/issues/14)。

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
