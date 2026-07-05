# Tool 抽象用 `dyn Tool` + `serde_json::Value` 参数

原版 `Tool` 基类用 Python 动态 `**kwargs` 接收任意参数，Agent 循环直接 `tool.execute(**arguments)` 解包 LLM 返回的 JSON。Rust 无 `**kwargs` 也无运行时反射，需让一组**异构**工具装进同一个 `HashMap<String, Box<dyn Tool>>` 统一调度。

我们决定：trait 方法签名为 `async fn execute(&self, args: serde_json::Value) -> Result<String, ToolError>`，工具内部自行 `serde_json::from_value` 解析为强类型参数结构，成功返回输出文本，失败返回 `ToolError`。每个工具另提供 `name() / description() / parameters() -> Value`；协议 schema 由 trait 默认方法 `to_anthropic_schema()` 从这三者派生（对照原版基类的 `to_schema`），工具无需各自重写。

> **2026-07 修订（见 [ADR-0009](./0009-llm-client-protocol-abstraction.md)）**：引入 OpenAI 第二协议后，`to_anthropic_schema()` 被移除。Tool trait 只保留 `name() / description() / parameters()` 三个中立 getter，**不提供任何 schema 打包方法**——`LlmClient::generate` 直接收 `&[&dyn Tool]`，由各 client 自己遍历工具元信息格式化成自己的 wire 格式。原设计把 Anthropic 的字段名 `input_schema` 焊进了 Tool 层（单协议时期合理简化），第二协议出现即成协议泄漏；我们也否决了再额外引入一个 `ToolSchema` 中间类型的方案——多一层抽象不如让 client 直接用已有的 getter，Less is More。本 ADR 其余决策（`dyn Tool` + `Value` 参数 + `execute` 返回 `Result<String>`）不变。

## Consequences

- `async fn` 在 trait 中要 object-safe，MVP 用 `#[async_trait]` 宏（返回 `Pin<Box<dyn Future>>`）。这是 Rust 当前限制，需在文档说明。
- 参数校验从"编译期"延后到工具内部"运行期 `from_value`"——与原版行为一致（LLM 给的 JSON 本就运行期才知），且失败走 `Err(ToolError)`，由 Agent 边界折成 `"Error: ..."` 文本回填给模型自我修正。
- 放弃关联类型 `type Args` 方案：它与 `dyn` 不兼容，需额外 erased 包装层，MVP 不值得。
- 放弃宏自动生成 schema（schemars/derive）：是进阶话题，会打乱 MVP 学习节奏，留作后续优化点。

## Considered Options

- **关联类型 Args**：编译期强约束更优雅，但 `dyn Tool` 无法持有带关联类型的 trait，破坏统一调度。
- **宏驱动生成 Schema**：最接近工业级，但提前引入宏元编程，超出 MVP 学习目标。
