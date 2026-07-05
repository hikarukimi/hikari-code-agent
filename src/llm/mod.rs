use std::future::Future;

use crate::error::LlmError;
use crate::schema::{LlmResponse, Message};
use crate::tools::Tool;

pub mod anthropic;
pub mod openai;

pub use anthropic::AnthropicClient;
pub use openai::OpenAiClient;

/// Agent 依赖的 LLM 能力：给定消息历史与工具列表，生成一次回复。

pub trait LlmClient: Send + Sync {
    fn generate(
        &self,
        messages: &[Message],
        tools: &[&dyn Tool],
    ) -> impl Future<Output = Result<LlmResponse, LlmError>> + Send;
}
pub enum AnyClient {
    Anthropic(AnthropicClient),
    OpenAi(OpenAiClient),
}

impl AnyClient {
    /// 暴露底层 client 的端点（供启动横幅打印）。
    pub fn endpoint(&self) -> &str {
        match self {
            AnyClient::Anthropic(c) => c.endpoint(),
            AnyClient::OpenAi(c) => c.endpoint(),
        }
    }
}

impl LlmClient for AnyClient {
    async fn generate(
        &self,
        messages: &[Message],
        tools: &[&dyn Tool],
    ) -> Result<LlmResponse, LlmError> {
        match self {
            AnyClient::Anthropic(c) => c.generate(messages, tools).await,
            AnyClient::OpenAi(c) => c.generate(messages, tools).await,
        }
    }
}
