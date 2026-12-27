# RGV for Julia 开发路线图

[English roadmap](ROADMAP.md)

优先用 Pixi。选好 Julia 并备好注册表输入后，只有注册表包和标准库的项目可以只凭 `Project.toml` 运行 `rgv sync` 或 `rgv instantiate`。Rust 在缺锁时建锁，锁过期时刷新，有效时直接安装并保留原字节。[普通恢复](https://github.com/VANvonZHANG/rgv/pull/160) · [严格恢复](https://github.com/VANvonZHANG/rgv/pull/147)

**运行时分工。** Pixi 管理命名环境和 `pixi.lock`。使用 Juliaup 时选择已安装的通道。RGV 也可以自行安装官方 Julia。三条路径都用同一个 Rust 安装器按锁恢复 Julia 包，默认使用 JLL 的原生 Artifact。

## 1. 当前基线

「已实现」指当前 CLI 提供的能力。「仅实验验证」限于记录的输入和机器。第 2 节保留首版范围，第 3 节区分已完成的里程碑和后续工作。构建和回归入口见 [README](README.md) 与[当前架构说明](docs/architecture.md)。

| 状态 | 能力 | 接手时要知道的事实与证据 |
| --- | --- | --- |
| 已实现 | 试算、写锁与升级 | `resolve` 预览解。`lock` 为 Julia 1.12 写 Manifest 2.0，为 1.13 写 2.1。`update [NAME]` 从有效锁升级。安装另行执行。[写锁](src/resolver/manifest.rs) · [CLI 回归](tests/workflow.py) |
| 已实现 | 注册表快照 | 按 UUID 和 Git 树哈希校验快照。离线复用时重新校验，损坏后可联网补齐。[快照](src/resolver/registry/snapshot.rs) · [示例](README.md#reuse-a-verified-registry-snapshot) |
| 已实现 | 同步、预热、执行 | 两条恢复命令共用 Rust 实现。`rgv precompile` 通过 Julia Base 预热已安装的包。`sync`、`instantiate` 和 `add` 也支持 `--precompile`。`run` 转发参数和退出状态。[CLI 与 depot](src/main.rs) · [预编译](#f--julia-预热与-pkg-退出) |
| 已实现 | 现有 Conda 安装命令 | Linux x86-64 上，`rgv provision` 用 Rattler 安装所选 Manifest 指定的 Julia 1.12 发行版和系统依赖，再用安装后的标准库校验 Manifest。[运行时安装](src/resolver/provision.rs) · [命令行测试](tests/provision.rs) |
| 仅实验验证 | 固定快照的试算、元数据和源码复用 | Linux x86-64、Julia 1.13.2 下，StochParticles 的 304 个非标准库包在该快照上与 Pkg 选出的 UUID、版本一致。另一组 JSON 实验验证了四棵源码树的离线复用。可重放成功与冲突两类输入。[报告](profiles/2026-12-10/report.md) · [重放材料和测量条件](profiles/README.md) |
| 仅实验验证 | 加载、缓存和跨语言环境 | StaticArrays 的五组冷热试验校验了计算、参数和缓存写入。另有 Linux x86-64 上 Zstd 原生 Artifact 与手工 Conda 覆盖的实际加载记录，以及 Pixi 在已有 Conda 缓存、预热 depot 上运行 CodecZstd 的往返测试。三者分别检验 Julia 缓存、二进制来源和任务调用。[StaticArrays 夹具与数据](profiles/precompile/README.md) · [Zstd 和 Pixi 实验摘要](docs/native-design.md#observations-used-to-design-acceptance-tests) |
| 已实现 | Rust 按锁恢复 Zstd | Linux x86-64 和 ARM64（glibc）上，`sync --locked` 和 `instantiate --locked` 共用 Rust 安装器。安装器从已校验的包源码中选择非 lazy 的 Artifact，支持从已校验的树离线恢复。[安装器](src/resolver/install.rs) · [Julia 加载测试](zstd-smoke/README.md#check-the-rust-installer) |
| 已实现 | 官方 Julia 与现有通道 | Linux x86-64（glibc）上，`rgv julia install` 选择、校验和缓存官方 Julia。保留归档后可以离线重建。项目命令也可指定已有的可执行文件或 Juliaup 通道。[选择](src/resolver/runtime.rs) · [安装](src/resolver/runtime/official.rs) · [离线重放](tests/official_relocated.py) |
| 已实现 | Pixi 已有环境离线运行 | Linux x86-64 上由 Pixi 0.86.0 提供 Julia 1.12.7。RGV 在只读环境中用备好的对象离线恢复、预编译和运行 CodecZstd。[样例](examples/pixi-zstd/README.md) · [重放](tests/pixi.py) · [双锁检查](tests/pixi_locks.py) |
| 已实测 | 三条路径共用包缓存 | Pixi 0.86.0 使用已有只读环境，Juliaup 1.24.0 提供已安装通道，纯 RGV 离线重建官方 Julia。三者共用一次准备的包对象，分别用两个按锁命令恢复到六个空 depot。预编译和运行都使用 Julia 1.12.7。CodecZstd 0.8.7 加载 Zstd 10507，全部 256 个字节往返一致。断网阶段无联网尝试，项目与锁文件逐字节不变。[对照验收](https://github.com/VANvonZHANG/rgv/pull/147) |
| 已实现 | 复杂来源 | RGV 联合求解本地路径、Git 来源和工作区成员，声明变化后刷新共享 Manifest。[混合来源](tests/mixed_sources.py) · [刷新](tests/source_refresh.py) |
| 已实现 | 项目命令 | `rgv init` 创建项目。`rgv add` 和 `rgv remove` 按名称增删直接依赖并更新所选 Manifest。[项目命令](tests/project_commands.py) · [编辑来源](tests/edit_sources.py) |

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

**复现首版基线。** 在夹具目录执行，令 `JULIA_BIN` 指向上述 Julia，`rgv` 在 PATH 中。工作目录、缓存和首个 depot 均可换位置。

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

B1 至 B15、C7、D1 至 D5、E1 至 E3 和 [F1 至 F5](#f--julia-预热与-pkg-退出) 均已完成。E4 已完成单个 Zstd 构建的按需复用。G 计划将该实验推广到其他项目和构建。E5 仍为可选项。

D1 让 Pixi 任务和官方 Julia 安装器可以分别推进。Pixi 离线验收和 D5 使用不同的锁。通用项目锁定 `Zstd_jll 1.5.7+2`，[D5 样例](zstd-smoke/Manifest.toml)保留 `1.5.7+1`。

### A · 扩展原生安装

从首版已能安装的注册表包闭包扩展到更多来源。

用户可以在另一目录恢复带相对路径包或固定 Git 源的项目，按目标平台安装 JLL，显式准备离线工作负载所需的 lazy Artifact。

**实现与复用。** [原生安装器](src/resolver/install.rs)已处理多种来源、workspace 根、受信任的构建步骤、平台标签（含 libc、ABI、扩展标签）、平台选择脚本和 Overrides。沿用[环境选择逻辑](src/resolver/environment.rs)及首版的树校验与发布流程。

**验收。** 第 4 节的路径、双平台及共享用例通过。固定 Git 版本恢复到锁定树。用本地镜像核对所需 lazy 对象在断网前已物化。运行平台脚本、构建成功和构建失败夹具，核对所选树、错误归属和重试结果。

### B · 原生求解与写锁

#### 已完成的注册表包与标准库恢复

| 步骤 | 行为 | 证据 |
| --- | --- | --- |
| B1 | 共用原生安装器，`--locked` 拒绝缺锁和过期锁。 | [#155](https://github.com/VANvonZHANG/rgv/pull/155) |
| B2 | 为 Julia 1.13 新建锁并安装。 | [#156](https://github.com/VANvonZHANG/rgv/pull/156) |
| B3 | 刷新过期锁，保留兼容版本和固定包，恢复成功后才替换旧锁。 | [#158](https://github.com/VANvonZHANG/rgv/pull/158) |
| B4 | 写入 Julia 1.12 的锁，两种格式均与 Pkg 对照。 | [#159](https://github.com/VANvonZHANG/rgv/pull/159) |
| B5 | 在 Pixi、已有 Juliaup 通道和纯 RGV 下对照两条普通命令。 | [#160](https://github.com/VANvonZHANG/rgv/pull/160) |

[普通恢复测试](tests/plain_restore.py)覆盖两种格式。[运行时对照](tests/codec_providers.py)保留 [CodecZstd 示例](examples/pixi-zstd/app)的原始文件。在 Julia 1.12.7 上核对 CodecZstd 0.8.7、`Zstd_jll 1.5.7+2`、库版本 10507 和全部 256 个字节的往返结果。

#### 本地包、Git 和工作区

新项目声明[本地依赖](https://github.com/VANvonZHANG/rgv/pull/167)后，可以直接执行 `rgv sync` 或 `rgv instantiate`。若已有受支持的有效锁，也可以加上 `--locked`。

```toml
[deps]
OceanTools = "4e79f4d0-96c0-4bde-82f3-84268f4b9369"

[sources]
OceanTools = { path = "../OceanTools" }
```

也可以把路径一行换成 [Git 来源](https://github.com/VANvonZHANG/rgv/pull/168)，例如 `OceanTools = { url = "https://example.org/OceanTools.jl.git", rev = "my-fix" }`。[工作区根项目](https://github.com/VANvonZHANG/rgv/pull/170)在项目文件中列出成员。

```toml
[workspace]
projects = ["Ocean", "Atmosphere", "Coupler"]
```

选好 Julia 并提供源码和注册表输入后，任一恢复命令都能求解并安装。有效锁跳过求解。`--locked` 要求有效锁，绝不改写。失败直接报告原生错误。`rgv resolve` 只预览，`rgv lock` 写锁不安装，`rgv update [NAME]` 从有效锁升级，供安装前审查。只有 `init`、`add`、`remove` 会创建或编辑项目声明。

[来源刷新](https://github.com/VANvonZHANG/rgv/pull/171)覆盖 Git 和工作区变更。[混合项目测试](https://github.com/VANvonZHANG/rgv/pull/172)覆盖三种 Julia 来源。

| 已完成任务 | 直接前置 | 验收标准 |
| --- | --- | --- |
| B6 本地包 | B5 | 将根包、相对路径来源与注册表包、标准库一起求解。读取各包的实际依赖和兼容条件。按声明所在项目解析路径，按所选 Manifest 的位置写相对路径。整体搬迁、编辑源码后仍能就地加载。路径缺失或包名、UUID、来源不符时报错。 |
| B7 Git 来源 | B6 | 读取分支或提交下指定子目录或仓库根的包元数据。锁定并校验实际源码树，离线复用。分支前进后仍按锁安装，直到更新范围包含该包或声明改变。支持本地仓库、`file://` 与公开 HTTPS，不读用户凭据，不改信任设置。 |
| B8 工作区 | B6 | 从根或任一成员出发，将全部依赖、成员间的本地引用和兼容条件联合求解，写入同一份选定的 Manifest。冲突须指明成员与包。 |
| B9 刷新与升级 | B7、B8 | 识别本地依赖、来源、修订和成员声明的改动。保留兼容选择、来源约束和有效的固定包。遵循定向与全量升级范围。严格模式拒绝漂移。区分过期、损坏、错误目标与冲突。失败保留旧锁和已校验缓存，重试成功后重复执行无额外改动。 |
| B10 混合项目 | B9 | 混合路径包、Git 子目录、工作区和注册表包。在 Julia 1.12、1.13 下，用独立副本与对应 Pkg 对照两条命令。优先实测 Pixi，再测已有 Juliaup 和纯 RGV。覆盖建锁、刷新、按锁恢复、迁移、断网和重试。核对加载路径与结果，跟踪恢复以排除 Pkg 调用。保护 Pixi 前缀、`pixi.lock`、示例锁和 B1 至 B5 回归。 |

#### 项目命令

激活提供 Julia 的 Pixi 环境并备好注册表后，可以[创建项目](https://github.com/VANvonZHANG/rgv/pull/179)、[按名称添加包](https://github.com/VANvonZHANG/rgv/pull/180)和[移除直接依赖](https://github.com/VANvonZHANG/rgv/pull/181)。

```sh
rgv init MyProject
cd MyProject
rgv add CSV DataFrames
rgv add CSV@0.10
printf '%s\n' 'using CSV, DataFrames' > check.jl
rgv run check.jl
rgv remove CSV
```

[编辑来源和成员依赖](https://github.com/VANvonZHANG/rgv/pull/182)复用 B9 的刷新能力。[端到端验收](https://github.com/VANvonZHANG/rgv/pull/183)扩展了 B10 的对照测试。项目命令由 Rust 实现，失败时不回退到 Pkg。

| 已完成任务 | 直接前置 | 验收条件 |
| --- | --- | --- |
| B11 创建项目 | 无 | `rgv init` 使用当前目录，`rgv init MyProject` 接受新目录或空目录。无需 Julia 或联网即可创建 Julia 环境。能运行脚本，重复执行不覆盖用户文件。 |
| B12 添加注册表包 | B5 | 按名称查出唯一 UUID。支持 `rgv add CSV`、批量添加和版本约束。编辑 `[deps]` 和适用的 `[compat]`，用选定的 Julia 和注册表求解并安装，支持离线输入。保留有效 pin、已有约束、注释和无关配置。名称缺失、歧义或冲突时整批失败。成功后可直接运行。 |
| B13 移除直接依赖 | B12 | `rgv remove CSV` 只移除选中的直接依赖及其不再使用的约束和来源。保护弱依赖、extras、targets 和扩展。锁中保留仍可达的包。名称不存在或仅为间接依赖时报告原因且不改文件。保留源码、其他项目和共享缓存。 |
| B14 编辑来源和成员依赖 | B13、B9 | `rgv add --path ../OceanTools` 和 `rgv add --git URL --rev main` 从包元数据读取身份，Git 可指定 `--subdir DIR`。在 `[sources]` 中写相对路径或 Git 来源，精确锁定 Git 树。沿用现有信任规则。用 `--project` 指定增删依赖的成员，为全部成员求解共享锁。 |
| B15 验收完整流程 | B11、B14、B10 | 运行示例，覆盖各类来源的更新、同步、重建和离线重试。用 Julia 1.12 和 1.13 核对加载路径与锁内容，在隔离副本用 Pkg 对照。先测 Pixi，保持前缀只读和 `pixi.lock` 不变，再测已安装的 Juliaup 和纯 RGV。跟踪子进程。 |

每次编辑一并核对项目文件和选中的 Manifest。失败后逐字节比较，实测两个进程并发写入和两次写入之间中断。重试后文件应一致，且不丢失并发修改。

### C · 定向更新与原型退役

[生产命令已切换到 resolvo](https://github.com/VANvonZHANG/rgv/pull/91)。[C7](https://github.com/VANvonZHANG/rgv/pull/93) 使定向升级按 UUID 和当前 Manifest 中的必需依赖关系选择可变范围。`update NAME` 允许目标及其间接依赖升级，保留其他直接依赖和固定版本。`update` 考虑全部可升级包。用户可以在安装前审查差异。

保留[试算](tests/resolve.py)与[公开命令回归](tests/workflow.py)。验证重命名、共享间接依赖、固定版本和冲突。升级失败时旧锁仍可用。离线缺项后能够补齐重试，旧试算参数给出迁移提示，不再创建旧版缓存。

### D · 管理 Julia 运行时

官方安装器支持 Linux x86-64（glibc）。D5 使用 Manifest 2.0 和 Julia 1.12.7。B4 已为 Julia 1.12 实现原生写锁，格式为 Manifest 2.0。Julia 1.13 使用 2.1。

| 使用路径 | 谁提供 Julia | RGV 的职责 |
| --- | --- | --- |
| Pixi + RGV | Pixi 按 `pixi.lock` 安装命名环境。 | 使用环境中的 Julia，包与预编译文件写到环境外。 |
| Juliaup + RGV | Juliaup 管理已安装的通道。 | 通过启动器配置解析 `--channel`。缺少指定通道时直接报错。 |
| 纯 RGV | `rgv julia install` 获取官方发行版。 | 根据项目固定版本或 Manifest 选版。用 `--keep-archive` 留存经校验的归档，供离线重建。 |

三条路径都读取 `Project.toml` 和选中的 Manifest，无需 `rgv.lock`。仍可用 `--julia` 指定外部 Julia。[选择规则](README.md#how-rgv-fits-with-pixi)

| 已完成里程碑 | 前置 | 验收内容 | 证据 |
| --- | --- | --- | --- |
| D1 · 统一 Julia 选择 | 无 | 让 `PATH` 指向 Julia A，用 `--julia` 或 `--channel` 显式选择 Julia B。核对严格恢复、预热和执行的实际路径、版本、标准库和所选 Manifest。显式目标缺失或不兼容时停止，不切换或下载。 | [#98](https://github.com/VANvonZHANG/rgv/pull/98) · [#99](https://github.com/VANvonZHANG/rgv/pull/99) · [runtime](tests/runtime.py) |
| D2 · 安装官方 Julia | D1 | 没有本地 Julia 时，按指定版本和平台取得官方归档。验证 SHA-256、解压并检查运行时。篡改、平台不符或中断时不发布残缺安装，重试成功。 | [#111](https://github.com/VANvonZHANG/rgv/pull/111) · [#112](https://github.com/VANvonZHANG/rgv/pull/112) · [#113](https://github.com/VANvonZHANG/rgv/pull/113) · [official_recovery](tests/official_recovery.py) |
| D3 · 多版本与共享缓存 | D2 | 两个项目共用同一发行版，第二次不重复下载。并存另一版本，切换项目时各自使用正确的 Julia。并发安装只发布一份完整结果。 | [#117](https://github.com/VANvonZHANG/rgv/pull/117) · [#118](https://github.com/VANvonZHANG/rgv/pull/118) · [#119](https://github.com/VANvonZHANG/rgv/pull/119) · [official_switch](tests/official_switch.py) · [official_concurrent](tests/official_concurrent.py) |
| D4 · 固定版本与离线复用 | D3 | 固定到精确发行版。断网后复用已验证的安装或从缓存归档重建。缓存缺失、损坏或与项目约束冲突时准确报错，不改用其他版本。 | [#125](https://github.com/VANvonZHANG/rgv/pull/125) · [#126](https://github.com/VANvonZHANG/rgv/pull/126) · [#127](https://github.com/VANvonZHANG/rgv/pull/127) · [#129](https://github.com/VANvonZHANG/rgv/pull/129) · [official_pin](tests/official_pin.py) · [official_rebuild](tests/official_rebuild.py) |
| D5 · 从空机器运行项目 | D4 | 从空缓存联网取得 Julia 并按锁恢复项目。换目录、清空安装和 depot，仅保留准备好的运行时归档、校验信息及 Julia 对象缓存。断网后用两个严格入口分别重建，再运行同一脚本。 | [#135](https://github.com/VANvonZHANG/rgv/pull/135) · [#136](https://github.com/VANvonZHANG/rgv/pull/136) · [#138](https://github.com/VANvonZHANG/rgv/pull/138) · [official_manifest](tests/official_manifest.py) · [official_relocated](tests/official_relocated.py) · [official_missing](tests/official_missing.py) |

**D5 重放。** [Linux 工作流](.github/workflows/ci.yml)用空 `PATH` 准备项目，只迁移已校验的归档、元数据和包对象树。两个按锁命令分别离线恢复到新 depot。测试核对实际加载的库、可执行文件、Zstd 10507 和全部 256 个字节，要求项目文件不变、联网尝试为零。

**保留现有命令。** [`rgv provision`](src/resolver/provision.rs) 仍用 Rattler 向 `.rgv/env/` 安装 Conda 版 Julia。保留[回归测试](tests/provision.rs)。独立 Conda 求解、锁定和刷新仍在范围外。

### E · 直接集成 Pixi

| 里程碑 | 前置 | 验收内容或计划 | 状态与证据 |
| --- | --- | --- | --- |
| E1 · 识别 Pixi 运行时 | D1 | 从已激活的命名环境取得 Julia。用另一套系统 Julia 干扰选择，验证实际路径属于目标环境。环境缺少匹配的 Julia 时报告错误。 | 已完成 · [#104](https://github.com/VANvonZHANG/rgv/pull/104) · [runtime](tests/runtime.py) |
| E2 · 提供任务模板 | E1 | 提供可重放的 Pixi 项目，明确 RGV 的来源。任务从独立的 Julia 子目录恢复和运行 Zstd，转发参数及退出状态。 | 已完成 · [#105](https://github.com/VANvonZHANG/rgv/pull/105) · [pixi](tests/pixi.py) |
| E3 · 联合验证两份锁 | E2 | 由 Pixi 按锁安装，RGV 按 Manifest 恢复。执行第 4 节的只读环境检查。分别使两份锁过期，由各自工具报错。 | 已完成 · [#106](https://github.com/VANvonZHANG/rgv/pull/106) · [#107](https://github.com/VANvonZHANG/rgv/pull/107) · [#134](https://github.com/VANvonZHANG/rgv/pull/134) · [pixi_locks](tests/pixi_locks.py) · [pixi](tests/pixi.py) |
| E4 · 可选的二进制复用 | E3 | 保留 JLL 包，仅支持工作区内的 linux-64 环境、glibc、Zstd_jll 1.5.7+2 和 conda-forge Zstd 1.5.7 hb78ec9c_7。分别运行原生和映射版 Zstd，核对库、`zstd`、`zstdmt`、版本和往返字节。映射冷装不请求原始 Artifact。 | 此构建已完成 · [示例](examples/pixi-zstd-reuse/README.md) · [ABI 对照](tests/pixi_zstd_compat.py) · [离线验收](tests/pixi_zstd_reuse.py) |
| E5 · 评估更深的集成 | E3 | 记录任务模板还解决不了的实际问题，再决定是否需要 `pixi-rgv` 或插件。用同一项目验证收益，保留任务入口。 | 后续可选 |
| E6 · 让 Julia 包使用 Pixi 提供的运行时 | E3 | 先用 [PythonCall](https://juliapy.github.io/PythonCall.jl/stable/pythoncall/) 调用 NumPy。两个项目共用 Julia depot，分别在不同的只读 Pixi 环境中离线运行。核对计算结果，确认 `sys.executable`、实际加载的 `libpython` 和 NumPy 均来自各自选定的环境。 | PythonCall 已完成 · [示例](examples/pixi-pythoncall/README.md) · [离线验收](tests/pixi_pythoncall.py) |

**E6 配置。** 由各项目显式选择。在 Pixi 任务中设置 `JULIA_CONDAPKG_BACKEND=Null`，并用 `JULIA_PYTHONCALL_EXE` 指向所选环境的 Python。在 `PATH` 中放入另一套 Python 进行测试。指定的解释器缺失或不兼容时，报错并停止，不切换解释器或另装环境。`pixi.lock` 和 Julia Manifest 均须逐字节保持不变。

**E6 后续候选。** 评估用 `PYTHON` 配置 [PyCall](https://github.com/JuliaPy/PyCall.jl/blob/v1.97.0/deps/build.jl)，通过项目偏好设置指定 [RCall](https://juliainterop.github.io/RCall.jl/stable/installation/)（`Rhome`、`libR`）和 [HDF5](https://juliaio.github.io/HDF5.jl/stable/)（`libhdf5`、`libhdf5_hl`）使用的库。机器相关路径仅存于本地，保留用户已有设置。即便 Pixi 已提供外部软件，也不能修改或跳过必要的 `deps/build.jl`，执行前仍须获得[显式授权](README.md#run-trusted-julia-build-scripts)。E4 记录 Zstd 示例，G 负责通用的 JLL 映射。

**职责。** Conda 需求只在 Pixi 工作区声明。RGV 不往 Pixi 环境安装包，也不从 Julia 依赖中汇总另一套 Conda 约束。已有 JLL 默认使用原生 Artifact。仅凭包名、文件或版本相同无法证明兼容。[二进制复用条件](docs/native-design.md#native-libraries-and-jlls)

### F · Julia 预热与 Pkg 退出

Rust 检查已安装的项目，再以 `--startup-file=no` 和 `JULIA_LOAD_PATH=@:@stdlib` 启动[选定的 Julia](src/resolver/runtime.rs)。RGV 直接调用 `Base.Precompilation.precompilepkgs`。Julia Base 负责调度包和扩展、锁定缓存文件并判断何时需要重新编译。`rgv run` 保持独立，由 Julia 按需编译。

| 任务 | 直接前置 | 已验证的行为 | 状态与证据 |
| --- | --- | --- | --- |
| F1 检查环境与 Julia 接口兼容性 | B15 | Rust 与 Julia 选中的项目、Manifest 和 depot 顺序一致。预编译前，RGV 检查锁、包源码、必需的 Artifact、可信产物和 Julia 接口。 | 已完成 · [#191](https://github.com/VANvonZHANG/rgv/pull/191) |
| F2 将 CLI 切换到 Julia Base | F1 | RGV 已移除 `Pkg.precompile` 调用。直接调用 Base 时启用严格错误检查和逐包计时，保留 Julia 退出码，间接依赖失败时也会指出包名。 | 已完成 · [#192](https://github.com/VANvonZHANG/rgv/pull/192) |
| F3 控制并发与复用缓存 | F2 | 不同项目和来源不同的兼容 Julia 安装可复用缓存，RGV 和 Pkg 也能双向复用。测试覆盖冷启动、重复预热、只读共享 depot、并发写入、中断、重试和修改源码后的缓存失效。Julia 1.12 和 1.13 各用自己的缓存。 | 已完成 · [#195](https://github.com/VANvonZHANG/rgv/pull/195) |
| F4 验证扩展与异常恢复 | F2 | 测试覆盖扩展触发条件齐全和缺失、编译期偏好变化、`__init__` 副作用和按需加载的 Artifact。失败时指出包名。修复后可重试，无需额外授权。 | 已完成 · [#194](https://github.com/VANvonZHANG/rgv/pull/194) |
| F5 验收发布构建并审计 Pkg 调用 | F3、F4 | 发布构建通过离线运行、缓存复用和 Pkg 导入检查。性能报告已公开测量步骤和原始数据。 | 已完成 · [#196](https://github.com/VANvonZHANG/rgv/pull/196) |

#### 命令行为

| 命令 | 预编译范围 |
| --- | --- |
| `rgv precompile` | 预热选定项目。RGV 不求解、不安装、不下载、不写锁。缺锁或锁过期时停止并提示先执行 `rgv sync`。 |
| `rgv --project App precompile CSV DataFrames` | 包名必须能唯一确定选定项目的直接依赖。共享锁必须有效。只检查指定包、所需依赖和适用扩展的安装状态。 |
| `rgv precompile --workspace` | 从任意成员找到最外层声明的工作区。在根项目和各成员自己的环境中分别预热，覆盖嵌套成员和未被其他成员引用的成员。此选项与包名互斥。 |
| `rgv sync --precompile`、`rgv instantiate --precompile` | 按原有规则恢复，再预热选定项目。加 `--workspace` 预热整个工作区。保留 `--locked` 的严格检查。 |
| `rgv add CSV --precompile` | 预热选定项目中指定的包、有变化的包、受影响的依赖方、所需依赖和新启用的扩展。覆盖注册表、本地路径和 Git 来源。即使锁没有变化，也重新检查指定包的缓存。不接受 `--workspace`。 |

恢复和添加命令默认跳过预编译。未指定 `--precompile` 时，这些命令拒绝 `--jobs` 和 `--workspace`。指定 `--jobs N` 时，N 必须为正整数，RGV 将其写入 Julia 子进程的 `JULIA_NUM_PRECOMPILE_TASKS`。否则沿用环境变量，再按 Julia 默认值处理。工作区成员依次预热，共用同一个并发上限。

RGV 在修改文件前检查参数和运行时支持情况。安装失败时跳过预编译。安装成功后若预编译失败，RGV 保留安装结果、项目文件和锁，返回非零退出码，并提示用 `rgv precompile` 重试。工作区整体验证失败时停止。如果某个成员预编译失败，RGV 继续处理独立成员，最后列出失败和受阻的成员并返回非零退出码。

#### 版本兼容与执行权限

- **Julia 接口。** 兼容层检查 Julia 1.12.x 和 1.13.x 是否提供所需的内部批量入口。该入口不在 [Julia 公开 API](https://docs.julialang.org/en/v1/manual/faq/#Public-API) 范围内。同样的调用在 1.12.7 上返回 `nothing`，在 1.13.2 上返回 `Vector{String}`。测试直接检查生成的缓存。接口不兼容时，RGV 报告检测到的版本和支持的版本，不会自动切换 Julia 或回退到 Pkg。
- **可信产物。** 只有显式授权的按锁恢复才能执行构建脚本或 Artifact 选择脚本。RGV 在本机记录包身份、平台和选中的树，校验选择脚本及相关环境输入的摘要，不保存环境变量原值。可移植的锁不保存机器路径。记录缺失、过期或产物无法验证时，RGV 停止预编译并指出包名，即使 Pkg 已完成构建也一样。审查脚本后，可信构建可用 `rgv sync --locked --allow-build-scripts`，可信选择脚本可用 `rgv sync --locked --allow-artifact-hooks`。
- **离线使用。** 单独预编译和组合命令都支持 `--offline`。RGV 禁止自身下载并设置 `JULIA_PKG_OFFLINE=true`。包代码仍可能访问网络。按锁恢复时用 `--prefetch-artifact PACKAGE:NAME` 提前备好实际需要的按需资源。
- **缓存归属。** RGV 保留 Julia 的 depot 顺序，支持 `--depot` 和 `--reuse-depot`。Julia 判断缓存是否有效，并尊重 `__precompile__(false)`。预编译期间可能运行包的初始化代码。额外的加载验证只在测试中执行。

#### F5 验收

[验收测试](https://github.com/VANvonZHANG/rgv/blob/8ed99f02e476daea44eed8f6dc7be7cf268055e5/tests/README.md#julia-base-precompilation)使用发布构建。合并前必须通过正确性和缓存复用检查。性能指标仅作参考。

| 必须通过的检查 | 覆盖范围 |
| --- | --- |
| Julia 稳定版 | Linux x86-64 CI 测试 1.12.7、1.13.2 以及 1.12.x 和 1.13.x 各自的最新补丁版。相同版本只测一次。新增次版本须先通过同一套行为测试，才能声明支持。 |
| 离线运行路径 | Pixi 和已安装的 Juliaup 通道均用 1.12.7。纯 RGV 使用 1.12.7 和 1.13.2。每条路径都覆盖下列两组输入和缓存复用。 |
| Linux ARM64 | CI 使用已有的 Julia 1.12.7 验证核心预编译和缓存复用。官方 Julia 安装器仍只覆盖 Linux x86-64。 |

CI 单独检查下一个可用的候选发布版和 Nightly。两者只预警，不阻止合并。

- **输入。** Julia 1.12.7 和 1.13.2 自带的 Pkg 能逐字节复现 `tests/fixtures/precompile/StaticArrays/` 下的 `Manifest-v1.12.toml` 和 `Manifest-v1.13.toml`。两份锁固定 StaticArrays 1.9.24、StaticArraysCore 1.4.4、PrecompileTools 1.3.4 和 Preferences 1.6.1。随 Julia 发行的库使用对应版本。其他补丁版使用临时锁。测试用独立副本分别从 `Project.toml` 和固定注册表快照求解、从有效锁恢复，再与 Pkg 对照。[历史项目](profiles/precompile/StaticArrays/)保持不变。
- **缓存验证。** 空缓存下，新进程用 [`--compiled-modules=strict`](https://docs.julialang.org/en/v1/manual/command-line-interface/) 加载 StaticArrays 失败。预热后，另一进程通过了[计算断言](profiles/precompile/StaticArrays/smoke.jl)。再次预热时缓存内容保持不变。复用测试还检查了包的顶层代码只执行一次。命中缓存时可能更新时间戳。
- **离线验证。** 测试从外部阻断网络，用主动连接确认拦截生效。恢复、预编译和运行期间联网尝试次数均为零。每组使用空的首个可写 depot，记录可执行路径、版本、Manifest 摘要和后端。Pixi 前缀保持只读，`pixi.lock` 不变。预热前后项目和锁文件逐字节一致。
- **Pkg 审计。** 测试跟踪了子进程参数、模块加载事件，以及每个受管理的 Julia 进程启动和退出时的模块。对不依赖 Pkg 的项目，即使遇到依赖冲突、对象损坏或不支持的钩子，也未发现导入或调用 Pkg。独立测试验证了备齐按需资源后的离线行为，并分别确认了由 `LazyArtifacts`、用户脚本和可信选择脚本发起的 Pkg 导入。
- **性能。** [报告和原始数据](https://github.com/VANvonZHANG/rgv/blob/8ed99f02e476daea44eed8f6dc7be7cf268055e5/profiles/precompile/base.md)对照了 Julia 1.13.2 上的 Pkg、F2 前的两个 RGV 版本和改用 Base 的新 CLI。每种配置运行五次。热缓存和共享缓存下的 80 次测量均未改变缓存内容。报告列出了冷缓存、热缓存和共享缓存下的预编译耗时、首次正确运行耗时、峰值内存、新增缓存字节数和 Julia 启动次数的中位数与范围。

### G · 在不同 Julia 项目中复用经验证的 Pixi 二进制文件

**计划中。** E4 已验证[一个 Zstd 构建](examples/pixi-zstd-reuse/README.md)可以提供 JLL 所需的文件。G 让项目查看现有 Pixi 环境、显式选择已验证的构建，并能切回原生 Artifact。首批限于 Linux x86-64、glibc、Julia 1.12.7 和工作区内的 Pixi 0.86.0 环境。无需先做 E5。

[Pixi 将 Conda 包映射到 PyPI 发行包](https://github.com/prefix-dev/pixi/blob/v0.86.0/docs/concepts/conda_pypi.md#solvers)，再让 uv 求解剩余依赖。RGV 借鉴它记录[映射来源](https://github.com/prefix-dev/pixi/blob/v0.86.0/crates/pypi_mapping/src/lib.rs)和报告冲突的方式。Julia Manifest 仍决定使用哪个 JLL 包装器。选定目标平台的 Artifact 后，RGV 才能判断锁定的 Conda 文件能否提供**该 Artifact 的全部产品**。同名只用于发现候选。启用复用必须有针对具体构建、经过审核的证据。

| 阶段 | 前置条件 | 交付与验收 |
| --- | --- | --- |
| G1 · 发现候选 | E4 | [G1.1](https://github.com/VANvonZHANG/rgv/issues/216) 从 Zstd 开始，随 RGV 提供带验证依据的构建清单。[G1.2](https://github.com/VANvonZHANG/rgv/issues/217) 根据当前环境和平台，将 `pixi.lock` 与已安装文件、归属、摘要、链接及依赖逐一核对。[G1.3](https://github.com/VANvonZHANG/rgv/issues/218) 区分已验证、仅为候选、缺少产品、配置冲突、运行时自带和资料不足。只读本地元数据，不联网、不写入、不运行钩子或加载候选代码。 |
| G2 · 用 Rust 复用 Zstd | G1 | [G2.1](https://github.com/VANvonZHANG/rgv/issues/219) 一次检查整组请求，覆盖共享树、已有 Overrides 和产品路径偏好。[G2.2](https://github.com/VANvonZHANG/rgv/issues/220) 两个严格恢复命令共用[安装器](src/resolver/install.rs)和私有 depot。按需获取包装器源码，空缓存时也跳过已映射的 Artifact。[G2.3](https://github.com/VANvonZHANG/rgv/issues/221) 预编译和运行前重新检查。核对实际库句柄与命令，验证断网重放、项目隔离、迁移、重试和撤销。 |
| G3 · 验证第二个库和多库组合 | 对照依赖 G1.1，接入依赖 G2 | [G3.1](https://github.com/VANvonZHANG/rgv/issues/222) 用 StringEncodings 对照 Libiconv_jll 1.18.0+0 和 conda-forge libiconv 1.18 h0cb94f2_3，审核 ABI 差异，同时核对 libiconv 和 libcharset。[G3.2](https://github.com/VANvonZHANG/rgv/issues/223) 在同一项目中交换两个库的加载顺序。来源混用或任一项失败时不发布残缺映射。未通过的构建不纳入支持范围。 |
| [G4](https://github.com/VANvonZHANG/rgv/issues/224) · 衡量真实项目收益 | G3 | 对照原生和复用两条路径，分别测全空缓存、已有 Pixi 环境但 Julia 缓存为空、双方缓存已热。公布锁定输入、实际请求、传输字节、磁盘占用和校验耗时。同一棵树只计一次，纳入没有收益的项目。 |
| [G5](https://github.com/VANvonZHANG/rgv/issues/225) · 决定扩展范围 | G4 | 按实测需求、净收益和维护成本排序。若值得扩展，用可重放的原生对照、反例和 CI 验证下一组构建。否则记录保持现有范围的理由。 |

**边界。** RGV 维护清单，项目只需显式选择复用项。Conda 求解、前缀和锁由 Pixi 管理。保持两份锁、用户偏好和已有 Overrides 不变。绝对路径只存入项目本机 depot。默认使用原生 Artifact。明确请求复用后若验证失败，指出产品和原因并停止。用户本机校验候选时不得先下载原生 Artifact。原生对照下载只在资格验证测试中进行，钩子与构建脚本沿用已有授权规则。[Julia 覆盖机制](https://pkgdocs.julialang.org/v1/artifacts/#Overriding-artifact-locations) · [JLL 产品与偏好](https://docs.binarybuilder.org/stable/jll/)

## 4. 路径与锁的验收

用独立项目和新的首个可写 depot。恢复时先查有序 depot 和已校验的树，再访问网络。按锁恢复可用 `--cache-dir` 或 `RGV_CACHE_DIR` 指定缓存。[Pixi 样例](examples/pixi-zstd/README.md)使用同一个环境变量。可迁移的锁不记录本机安装路径与编译产物。[路径与锁的约定](docs/native-design.md)

| 用例（目标行为） | 操作与通过条件 | 现有证据 / 需新增的夹具 |
| --- | --- | --- |
| 空 depot 与离线重建 | A 用空 depot、空缓存在线严格恢复 Zstd。B 复制项目到另一根，换空 depot，仅保留对象缓存并断网。请求计数为零，运行结果、树哈希相同。删除下载缓存，两份安装仍可运行。另删一个所需对象并用新 depot 重试，报 UUID 或 Artifact 名与树哈希。 | 通过两个严格恢复命令重跑[原生镜像测试](src/resolver/install/tests/mirror.rs)。现有 [JSON 预取实验](profiles/2026-12-10/report.md) 仅覆盖源码。 |
| 两个项目共享源码 | A、B 各有 Project 和 Manifest，共用只读的后置 depot，各有首个可写 depot。新进程比较同 UUID、同树的 `pathof`，应指向同一文件，项目根无逐包链接。只更新 B 后加载两种版本并存的不同 slug。A 的路径和锁均不变。 | 已有[共享 depot 实验记录](docs/native-design.md)与[多 depot 入口](src/main.rs)。新增两项目、两个真实源码树及路径断言。首版先用两个预生成的锁，C 再测更新命令。 |
| 相对路径依赖 | Manifest 记录 `../LocalPkg`，整体搬迁项目与兄弟目录，从别的工作目录启动。检查 `pathof` 指向新位置的工作树，编辑源码后新进程读到新值。移动或删去依赖时错误标出缺失路径。修改开发包依赖声明时严格恢复拒绝漂移，普通写锁更新依赖图。 | 复用按锁恢复的[相对路径](tests/locked_paths.py)、[固定 Git 树](tests/locked_git.py)和 [workspace](tests/locked_workspace.py) 夹具。从零求解见[混合项目测试](tests/mixed_sources.py)。 |
| 平台选择与完整性 | 首版固定 Linux/glibc 的树和实际库路径。随后给相同 Artifact 名至少两个目标条目，比较目标 Julia 与 Rust 选择的树。无匹配项报平台和标签。每个宣称支持的平台都在对应 runner 加载并调用库。篡改归档、执行位或链接目标须使相应校验失败。并发安装同树、中途终止再重试，只发布完整对象。 | [Zstd 实验](docs/native-design.md)给出一个平台的预期。保留[完整性和重试测试](src/resolver/install/tests/artifacts.rs)，并在跨文件系统的环境验证并发安装。支持新平台前需在对应环境实测。 |
| 严格恢复与版本化锁 | 普通 Manifest 与 `Manifest-vX.Y.toml` 故意锁不同树，另测仅有普通锁。用目标 Julia 对照选取，两个严格入口恢复前后逐字节比较 Project、所有 Manifest 和适用的 `pixi.lock`（备份后 `cmp`）。缺少所需锁、改变 compat 或指定错误目标时，安装前非零退出，无写锁、求解或新包落盘。 | [CLI 测试](tests/resolve.py)有文件选择与试算只读断言，[StaticArrays](profiles/precompile/StaticArrays/)有真实锁。新增双锁不同树、缺锁及运行时不匹配用例。 |
| Pixi prefix 所有权 | 先运行 `pixi install --locked`，记录 prefix 文件清单、内容摘要和 `pixi.lock`，再用 `pixi run --as-is` 在选定环境执行 rgv 任务。核对 `Sys.BINDIR`、活动项目和实际库路径。对照前后清单、锁字节、`conda-meta/`，rgv 只向其缓存和 Julia depot 安装。换命名环境、任务工作目录和外置 prefix 重测，禁止 rgv 在 Pixi prefix 调 Installer。 | [空缓存、只读环境与迁移](tests/pixi.py) · [锁过期](tests/pixi_locks.py) |
| 预热是否有效 | 分开计时同步、预热和首次正确执行，记录 Julia 构建、CPU 目标、preferences、编译选项、worker 数和实际缓存写入。每轮新建可写 depot，冷热交替。跨机器另计传输、解包和重编译，用同一计算断言判定可用。 | 冷缓存、热缓存和共享缓存的对照见 [F5 验收](#f5-验收)。另有早期的 [StaticArrays 项目与步骤](profiles/precompile/README.md)和[五轮原始样本](profiles/precompile/samples.csv)。历史条件为 Linux x86-64、Julia 1.13.2、CPU 目标 generic、4 workers、相同源码缓存且 Pkg 离线。跨机器数据需另采。 |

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

保留已有历史，便于比较性能实验。`profile-2026-12-09` 标签标识引入缓存前的实现，`v0.1.0` 标识最初的原型快照。为原生版本打新标签前，先用[发布构建](zstd-smoke/README.md#check-the-native-release-build)通过第 2 节和第 4 节的首版验收用例。将行为变更和相应回归测试放在同一提交。提交性能样本时附上输入和测量条件。
