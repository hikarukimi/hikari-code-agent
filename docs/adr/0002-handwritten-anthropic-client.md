# 手写 reqwest 客户端，MVP 仅支持 Anthropic 兼容协议

原版用官方 `anthropic` / `openai` 两个 Python SDK，并通过 `LLMClientBase` 抽象基类 + wrapper 支持双协议。Rust 无同等成熟的官方 SDK，我们决定 **手写 `reqwest` + `serde` 客户端**，且 **MVP 阶段只实现 Anthropic 兼容端点**（MiniMax 默认 provider，也是 M2.5 interleaved thinking 的主路径）。OpenAI 协议与 trait 抽象推迟到第二个真实实现出现时再引入，避免过早抽象。

## Consequences

- 必须手写原版被 SDK 隐藏的细节：content-block 多态（用 serde `#[serde(tag = "type")]` tagged enum 建模 thinking/text/tool_use/tool_result 块）、HTTP 重试、错误解析。这正是 Rust 学习的核心收益。
- base_url 后缀逻辑（MiniMax 域名自动补 `/anthropic`）需保留。
- `reasoning`/thinking 字段必须能在多轮间回传，否则 M2.5 推理链断裂。
- 加 OpenAI 时才提炼 trait，届时有两个实现可校验抽象是否合理。

## Considered Options

- 第三方 anthropic crate：可能不支持 MiniMax 自定义 `base_url` 与 `reasoning_details`，且学不到底层 HTTP/序列化。
- 一开始就手写双协议 + trait：MVP 负担过重、过早抽象。
