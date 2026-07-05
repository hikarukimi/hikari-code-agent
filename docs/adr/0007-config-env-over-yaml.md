# 配置加载 MVP 用环境变量，YAML 文件配置推迟

PLAN 第 3.6 节原定用 `serde_yaml` 反序列化配置文件，复刻原版 [config.py](https://github.com/MiniMax-AI/Mini-Agent/blob/main/mini_agent/config.py) 的三级优先级搜索（dev → user → package）。但 `serde_yaml` 已于 2024 年被作者 dtolnay 正式 archive 并标记 unmaintained，把停维护的依赖钉进 MVP 不可取。同时 [main.rs](../../src/main.rs) 已经在读 `MINIMAX_API_KEY` / `MINIMAX_API_BASE` / `MINIMAX_MODEL` 三个环境变量，env 来源对 MVP 已经够用。

## 决策

**MVP 配置只走环境变量，不引入任何配置文件依赖**。`config.rs` 收一个 `Config` struct + `Config::from_env()`：

- `MINIMAX_API_KEY`（必填，缺失 → `ConfigError::MissingApiKey`）
- `MINIMAX_API_BASE`（默认 `https://api.minimax.io`）
- `MINIMAX_MODEL`（默认 `MiniMax-M2.5`）
- `HIKARI_MAX_STEPS`（默认 20；解析失败静默回退默认值，不报错）
- `HIKARI_WORKSPACE`（默认当前工作目录）

**workspace 绝对化拆成纯函数**：相对路径 join 到 `current_dir`，绝对路径原样取用，再交给工具层的词法归一化。绝对化逻辑（相对→绝对）做成接收 `cwd: &Path` 入参的纯函数，离线可测；只有 `current_dir()` 这一处 IO 留在 `from_env` 边界。这与项目"逻辑/IO 分离"原则一致，也满足 [ADR-0005](./0005-path-sandbox-lexical.md) 对工具层"workspace 须为绝对路径"的前置条件。

**`ConfigError` 现有变体正好够用**：`Io`（`current_dir` 失败）+ `MissingApiKey`（env 缺 key），无需改 [error.rs](../../src/error.rs)。

YAML/文件配置 + 三级优先级搜索作为后续独立切片推迟。

## Consequences

- 零新依赖，main 从手搓 env 读取收敛为一次 `Config::from_env()`，配置来源单一可控。
- `from_env` 本身依赖进程环境，难以纯单测；但 workspace 绝对化的纯函数部分可全覆盖离线测试，IO 边界被压到最小。
- 失去配置文件的可读性与版本化——MVP 阶段用户改配置靠 `export`，文件配置到来时 `from_env` 退化为优先级链中的一环，不影响已有调用方。
- `max_steps` 解析失败静默回退默认值（而非报错）：宁可用安全默认跑起来，也不因一个拼错的环境变量阻断启动。

## Considered Options

- **`serde_yaml_ng`（社区 fork）**：API 兼容、忠实原版文件配置，但仍引入一个 fork 依赖，且 MVP 阶段配置项寥寥，文件配置的收益（可读、可版本化）尚不值当。
- **`toml`**：Rust 生态一等公民、维护活跃，但偏离原版的 YAML 选型，且 MVP 没有嵌套配置需求，换格式纯属为未来埋设。
- **完全忠实原版（serde_yaml + 三级搜索）**：复刻度最高，但把 unmaintained 依赖与一套尚用不上的搜索逻辑提前压进 MVP，违背"最小闭环"与"减法优化"。
