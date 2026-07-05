# LLM client 协议抽象：client 直接消费 `&dyn Tool` + AnyClient enum 分发 + env 选协议

MVP 只有 Anthropic 一种协议，"世界上只有一种协议"的假设渗进了三层：Tool trait 直接产出 Anthropic 格式 schema（`to_anthropic_schema`）、Agent 硬编码调 `anthropic_schemas()`、config/main 无"协议"维度。引入 OpenAI 兼容协议时，真正的工作量不在"写第二个 client"，而在把这个假设从不该承载它的层里清出去。本 ADR 记录三个连锁决策。

## 决策

**D1 —— 工具元信息直接交给 client，无中间类型**。Tool trait 只保留 `name() / description() / parameters()` 三个中立 getter，**不**再提供任何 schema 打包方法（原 `to_anthropic_schema()` 移除）。`LlmClient::generate` 的 `tools` 参数从 `&[serde_json::Value]`（已定型成 Anthropic 格式）改为 `&[&dyn Tool]`，**每个 client 内部**直接调用 `t.name() / t.description() / t.parameters()` 格式化成自己的 wire 格式：Anthropic → `{name, description, input_schema}`；OpenAI → `{type:"function", function:{name, description, parameters}}`。ToolRegistry 提供 `iter() -> impl Iterator<Item=&dyn Tool>`，Agent 在循环外一次性 `collect` 成 `Vec<&dyn Tool>` 供多步复用。Tool 层零协议感知、Agent 不认识任何协议字段名。修订 [ADR-0003](./0003-tool-abstraction-dyn-trait.md)。

> 曾考虑再引入一个协议中立的 `ToolSchema { name, description, parameters }` 类型做中间层——但它只是对三个已有 getter 的薄包装，多一层类型不如少一层抽象，Less is More。

**D2 —— 用 `AnyClient` enum 做运行时分发，不用 `dyn`**。[LlmClient](../../src/llm/mod.rs) trait 的 `generate` 返回 `impl Future`（RPIT），不是 object-safe 的，`Box<dyn LlmClient>` 无法编译。协议是个位数**闭集**，用 enum 分发：

```rust
pub enum AnyClient { Anthropic(AnthropicClient), OpenAi(OpenAiClient) }
impl LlmClient for AnyClient {
    async fn generate(&self, m: &[Message], t: &[&dyn Tool]) -> Result<LlmResponse, LlmError> {
        match self {
            AnyClient::Anthropic(c) => c.generate(m, t).await,
            AnyClient::OpenAi(c)    => c.generate(m, t).await,
        }
    }
}
```

关键技巧：`async fn generate` 本身就是一层 async block，把"选哪个 client"的分支从**类型层**（两个不同 Future 无法统一）下沉到 **值层**（await 后都是同一个 `Result`）。若直接把 match 的两个分支作为返回值（非 async fn），会因两个 Future 类型不一致编译失败。保留静态分发、不引 async-trait、不加堆分配；Agent 仍是泛型 `Agent<C: LlmClient>`，main 里得到 `Agent<AnyClient>`，Agent 源码一字不改。

**D3 —— 协议来源走 env**。config 加 `enum Protocol { Anthropic, OpenAi }`，`from_env` 读 `HIKARI_PROTOCOL`（默认 `anthropic`，保持现有行为；解析失败静默回退默认，延续 [ADR-0007](./0007-config-env-over-yaml.md) 风格）。main 按 `config.protocol` 构造对应的 `AnyClient` 变体。base_url 后缀与端点构造（`/v1/messages` vs `/v1/chat/completions`）各归各自 client。

## Consequences

- 协议知识全部收敛进 client 层：Tool 只描述参数、Agent 只驱动循环、config 只选协议，职责清晰。
- OpenAI client 的真实复杂度在消息/响应转换而非 schema：`function.arguments` 是**字符串化 JSON**（解析时 `from_str`、发送时 `to_string`），system 进 `messages`、tool 结果为独立 `role:tool` + `tool_call_id`、响应走 `choices[0].message`。照 [anthropic.rs](../../src/llm/anthropic.rs) 的三段纯函数范式（`convert_messages`/`parse_response`/端点）离线高覆盖测试。
- reasoning/thinking 字段名在 OpenAI 兼容生态不统一（`reasoning_content` / `reasoning_details` 因厂商而异），MVP 阶段先兼容常见形态（支持 `reasoning_content` 及 `#[serde(alias = "reasoning")]`），接具体端点时再定，不拍死。
- enum 每加一个协议要改 `AnyClient` 与 `Protocol`，但编译器用 match 穷举强制补全；相比插件式开集，闭集穷举反而是安全网。
- `AnyClient` 内存大小按较大变体算，但两个 client 都是小结构（几个 `String` + 内部 `Arc` 的 `reqwest::Client`），可忽略。

## Considered Options

- **D1 保留 `to_anthropic_schema()` 并加 `to_openai_schema()`**：改动最小，但 Tool 要懂两种协议、Agent 仍需知道"当前是哪个协议"来选调哪个——协议泄漏未除。
- **D1 引入中立 `ToolSchema` 中间类型**：类型表达更显式，但只是对三个 getter 的薄包装，纯增加一层抽象。
- **D2 改 async-trait + `Box<dyn LlmClient>`**：开集、加协议不动核心，但要改动现在干净的 RPIT trait、每次调用一次堆分配、偏离"能静态不动态"取向。协议是闭集，收益不抵成本。
- **D3 从 base_url 猜协议**：省一个 env 变量，但"URL 长相 → 协议"是脆弱的隐式耦合，显式 `HIKARI_PROTOCOL` 更可控。
