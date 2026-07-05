//! OpenAI 兼容协议客户端。

use serde::{Deserialize, Serialize};

use crate::error::LlmError;
use crate::schema::{
    FunctionCall, LlmResponse, Message, Role, TokenUsage, ToolCall,
};
use crate::tools::Tool;

const DEFAULT_MAX_TOKENS: u32 = 16384;

/// 构造聊天补全端点。第三方 base_url 原样使用，仅补 `/v1/chat/completions`。
pub fn resolve_endpoint(api_base: &str) -> String {
    let trimmed = api_base.trim_end_matches('/');
    // 若调用方已给到 completions 路径则不重复拼接。
    if trimmed.ends_with("/chat/completions") {
        trimmed.to_string()
    } else {
        format!("{trimmed}/v1/chat/completions")
    }
}

/// 把工具列表格式化成 OpenAI 的工具 wire 格式。
fn format_tools(tools: &[&dyn Tool]) -> Vec<serde_json::Value> {
    tools
        .iter()
        .map(|t| {
            serde_json::json!({
                "type": "function",
                "function": {
                    "name": t.name(),
                    "description": t.description(),
                    "parameters": t.parameters(),
                }
            })
        })
        .collect()
}

/// OpenAI 请求体里的一条 tool_call。
#[derive(Debug, Clone, Serialize)]
struct ApiToolCall {
    id: String,
    #[serde(rename = "type")]
    call_type: String,
    function: ApiFunction,
}

/// tool_call 的函数部分。`arguments` 是字符串化 JSON。
#[derive(Debug, Clone, Serialize)]
struct ApiFunction {
    name: String,
    arguments: String,
}

/// 发往 OpenAI API 的一条消息。可选字段缺省时不出现。
#[derive(Debug, Clone, Serialize)]
struct ApiMessage {
    role: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_calls: Option<Vec<ApiToolCall>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_call_id: Option<String>,
}

/// OpenAI `chat/completions` 请求体。
#[derive(Debug, Serialize)]
struct OpenAiRequest {
    model: String,
    max_tokens: u32,
    messages: Vec<ApiMessage>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<serde_json::Value>,
}

/// 把内部消息历史转换成 OpenAI 消息列表。
///
/// system 直接作为一条 `role:"system"`；assistant 的 tool_calls 转成
/// OpenAI 结构（arguments 序列化成字符串）；tool 结果为独立 `role:"tool"`。
fn convert_messages(messages: &[Message]) -> Vec<ApiMessage> {
    messages
        .iter()
        .map(|msg| match msg.role {
            Role::System => ApiMessage {
                role: "system".into(),
                content: Some(content_to_string(msg)),
                tool_calls: None,
                tool_call_id: None,
            },
            Role::User => ApiMessage {
                role: "user".into(),
                content: Some(content_to_string(msg)),
                tool_calls: None,
                tool_call_id: None,
            },
            Role::Assistant => {
                let tool_calls = msg.tool_calls.as_ref().map(|calls| {
                    calls
                        .iter()
                        .map(|c| ApiToolCall {
                            id: c.id.clone(),
                            call_type: "function".into(),
                            function: ApiFunction {
                                name: c.function.name.clone(),
                                // 内部 arguments 是 Value，OpenAI 要字符串化 JSON。
                                arguments: c.function.arguments.to_string(),
                            },
                        })
                        .collect()
                });
                let text = content_to_string(msg);
                ApiMessage {
                    role: "assistant".into(),
                    // 有 tool_calls 时 content 可为空。
                    content: (!text.is_empty()).then_some(text),
                    tool_calls,
                    tool_call_id: None,
                }
            }
            Role::Tool => ApiMessage {
                role: "tool".into(),
                content: Some(content_to_string(msg)),
                tool_calls: None,
                tool_call_id: msg.tool_call_id.clone(),
            },
        })
        .collect()
}

/// 取一条消息的纯文本正文（OpenAI 的 content 是扁平字符串）。
fn content_to_string(msg: &Message) -> String {
    use crate::schema::Content;
    match &msg.content {
        Content::Text(t) => t.clone(),
        Content::Blocks(_) => String::new(),
    }
}

/// OpenAI 响应体。
#[derive(Debug, Deserialize)]
struct OpenAiResponse {
    choices: Vec<Choice>,
    #[serde(default)]
    usage: Option<OpenAiUsage>,
}

