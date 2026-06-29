//! LLM 客户端层。
//!
//! [`LlmClient`] trait 抽出 Agent 唯一依赖的 `generate` 能力。Agent 以泛型
//! `Agent<C: LlmClient>` 静态分发持有它

use std::future::Future;

use crate::error::LlmError;
use crate::schema::{LlmResponse, Message};

pub mod anthropic;

pub use anthropic::AnthropicClient;

/// Agent 依赖的 LLM 能力：给定消息历史与工具 schema，生成一次回复。
///
/// 返回 future 显式约束 `+ Send`，以便 Agent 的 `run` 在多线程 tokio 运行时下 await。
pub trait LlmClient: Send + Sync {
    fn generate(
        &self,
        messages: &[Message],
        tools: &[serde_json::Value],
    ) -> impl Future<Output = Result<LlmResponse, LlmError>> + Send;
}
