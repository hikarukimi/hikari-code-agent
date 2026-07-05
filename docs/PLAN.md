# Hikari Agent — Rust 重写规划

用 Rust 从零重写 [MiniMax-AI/Mini-Agent](https://github.com/MiniMax-AI/Mini-Agent)，目的是**借重写深入学习 Rust**，并在每个切片中发现原版的优化点。本文档是路线图 + 各模块详细实现 + 决策记录。术语见 [CONTEXT.md](../CONTEXT.md)，不可逆决策见 [docs/adr/](./adr/)。

***

## 0. 原版参照速览

Python 实现，约 9800 行核心代码，分层如下（依赖自下而上）：

| 层      | 原版文件                                                           | 职责                                                           |
| ------ | -------------------------------------------------------------- | ------------------------------------------------------------ |
| Schema | `schema/schema.py`                                             | `Message` / `ToolCall` / `LLMResponse` / `TokenUsage` 统一内部格式 |
| LLM    | `llm/{base,anthropic_client,openai_client,llm_wrapper}.py`     | 双协议适配 + base\_url 后缀逻辑                                       |
| Tools  | `tools/{base,file_tools,bash_tool,mcp_loader,skill_loader}.py` | 统一 `Tool` 接口、文件/bash/MCP/Skills                              |
| Agent  | `agent.py`                                                     | 主循环：token 估算 → 摘要 → LLM → 工具 → 取消 → 日志                       |
| 基础设施   | `config.py` / `retry.py` / `logger.py`                         | 配置优先级搜索、指数退避、运行日志                                            |
| 入口     | `cli.py` / `acp/__init__.py`                                   | 交互式 REPL + ACP/Zed 桥接                                        |

**4 个最值得学的原版决策点**（重写时逐一对照）：

1. Interleaved Thinking 跨轮保留——`thinking` 不回传则 M2.5 推理链断裂。
2. 上下文摘要——保留所有 user 消息，压缩每对 user 之间的执行过程。
3. Skills 渐进式披露——系统提示词只放元数据，按需加载全文。
4. 统一 Tool 抽象 + 双 schema 导出——一套工具适配两种协议。

***

## 1. 总体架构（Rust 版）

### 1.1 技术选型

| 关注点      | 原版 (Python)          | Rust 选型                                | 学习点                               |
| -------- | -------------------- | -------------------------------------- | --------------------------------- |
| 异步运行时    | asyncio              | **tokio**                              | async/await、`#[tokio::main]`、任务调度 |
| 数据建模     | pydantic             | **serde** + serde\_json                | derive 宏、tagged enum、部分解析         |
| HTTP     | anthropic/openai SDK | **reqwest**                            | 手写请求、SSE 留待后续                     |
| 错误处理     | try/except + 自定义异常   | **thiserror**（库层 enum）+ **anyhow**（顶层） | `Result<T,E>`、`?` 传播、错误分层         |
| trait 异步 | ABC 基类               | **async-trait** 宏                      | object-safe 的 `dyn Tool`          |
| 配置       | pyyaml               | **serde\_yaml**                        | 反序列化进 struct                      |
| CLI      | prompt-toolkit       | MVP 用 **std::io** 读 stdin              | 后续可换 rustyline                    |
| token 估算 | tiktoken             | MVP 用字符近似                              | 后续可接 tiktoken-rs                  |

错误处理采用 Rust 社区事实标准：**库/核心层（llm、tools、config）用** **`thiserror`** **定义强类型 enum 错误，顶层（cli、main）用** **`anyhow`** **做上下文包装**。`ToolError`、`LlmError`、`ConfigError` 各自独立，`?` 自动转换。

### 1.2 模块树（目标形态）

```
hikari-agent/
├── Cargo.toml
├── CONTEXT.md                  # 术语表
├── docs/
│   ├── PLAN.md                 # 本文件
│   └── adr/                    # 不可逆决策
└── src/
    ├── main.rs                 # 入口，#[tokio::main]
    ├── schema.rs               # Message/ToolCall/LlmResponse/TokenUsage
    ├── error.rs                # thiserror enum 错误类型
    ├── config.rs               # serde_yaml 配置加载
    ├── llm/
    │   ├── mod.rs              # LlmClient（MVP 仅 Anthropic）
    │   └── anthropic.rs        # reqwest + serde 协议转换
    ├── tools/
    │   ├── mod.rs              # trait Tool + 注册表
    │   ├── file.rs             # read/write/edit
    │   └── bash.rs             # 前台命令执行
    ├── agent.rs                # 主循环
    └── cli.rs                  # stdin 交互循环
```

### 1.3 数据流（一个 Step）

```
用户输入 ─► Agent.messages.push(user)
            │
            ▼
        ┌── 循环 step < max_steps ──────────────────┐
        │  messages ─► LlmClient.generate()          │
        │              │ (Message→Anthropic JSON)    │
        │              ▼                              │
        │          reqwest POST /anthropic            │
        │              │ (JSON→LlmResponse)           │
        │              ▼                              │
        │   有 tool_calls? ──否──► 返回 content（结束）│
        │       │是                                   │
        │       ▼                                     │
        │   for call: registry[name].execute(args)    │
        │       │                                     │
        │       ▼                                     │
        │   messages.push(assistant + tool结果)       │
        └─────────────────────────────────────────────┘
```

***

## 2. 切片路线图

自底向上，每片都是一个**可** **`cargo run`/`cargo test`** **验证**的里程碑。让编译器全程带路。

| 切片                 | 产出                                  | 可验证标志                                          | 主要 Rust 学习点                                                    |
| ------------------ | ----------------------------------- | ---------------------------------------------- | -------------------------------------------------------------- |
| **S0 骨架**          | Cargo 项目、模块树、`schema.rs`、`error.rs` | `cargo build` 通过；单测能构造并 serde 往返一个 `Message`   | 模块系统、serde derive、tagged enum、thiserror                        |
| **S1 LLM 客户端**     | `llm/anthropic.rs` 调通 MiniMax 端点    | 硬编码 prompt，`cargo run` 打印模型 content + thinking | reqwest、async、base\_url 逻辑、反序列化多态 content block                |
| **S2 Tool + 文件工具** | `trait Tool`、注册表、read/write/edit    | `cargo test` 覆盖三个工具的成功/失败路径                    | `#[async_trait]`、`Box<dyn Tool>`、`serde_json::from_value`、路径安全 |
| **S3 Agent 主循环**   | `agent.rs` 串起 S1+S2                 | 跑通"读某文件并总结"这类多 Step 任务                         | 所有权穿越循环、`&mut self`、tool-call 解析回填                             |
| **S4 bash + CLI**  | `bash.rs`（前台）、`cli.rs`（stdin 循环）    | MVP 完成：交互式让 agent 改文件/跑命令                      | `tokio::process`、stdin 读取、循环状态                                 |

**MVP = S0–S4**。范围边界见 ADR-0004。后续增强（不属于 MVP）：上下文摘要、后台 bash、MCP、Skills 渐进式披露、Esc 取消、ACP/Zed、tiktoken 精确计数、OpenAI 协议 + trait 抽象。

***

## 3. 各模块详细实现

### 3.1 `schema.rs`（S0）

对照原版 [schema.py](https://github.com/MiniMax-AI/Mini-Agent/blob/main/mini_agent/schema/schema.py)。核心是把 pydantic 模型翻成 serde struct/enum。

* `Role`：`enum { System, User, Assistant, Tool }`，`#[serde(rename_all = "lowercase")]`。

* `Message`：`role` + `content` + `Option<thinking>` + `Option<tool_calls>` + `Option<tool_call_id>` + `Option<name>`。

  * 决策点：原版 `content` 可以是 `str | list[dict]`。Rust 里用 `enum Content { Text(String), Blocks(Vec<ContentBlock>) }` + `#[serde(untagged)]`，比 Python 的 union 更显式。

* `ToolCall` / `FunctionCall`：与原版同构。

* `LlmResponse`：`content` + `Option<thinking>` + `Option<tool_calls>` + `finish_reason` + `Option<TokenUsage>`。

* **学习重点**：`#[serde(tag = "type")]` 建模 Anthropic 的 content block（`thinking` / `text` / `tool_use` / `tool_result`），这是 S1 协议转换的基础。

### 3.2 `error.rs`（S0）

```
LlmError    —— Http(reqwest::Error) / Decode(serde_json::Error) / Api{status,body} / RetryExhausted{attempts}
ToolError   —— NotFound(String) / Io(std::io::Error) / BadArgs(serde_json::Error) / Exec(String)
ConfigError —— Io / Parse / MissingApiKey
```

各用 `thiserror::Error` derive，`#[from]` 自动转换底层错误。顶层 main/cli 用 `anyhow::Result` 收口。对照原版 `RetryExhaustedError`（[retry.py](https://github.com/MiniMax-AI/Mini-Agent/blob/main/mini_agent/retry.py)）。

### 3.3 `llm/anthropic.rs`（S1）—— 见 ADR-0002

复刻原版三件事：

1. **base\_url 后缀**：域名含 `api.minimax.io`/`api.minimaxi.com` 时补 `/anthropic`，否则原样用（原版 [llm\_wrapper.py 第64-80行](https://github.com/MiniMax-AI/Mini-Agent/blob/main/mini_agent/llm/llm_wrapper.py)）。
2. **Message → Anthropic 请求体**：

   * system 消息抽成顶层 `system` 字段。

   * assistant 带 thinking/tool\_calls 时拆成 content\_blocks（thinking 块 + text 块 + tool\_use 块）。

   * tool 结果消息伪装成 `user` role 的 `tool_result` 块。

   * 对照原版 [anthropic\_client.py 第114-178行](https://github.com/MiniMax-AI/Mini-Agent/blob/main/mini_agent/llm/anthropic_client.py)。
3. **响应解析**：遍历 content blocks，分别累积 text / thinking / tool\_use；从 `usage` 提取 token（含 cache\_read/creation）。

* **决策点**：原版 `max_tokens=16384` 硬编码，重写时提到 config。

* **学习重点**：`reqwest::Client` 复用、`.json()` 序列化、`#[serde(tag="type")]` 反序列化 content block、`Result` + `?` 错误传播。

### 3.4 `tools/mod.rs` + 文件工具（S2）—— 见 ADR-0003

```rust
#[async_trait]
trait Tool: Send + Sync {
    fn name(&self) -> &str;
    fn description(&self) -> &str;
    fn parameters(&self) -> serde_json::Value;   // JSON Schema
    async fn execute(&self, args: serde_json::Value) -> Result<ToolResult, ToolError>;
    fn to_anthropic_schema(&self) -> serde_json::Value;  // {name,description,input_schema}
}
```

* 注册表：`HashMap<String, Box<dyn Tool>>`。

* 文件工具对照原版 [file\_tools.py](https://github.com/MiniMax-AI/Mini-Agent/blob/main/mini_agent/tools/file_tools.py)：

  * `read_file`：带行号输出、offset/limit。token 截断推迟到后续切片（连同 tiktoken 一起做），MVP 直接返回选中内容。

  * `write_file`：覆盖写、自动建父目录。

  * `edit_file`：精确字符串替换。MVP 忠实原版用全局替换（`old_str` 出现多次则全部替换）；唯一性约束作为后续优化点推迟。

* **决策点（安全）**：原版相对路径相对 workspace 解析。重写时**强制路径必须落在 workspace 内**（相对化校验，防 `../` 逃逸）——这是对原版的一个安全优化点，符合你的工程价值观。

* **学习重点**：`async_trait`、trait object、每个工具内部 `from_value::<ReadArgs>()` 解析。

### 3.5 `agent.rs`（S3）—— 见 ADR-0006

对照原版 [agent.py run() 第321-519行](https://github.com/MiniMax-AI/Mini-Agent/blob/main/mini_agent/agent.py)，但 MVP **剥离**摘要与取消逻辑（留待后续）。六条设计决策（grill 收敛）：

| # | 决策点                | 结论                                                                 | 相对原版              |
| - | ------------------ | ------------------------------------------------------------------ | ----------------- |
| 1 | 生命周期               | 持久多轮：`Agent { client, tools, messages, max_steps }`，`push_user` + `run(&mut self)`，messages 跨 Turn 累积 | 忠实                |
| 2 | 错误语义               | 三分：工具失败折进 messages 走 `Ok`；LLM 失败 `Err` 传播；max_steps 耗尽 `Err::MaxSteps` | **优化**（原版全塞字符串）   |
| 3 | system prompt 来源   | Agent 不持有 `workspace`，`new` 收成品 prompt，workspace 注入在 main 层        | 偏离（原版 Agent 内注入）  |
| 4 | 打印职责               | Agent 静默，`run()` 不 print，呈现归 CLI                                    | **优化**（原版 run 内大量 print） |
| 5 | 借用冲突               | 两阶段：先借 `tools` 收集 `Vec<(id,name,content)>`，再借 `messages` 统一回填       | 新增（Rust 特有）       |
| 6 | 未知工具               | 折成 `"Error: Unknown tool: X"` 进 messages 走 `Ok`，复用 `ToolError::NotFound` | 忠实                |

```
loop step in 0..max_steps:
    resp = client.generate(&messages, &tools.anthropic_schemas()).await?   // LLM 失败 → Err
    messages.push(assistant from resp)                                     // 含 content+thinking+tool_calls
    if resp.tool_calls.is_none(): return Ok(resp.content)                  // 模型收敛
    // 阶段1：借 tools，await 出 owned 结果（含未知工具折叠）
    results = for call in calls: (id, name, fold_err(registry.get(name)?.execute(args).await))
    // 阶段2：借 messages，统一回填
    for (id, name, content) in results: messages.push(tool_result)
return Err(AgentError::MaxSteps { max_steps })
```

* **决策点**：原版工具执行 catch 所有异常转成失败 `ToolResult`。Rust 里 `execute` 返回 `Result`，Agent 把 `Err`（含未知工具的 `NotFound`）同样折成 `"Error: ..."` 文案塞回 messages 让模型自我修正——保持原版的"错误也是上下文"哲学。

* **学习重点**：`&mut self.messages` 与 `&self.tools` 的**字段级借用错峰**（两阶段而非交错）、`match` 处理 Option/Result、ownership 穿越 await、`thiserror` 的 `#[from]` 错误升格。

### 3.6 `config.rs`（S4）—— 见 ADR-0007

对照原版 [config.py](https://github.com/MiniMax-AI/Mini-Agent/blob/main/mini_agent/config.py)。MVP 只需 `api_key` / `api_base` / `model` / `max_steps` / `workspace_dir`。

* **决策点**：原计划用 serde\_yaml，但该 crate 已停维护。MVP 改为 `Config::from_env()` **纯环境变量**来源（`MINIMAX_API_KEY`/`API_BASE`/`MODEL` + `HIKARI_MAX_STEPS`/`WORKSPACE`），零新依赖。YAML 文件配置 + 三级优先级搜索（dev → user → package）整体推迟到后续切片。

* workspace 绝对化拆成接收 `cwd: &Path` 的纯函数（相对→绝对），离线可测；`current_dir()` 这唯一 IO 留在 `from_env` 边界。满足 ADR-0005 对工具层"workspace 须为绝对路径"的前置条件。

* **学习重点**：`std::env::var` 的 `Result` 处理、`unwrap_or_else` 默认值、IO 边界收敛。

### 3.7 `bash.rs` + `cli.rs`（S4）—— 见 ADR-0008

* bash 前台：`tokio::process::Command`，带 timeout（`tokio::time::timeout`），cwd 设为 workspace。对照原版 [bash\_tool.py 前台分支](https://github.com/MiniMax-AI/Mini-Agent/blob/main/mini_agent/tools/bash_tool.py)。后台进程管理（`BackgroundShellManager`）是后续增强。

  * **决策点（退出码语义）**：进程成功启动并退出 → `Ok`，无论退出码，返回结构化文本（exit code + stdout + stderr）让模型自行解读。`Err` 只留给 spawn 失败（命令不存在）与超时；超时须 kill 子进程防僵尸。与 `edit_file` 找不到 `old_str` 走 `Err`、`read_file` 读到内容走 `Ok` 的边界一致。

* cli：MVP 用 `std::io::stdin().read_line()` 多轮读取 → `agent.run()` → 打印。

  * **决策点（工具可见性）**：Agent 保持静默（ADR-0006 决策 4），CLI 在 `run()` 返回后从 `agent.messages()` **回看本 Turn 新增消息**打印中间工具调用过程。零侵入 Agent、守住静默契约，代价是非实时（任务跑完才一次性显示）。实时推送（tokio channel）作为后续切片。

  * 原版的 slash 命令、Esc 取消、prompt-toolkit 历史都属后续。

***

## 4. 决策记录索引

| ADR                                                | 决策                             | 状态       |
| -------------------------------------------------- | ------------------------------ | -------- |
| [0001](./adr/0001-rust-implementation-language.md) | 用 Rust 重写                      | accepted |
| [0002](./adr/0002-handwritten-anthropic-client.md) | 手写 reqwest，MVP 仅 Anthropic     | accepted |
| [0003](./adr/0003-tool-abstraction-dyn-trait.md)   | Tool 用 `dyn Tool` + `Value` 参数 | accepted |
| [0004](./adr/0004-mvp-scope.md)                    | MVP = 最小闭环（S0–S4）              | accepted |
| [0005](./adr/0005-path-sandbox-lexical.md)         | 路径沙箱用词法归一化，软链防护推迟      | accepted |
| [0006](./adr/0006-agent-loop-error-semantics.md)   | Agent 主循环错误三分、Agent 静默、不持有 workspace | accepted |
| [0007](./adr/0007-config-env-over-yaml.md)         | 配置 MVP 用环境变量，YAML 文件配置推迟      | accepted |
| [0008](./adr/0008-bash-exit-code-semantics.md)     | bash 非零退出走 Ok，仅 spawn 失败/超时走 Err | accepted |
| [0009](./adr/0009-llm-client-protocol-abstraction.md) | 中立 ToolSchema + AnyClient enum 分发 + env 选协议 | accepted |

***

## 5. 后续增强清单（MVP 之后，逐片演进）

每项都是一个独立切片，且都是潜在的"对原版的优化点"考察对象：

1. **上下文摘要**：对照原版策略，可探索更优的摘要触发与保留策略。
2. **后台 bash + 监控**：`BackgroundShellManager` 在 Rust 里用 `tokio::task` + channel 实现，对比 Python 的 asyncio 版本。
3. **MCP 客户端**：三种传输（stdio/sse/streamable\_http），Rust 无成熟 SDK，是大块学习。
4. **Skills 渐进式披露**：SKILL.md 解析 + 元数据注入系统提示词。
5. **取消机制**：tokio 的 `CancellationToken` 对照原版的 `asyncio.Event` + 线程监听 Esc。
6. **OpenAI 协议 + 协议抽象**（进行中，见 ADR-0009）：第二协议倒逼把协议知识从 Tool/Agent 收进 client 层——中立 `ToolSchema` + `AnyClient` enum 分发 + `HIKARI_PROTOCOL` env 选协议。
7. **tiktoken 精确计数**：接 tiktoken-rs。
8. **ACP/Zed 桥接**。