#[derive(Debug, Deserialize)]
struct Choice {
    message: RespMessage,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RespMessage {
    #[serde(default)]
    content: Option<String>,
    /// 推理内容。OpenAI 兼容生态字段名不统一，这里兼容常见的两种。
    #[serde(default, alias = "reasoning")]
    reasoning_content: Option<String>,
    #[serde(default)]
    tool_calls: Option<Vec<RespToolCall>>,
}

#[derive(Debug, Deserialize)]
struct RespToolCall {
    id: String,
    function: RespFunction,
}

#[derive(Debug, Deserialize)]
struct RespFunction {
    name: String,
    /// 字符串化 JSON，解析时反序列化回 Value。
    arguments: String,
}

#[derive(Debug, Deserialize)]
struct OpenAiUsage {
    #[serde(default)]
    prompt_tokens: u32,
    #[serde(default)]
    completion_tokens: u32,
    #[serde(default)]
    total_tokens: u32,
}

/// 解析 OpenAI 响应文本 → 统一的 [`LlmResponse`]。
///
/// 取 `choices[0]`；tool_call 的 `arguments` 从字符串反序列化回 Value；
/// 空 choices 视为协议错误。
pub fn parse_response(body: &str) -> Result<LlmResponse, LlmError> {
    let resp: OpenAiResponse = serde_json::from_str(body)?;

    let choice = resp.choices.into_iter().next().ok_or_else(|| LlmError::Api {
        status: 200,
        body: "OpenAI 响应缺少 choices".into(),
    })?;

    let tool_calls = match choice.message.tool_calls {
        Some(calls) if !calls.is_empty() => {
            let mut out = Vec::with_capacity(calls.len());
            for c in calls {
                // 字符串化 arguments 反解析成 Value；空串按空对象处理。
                let arguments = if c.function.arguments.trim().is_empty() {
                    serde_json::json!({})
                } else {
                    serde_json::from_str(&c.function.arguments)?
                };
                out.push(ToolCall {
                    id: c.id,
                    call_type: "function".into(),
                    function: FunctionCall {
                        name: c.function.name,
                        arguments,
                    },
                });
            }
            Some(out)
        }
        _ => None,
    };

    let usage = resp.usage.map(|u| TokenUsage {
        prompt_tokens: u.prompt_tokens,
        completion_tokens: u.completion_tokens,
        total_tokens: u.total_tokens,
    });

    Ok(LlmResponse {
        content: choice.message.content.unwrap_or_default(),
        thinking: choice.message.reasoning_content,
        tool_calls,
        finish_reason: choice.finish_reason.unwrap_or_else(|| "stop".into()),
        usage,
    })
}

/// OpenAI 兼容协议客户端。复用同一个 [`reqwest::Client`] 以共享连接池。
pub struct OpenAiClient {
    http: reqwest::Client,
    api_key: String,
    /// 完整端点 URL，含 `/v1/chat/completions`。
    endpoint: String,
    model: String,
    max_tokens: u32,
}

impl OpenAiClient {
    /// 用 api_key / api_base / model 构造客户端。
    pub fn new(api_key: impl Into<String>, api_base: &str, model: impl Into<String>) -> Self {
        OpenAiClient {
            http: reqwest::Client::new(),
            api_key: api_key.into(),
            endpoint: resolve_endpoint(api_base),
            model: model.into(),
            max_tokens: DEFAULT_MAX_TOKENS,
        }
    }

    /// 暴露解析后的端点（便于冒烟测试时打印确认）。
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }
}

impl crate::llm::LlmClient for OpenAiClient {
    /// 调用模型生成一次回复。
    ///
    /// `tools` 直接传 `&dyn Tool` 引用切片，内部 `format_tools` 从工具元信息
    /// 组装 OpenAI wire 格式。
    async fn generate(
        &self,
        messages: &[Message],
        tools: &[&dyn Tool],
    ) -> Result<LlmResponse, LlmError> {
        let body = OpenAiRequest {
            model: self.model.clone(),
            max_tokens: self.max_tokens,
            messages: convert_messages(messages),
            tools: format_tools(tools),
        };

        let resp = self
            .http
            .post(&self.endpoint)
            .header("Authorization", format!("Bearer {}", self.api_key))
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
        fn name(&self) -> &str { "bash" }
        fn description(&self) -> &str { "跑命令" }
        fn parameters(&self) -> serde_json::Value {
            serde_json::json!({ "type": "object" })
        }
        async fn execute(&self, _: serde_json::Value) -> Result<String, ToolError> {
            Ok(String::new())
        }
    }

    #[test]
    fn endpoint_appends_chat_completions() {
        assert_eq!(
            resolve_endpoint("https://api.openai.com"),
            "https://api.openai.com/v1/chat/completions"
        );
    }

