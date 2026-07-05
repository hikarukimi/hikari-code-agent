//! 1. base_url 后缀解析（MiniMax 域名自动补 `/anthropic`）；
//! 2. 内部 [`Message`] → Anthropic 请求体的转换；
//! 3. 响应 content block 的解析。
//!
//! 三件事都拆成纯函数（[`resolve_base_url`] / [`convert_messages`] / [`parse_response`]），
//! 网络 IO 单独留在 [`AnthropicClient::generate`]

use serde::{Deserialize, Serialize};

use crate::error::LlmError;
use crate::schema::{
    Content, ContentBlock, FunctionCall, LlmResponse, Message, Role, TokenUsage, ToolCall,
};
use crate::tools::Tool;

/// 需要自动补后缀的 MiniMax 域名。
const MINIMAX_DOMAINS: [&str; 2] = ["api.minimax.io", "api.minimaxi.com"];

/// Anthropic 协议版本头。原版由官方 SDK 隐式设置，手写时必须显式带上。
const ANTHROPIC_VERSION: &str = "2023-06-01";

/// 原版硬编码的 `max_tokens`。
const DEFAULT_MAX_TOKENS: u32 = 16384;

/// 解析最终 base_url。
///
/// 若域名属于 MiniMax，则剥掉已有的 `/anthropic`、`/v1` 后再补 `/anthropic`；
/// 第三方域名原样返回。
pub fn resolve_base_url(api_base: &str) -> String {
    let trimmed = api_base.trim_end_matches('/');
    let is_minimax = MINIMAX_DOMAINS.iter().any(|d| trimmed.contains(d));
    if is_minimax {
        let stripped = trimmed.replace("/anthropic", "").replace("/v1", "");
        format!("{stripped}/anthropic")
    } else {
        trimmed.to_string()
    }
}

/// 把工具列表格式化成 Anthropic 的工具 wire 格式。
///
/// Anthropic 把参数 schema 放在 `input_schema` 字段。协议知识锁在此处
fn format_tools(tools: &[&dyn Tool]) -> Vec<serde_json::Value> {
    tools
        .iter()
        .map(|t| {
            serde_json::json!({
                "name": t.name(),
                "description": t.description(),
                "input_schema": t.parameters(),
            })
        })
        .collect()
}

/// 发往 Anthropic API 的一条消息（仅 user / assistant 两种 role）。
#[derive(Debug, Clone, Serialize)]
struct ApiMessage {
    role: String,
    content: Content,
}

/// Anthropic `messages` 请求体。
#[derive(Debug, Serialize)]
struct AnthropicRequest {
    model: String,
    max_tokens: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    system: Option<String>,
    messages: Vec<ApiMessage>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<serde_json::Value>,
}

/// Anthropic 响应体
#[derive(Debug, Deserialize)]
struct AnthropicResponse {
    content: Vec<ContentBlock>,
    #[serde(default)]
    stop_reason: Option<String>,
    #[serde(default)]
    usage: Option<AnthropicUsage>,
}

/// Anthropic 的 token 用量。原版会把 cache 命中/创建也并入 prompt 计数。
#[derive(Debug, Deserialize)]
struct AnthropicUsage {
    #[serde(default)]
    input_tokens: u32,
    #[serde(default)]
    output_tokens: u32,
    #[serde(default)]
    cache_read_input_tokens: u32,
    #[serde(default)]
    cache_creation_input_tokens: u32,
}

