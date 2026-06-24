//! LLM 客户端层。
//!
//! MVP 仅实现 Anthropic 兼容协议。OpenAI 协议与 `trait LlmProvider`
//! 抽象留待第二个实现出现时再提炼，避免过早抽象。

pub mod anthropic;

pub use anthropic::AnthropicClient;