    #[test]
    fn endpoint_trailing_slash_normalized() {
        assert_eq!(
            resolve_endpoint("https://x.ai/"),
            "https://x.ai/v1/chat/completions"
        );
    }

    #[test]
    fn endpoint_already_complete_not_doubled() {
        let url = "https://api.openai.com/v1/chat/completions";
        assert_eq!(resolve_endpoint(url), url);
    }

    /// format_tools 应从 &dyn Tool 产出 OpenAI 的 function 包裹形态。
    #[test]
    fn format_tools_wraps_in_function() {
        let dummy = DummyTool;
        let tools: Vec<&dyn crate::tools::Tool> = vec![&dummy];
        let out = format_tools(&tools);
        assert_eq!(out[0]["type"], "function");
        assert_eq!(out[0]["function"]["name"], "bash");
        assert_eq!(out[0]["function"]["parameters"]["type"], "object");
        assert!(out[0].get("input_schema").is_none());
    }

    /// system 应作为 messages 里的一条，而非被抽走。
    #[test]
    fn system_stays_in_messages() {
        let msgs = vec![
            Message::new(Role::System, "你是助手"),
            Message::new(Role::User, "你好"),
        ];
        let out = convert_messages(&msgs);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].role, "system");
        assert_eq!(out[0].content.as_deref(), Some("你是助手"));
    }

    /// assistant 的 tool_calls：arguments 应被字符串化。
    #[test]
    fn assistant_tool_call_arguments_stringified() {
        let msg = Message {
            role: Role::Assistant,
            content: Content::Text(String::new()),
            thinking: None,
            tool_calls: Some(vec![ToolCall {
                id: "c1".into(),
                call_type: "function".into(),
                function: FunctionCall {
                    name: "read_file".into(),
                    arguments: serde_json::json!({ "path": "a.txt" }),
                },
            }]),
            tool_call_id: None,
            name: None,
        };
        let out = convert_messages(&[msg]);
        let args = &out[0].tool_calls.as_ref().unwrap()[0].function.arguments;
        // arguments 是字符串化 JSON
        assert!(args.contains(r#""path""#));
        assert!(args.starts_with('{'));
    }

    /// tool 结果消息 → role:"tool" + tool_call_id。
    #[test]
    fn tool_result_becomes_tool_role() {
        let msg = Message::tool_result("c1", "read_file", "文件内容");
        let out = convert_messages(&[msg]);
        assert_eq!(out[0].role, "tool");
        assert_eq!(out[0].tool_call_id.as_deref(), Some("c1"));
        assert_eq!(out[0].content.as_deref(), Some("文件内容"));
    }

    /// 解析纯文本响应。
    #[test]
    fn parse_plain_text_response() {
        let raw = r#"{
            "choices": [{ "message": { "content": "完成" }, "finish_reason": "stop" }],
            "usage": { "prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15 }
        }"#;
        let resp = parse_response(raw).unwrap();
        assert_eq!(resp.content, "完成");
        assert_eq!(resp.finish_reason, "stop");
        assert_eq!(resp.usage.unwrap().total_tokens, 15);
        assert!(resp.tool_calls.is_none());
    }

    /// 解析带 tool_calls 的响应：arguments 字符串反解析回 Value。
    #[test]
    fn parse_tool_call_response_deserializes_arguments() {
        let raw = r#"{
            "choices": [{
                "message": {
                    "content": null,
                    "tool_calls": [{
                        "id": "call_1",
                        "type": "function",
                        "function": { "name": "read_file", "arguments": "{\"path\":\"a.txt\"}" }
                    }]
                },
                "finish_reason": "tool_calls"
            }]
        }"#;
        let resp = parse_response(raw).unwrap();
        let calls = resp.tool_calls.unwrap();
        assert_eq!(calls[0].function.name, "read_file");
        assert_eq!(calls[0].function.arguments["path"], "a.txt");
    }

    /// reasoning_content 应映射到 thinking。
    #[test]
    fn parse_reasoning_maps_to_thinking() {
        let raw = r#"{
            "choices": [{
                "message": { "content": "答", "reasoning_content": "我先想想" },
                "finish_reason": "stop"
            }]
        }"#;
        let resp = parse_response(raw).unwrap();
        assert_eq!(resp.thinking.as_deref(), Some("我先想想"));
    }

    /// 空 choices 视为协议错误。
    #[test]
    fn parse_empty_choices_errors() {
        let err = parse_response(r#"{ "choices": [] }"#).unwrap_err();
        assert!(matches!(err, LlmError::Api { .. }));
    }
}