/// 把一段 [`Content`] 摊平成纯文本（用于 system 与 tool_result）。
fn content_to_string(content: &Content) -> String {
    match content {
        Content::Text(t) => t.clone(),
        Content::Blocks(blocks) => blocks
            .iter()
            .filter_map(|b| match b {
                ContentBlock::Text { text } => Some(text.clone()),
                ContentBlock::ToolResult { content, .. } => Some(content.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

/// 内部消息历史 → (system 文本, Anthropic 消息列表)。
///
/// 规则对照原版 ：
/// - system 抽成顶层 `system` 字段；
/// - assistant 带 thinking/tool_calls 时拆成 content blocks；
/// - tool 结果伪装成 `user` role 的 `tool_result` 块。
///
/// 返回私有的 [`ApiMessage`]，避免回环序列化的浪费；测试在同模块内可直接访问。
fn convert_messages(messages: &[Message]) -> (Option<String>, Vec<ApiMessage>) {
    let mut system: Option<String> = None;
    let mut out: Vec<ApiMessage> = Vec::new();

    for msg in messages {
        match msg.role {
            Role::System => system = Some(content_to_string(&msg.content)),
            Role::User => out.push(ApiMessage {
                role: "user".into(),
                content: msg.content.clone(),
            }),
            Role::Assistant => {
                if msg.thinking.is_some() || msg.tool_calls.is_some() {
                    let mut blocks: Vec<ContentBlock> = Vec::new();
                    if let Some(t) = &msg.thinking {
                        blocks.push(ContentBlock::Thinking {
                            thinking: t.clone(),
                        });
                    }
                    if let Content::Text(t) = &msg.content
                        && !t.is_empty()
                    {
                        blocks.push(ContentBlock::Text { text: t.clone() });
                    }
                    if let Some(calls) = &msg.tool_calls {
                        for c in calls {
                            blocks.push(ContentBlock::ToolUse {
                                id: c.id.clone(),
                                name: c.function.name.clone(),
                                input: c.function.arguments.clone(),
                            });
                        }
                    }
                    out.push(ApiMessage {
                        role: "assistant".into(),
                        content: Content::Blocks(blocks),
                    });
                } else {
                    out.push(ApiMessage {
                        role: "assistant".into(),
                        content: msg.content.clone(),
                    });
                }
            }
            Role::Tool => {
                let block = ContentBlock::ToolResult {
                    tool_use_id: msg.tool_call_id.clone().unwrap_or_default(),
                    content: content_to_string(&msg.content),
                };
                out.push(ApiMessage {
                    role: "user".into(),
                    content: Content::Blocks(vec![block]),
                });
            }
        }
    }

    (system, out)
}

/// 解析 Anthropic 响应文本 → 统一的 [`LlmResponse`]。
///
/// 遍历 content blocks，分别累积 text / thinking / tool_use；
/// token 用量把 cache 命中与创建并入 prompt 计数
pub fn parse_response(body: &str) -> Result<LlmResponse, LlmError> {
    let resp: AnthropicResponse = serde_json::from_str(body)?;

    let mut content = String::new();
    let mut thinking = String::new();
    let mut tool_calls: Vec<ToolCall> = Vec::new();

    for block in resp.content {
        match block {
            ContentBlock::Text { text } => content.push_str(&text),
            ContentBlock::Thinking { thinking: t } => thinking.push_str(&t),
            ContentBlock::ToolUse { id, name, input } => tool_calls.push(ToolCall {
                id,
                call_type: "function".into(),
                function: FunctionCall {
                    name,
                    arguments: input,
                },
            }),
            // 响应里不应出现 tool_result；忽略以保持健壮。
            ContentBlock::ToolResult { .. } => {}
        }
    }

    let usage = resp.usage.map(|u| {
        let prompt = u.input_tokens + u.cache_read_input_tokens + u.cache_creation_input_tokens;
        TokenUsage {
            prompt_tokens: prompt,
            completion_tokens: u.output_tokens,
            total_tokens: prompt + u.output_tokens,
        }
    });

    Ok(LlmResponse {
        content,
        thinking: (!thinking.is_empty()).then_some(thinking),
        tool_calls: (!tool_calls.is_empty()).then_some(tool_calls),
        finish_reason: resp.stop_reason.unwrap_or_else(|| "stop".into()),
        usage,
    })
}

/// Anthropic 兼容协议客户端。复用同一个 [`reqwest::Client`] 以共享连接池。
pub struct AnthropicClient {
    http: reqwest::Client,
    api_key: String,
    /// 完整端点 URL，含 `/v1/messages`。
    endpoint: String,
    model: String,
    max_tokens: u32,
}

impl AnthropicClient {
    /// 用 api_key / api_base / model 构造客户端。
    pub fn new(api_key: impl Into<String>, api_base: &str, model: impl Into<String>) -> Self {
        let base = resolve_base_url(api_base);
        AnthropicClient {
            http: reqwest::Client::new(),
            api_key: api_key.into(),
            endpoint: format!("{base}/v1/messages"),
            model: model.into(),
            max_tokens: DEFAULT_MAX_TOKENS,
        }
    }

    /// 暴露解析后的端点（便于冒烟测试时打印确认）。
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }
}

impl crate::llm::LlmClient for AnthropicClient {
    /// 调用模型生成一次回复。
    ///
    async fn generate(
        &self,
        messages: &[Message],
        tools: &[&dyn Tool],
    ) -> Result<LlmResponse, LlmError> {
        let (system, api_messages) = convert_messages(messages);
        let body = AnthropicRequest {
            model: self.model.clone(),
            max_tokens: self.max_tokens,
            system,
            messages: api_messages,
            tools: format_tools(tools),
        };

        let resp = self
            .http
            .post(&self.endpoint)
            .header("Authorization", format!("Bearer {}", self.api_key))
            .header("anthropic-version", ANTHROPIC_VERSION)
            .json(&body)
            .send()
            .await?;

        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(LlmError::Api {
                status: status.as_u16(),
                body,
            });
        }

        // 先取文本再 serde 解析：网络失败走 Http 变体，JSON 不合法走 Decode 变体，
        // 两个错误语义都清晰，且失败时能拿到原始 body 调试。
        let text = resp.text().await?;
        parse_response(&text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ToolError;
    use crate::schema::Content;

    struct DummyTool;
    #[async_trait::async_trait]
    impl crate::tools::Tool for DummyTool {
        fn name(&self) -> &str { "read_file" }
        fn description(&self) -> &str { "读文件" }
        fn parameters(&self) -> serde_json::Value {
            serde_json::json!({ "type": "object" })
        }
        async fn execute(&self, _: serde_json::Value) -> Result<String, ToolError> {
            Ok(String::new())
        }
    }

    /// format_tools 应从 &dyn Tool 产出 Anthropic 的 input_schema 形态。
    #[test]
    fn format_tools_uses_input_schema_field() {
        let dummy = DummyTool;
        let tools: Vec<&dyn crate::tools::Tool> = vec![&dummy];
        let out = format_tools(&tools);
        assert_eq!(out[0]["name"], "read_file");
        assert_eq!(out[0]["description"], "读文件");
        assert_eq!(out[0]["input_schema"]["type"], "object");
        assert!(out[0].get("function").is_none());
    }

    #[test]
    fn base_url_minimax_global_gets_anthropic_suffix() {
        assert_eq!(
            resolve_base_url("https://api.minimax.io"),
            "https://api.minimax.io/anthropic"
        );
    }

    #[test]
    fn base_url_minimax_china_with_trailing_slash() {
        assert_eq!(
            resolve_base_url("https://api.minimaxi.com/"),
            "https://api.minimaxi.com/anthropic"
        );
    }

    #[test]
    fn base_url_strips_existing_suffix_before_reappending() {
        assert_eq!(
            resolve_base_url("https://api.minimax.io/v1"),
            "https://api.minimax.io/anthropic"
        );
        assert_eq!(
            resolve_base_url("https://api.minimax.io/anthropic"),
            "https://api.minimax.io/anthropic"
        );
    }

    #[test]
    fn base_url_third_party_used_as_is() {
        assert_eq!(
            resolve_base_url("https://api.siliconflow.cn/v1"),
            "https://api.siliconflow.cn/v1"
        );
    }

    #[test]
    fn convert_extracts_system_and_keeps_plain_user() {
        let msgs = vec![
            Message::new(Role::System, "你是助手"),
            Message::new(Role::User, "你好"),
        ];
        let (system, api) = convert_messages(&msgs);
        assert_eq!(system.as_deref(), Some("你是助手"));
        assert_eq!(api.len(), 1);
        let m = serde_json::to_value(&api[0]).unwrap();
        assert_eq!(m["role"], "user");
        assert_eq!(m["content"], "你好");
    }

    #[test]
    fn convert_assistant_with_thinking_and_tool_calls_to_blocks() {
        let msg = Message {
            role: Role::Assistant,
            content: Content::text("好的"),
            thinking: Some("先想想".into()),
            tool_calls: Some(vec![ToolCall {
                id: "c1".into(),
                call_type: "function".into(),
                function: FunctionCall {
                    name: "bash".into(),
                    arguments: serde_json::json!({"command": "ls"}),
                },
            }]),
            tool_call_id: None,
            name: None,
        };
        let (_system, api) = convert_messages(&[msg]);
        let m = serde_json::to_value(&api[0]).unwrap();
        let blocks = m["content"].as_array().unwrap();
        // thinking, text, tool_use 三块按序出现
        assert_eq!(blocks[0]["type"], "thinking");
        assert_eq!(blocks[1]["type"], "text");
        assert_eq!(blocks[2]["type"], "tool_use");
        assert_eq!(blocks[2]["name"], "bash");
    }

    #[test]
    fn convert_tool_result_becomes_user_role_block() {
        let msg = Message::tool_result("c1", "bash", "file1\nfile2");
        let (_system, api) = convert_messages(&[msg]);
        let m = serde_json::to_value(&api[0]).unwrap();
        assert_eq!(m["role"], "user");
        let blocks = m["content"].as_array().unwrap();
        assert_eq!(blocks[0]["type"], "tool_result");
        assert_eq!(blocks[0]["tool_use_id"], "c1");
        assert_eq!(blocks[0]["content"], "file1\nfile2");
    }

    #[test]
    fn parse_response_with_thinking_text_and_usage() {
        let raw = r#"{
            "content": [
                {"type": "thinking", "thinking": "让我想想"},
                {"type": "text", "text": "答复内容"}
            ],
            "stop_reason": "end_turn",
            "usage": {"input_tokens": 100, "output_tokens": 20, "cache_read_input_tokens": 30}
        }"#;
        let resp = parse_response(raw).unwrap();
        assert_eq!(resp.content, "答复内容");
        assert_eq!(resp.thinking.as_deref(), Some("让我想想"));
        assert!(resp.tool_calls.is_none());
        assert_eq!(resp.finish_reason, "end_turn");
        let usage = resp.usage.unwrap();
        // prompt = 100 + 30(cache_read) + 0(cache_creation) = 130
        assert_eq!(usage.prompt_tokens, 130);
        assert_eq!(usage.completion_tokens, 20);
        assert_eq!(usage.total_tokens, 150);
    }

    #[test]
    fn parse_response_with_tool_use() {
        let raw = r#"{
            "content": [
                {"type": "tool_use", "id": "tu_1", "name": "read_file", "input": {"path": "a.txt"}}
            ],
            "stop_reason": "tool_use"
        }"#;
        let resp = parse_response(raw).unwrap();
        assert_eq!(resp.content, "");
        let calls = resp.tool_calls.unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].function.name, "read_file");
        assert_eq!(calls[0].function.arguments["path"], "a.txt");
    }

    #[test]
    fn parse_response_rejects_invalid_json() {
        let err = parse_response("{not json").unwrap_err();
        assert!(matches!(err, LlmError::Decode(_)));
    }
}
