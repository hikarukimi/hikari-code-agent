use serde::{Deserialize, Serialize};

/// 消息角色。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    System,
    User,
    Assistant,
    Tool,
}

/// 一条消息的正文。
///
/// 纯文本，或一串结构化
/// content block（Anthropic 的多模态 / tool_result 形态）。
/// untagged 表示序列化时不加判别字段，按形状直接匹配。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Content {
    Text(String),
    Blocks(Vec<ContentBlock>),
}

impl Content {
    /// 便捷构造纯文本正文。
    pub fn text(s: impl Into<String>) -> Self {
        Content::Text(s.into())
    }
}

/// Anthropic 风格的内容块。
///
/// 这是 S1 协议转换的核心：用 `#[serde(tag = "type")]` 让 serde 按 JSON 里的
/// `"type"` 字段在变体间分发（internally tagged），与 Anthropic API 的
/// `{"type": "text", ...}` / `{"type": "thinking", ...}` 等结构一一对应。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentBlock {
    /// 普通文本块。
    Text { text: String },
    /// 扩展推理块。
    Thinking { thinking: String },
    /// 模型发起的工具调用块。
    ToolUse {
        id: String,
        name: String,
        input: serde_json::Value,
    },
    /// 工具执行结果块（回传给模型）。
    ToolResult {
        tool_use_id: String,
        content: String,
    },
}

/// LLM 请求里函数调用的细节。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FunctionCall {
    pub name: String,
    /// 参数以结构化 JSON 承载，具体工具在执行时再 `from_value` 解析。
    pub arguments: serde_json::Value,
}

/// 一次工具调用。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    /// 目前恒为 `"function"`，保留字段以对齐两种协议格式。
    #[serde(rename = "type")]
    pub call_type: String,
    pub function: FunctionCall,
}

/// 对话历史中的一条消息。
///
/// 可选字段全部用 `Option` + `skip_serializing_if`，使序列化结果在字段缺省时
/// 不产生 `null` 噪声
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    pub content: Content,
    /// assistant 的扩展推理；必须跨轮回传，否则 M2.5 推理链断裂。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<ToolCall>>,
    /// tool 角色专用：标识此结果对应哪一次工具调用。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    /// tool 角色专用：工具名。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl Message {
    /// 构造一条纯文本消息（system / user 常用）。
    pub fn new(role: Role, content: impl Into<String>) -> Self {
        Message {
            role,
            content: Content::Text(content.into()),
            thinking: None,
            tool_calls: None,
            tool_call_id: None,
            name: None,
        }
    }

    /// 构造一条工具结果消息。
    pub fn tool_result(
        tool_call_id: impl Into<String>,
        name: impl Into<String>,
        content: impl Into<String>,
    ) -> Self {
        Message {
            role: Role::Tool,
            content: Content::Text(content.into()),
            thinking: None,
            tool_calls: None,
            tool_call_id: Some(tool_call_id.into()),
            name: Some(name.into()),
        }
    }
}

/// API 返回的 token 用量统计。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenUsage {
    #[serde(default)]
    pub prompt_tokens: u32,
    #[serde(default)]
    pub completion_tokens: u32,
    #[serde(default)]
    pub total_tokens: u32,
}

/// LLM 一次生成的解析结果。对照原版 `LLMResponse`。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LlmResponse {
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<ToolCall>>,
    pub finish_reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<TokenUsage>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 纯文本 user 消息：序列化→反序列化应完全还原，且可选字段不出现在 JSON 里。
    #[test]
    fn message_text_roundtrip() {
        let msg = Message::new(Role::User, "你好");
        let json = serde_json::to_string(&msg).unwrap();

        // role 小写、content 直接是字符串（untagged Text 变体）
        assert!(json.contains(r#""role":"user""#));
        assert!(json.contains(r#""content":"你好""#));
        // 缺省的可选字段被 skip，不产生 null 噪声
        assert!(!json.contains("thinking"));
        assert!(!json.contains("tool_calls"));

        let back: Message = serde_json::from_str(&json).unwrap();
        assert_eq!(msg, back);
    }

    /// 带 thinking 与 tool_calls 的 assistant 消息往返。
    #[test]
    fn assistant_with_thinking_and_tool_calls_roundtrip() {
        let msg = Message {
            role: Role::Assistant,
            content: Content::text("正在读取文件"),
            thinking: Some("我需要先看一下文件内容".into()),
            tool_calls: Some(vec![ToolCall {
                id: "call_1".into(),
                call_type: "function".into(),
                function: FunctionCall {
                    name: "read_file".into(),
                    arguments: serde_json::json!({ "path": "a.txt" }),
                },
            }]),
            tool_call_id: None,
            name: None,
        };

        let json = serde_json::to_string(&msg).unwrap();
        let back: Message = serde_json::from_str(&json).unwrap();
        assert_eq!(msg, back);
    }

    /// content block 用 internally-tagged enum：JSON 里应带 `"type"` 判别字段。
    #[test]
    fn content_block_is_tagged() {
        let blocks = Content::Blocks(vec![
            ContentBlock::Thinking { thinking: "嗯".into() },
            ContentBlock::Text { text: "答复".into() },
            ContentBlock::ToolUse {
                id: "tu_1".into(),
                name: "bash".into(),
                input: serde_json::json!({ "command": "ls" }),
            },
        ]);

        let json = serde_json::to_string(&blocks).unwrap();
        assert!(json.contains(r#""type":"thinking""#));
        assert!(json.contains(r#""type":"text""#));
        assert!(json.contains(r#""type":"tool_use""#));

        let back: Content = serde_json::from_str(&json).unwrap();
        assert_eq!(blocks, back);
    }

    /// tool 结果消息携带 tool_call_id 与 name。
    #[test]
    fn tool_result_message_roundtrip() {
        let msg = Message::tool_result("call_1", "read_file", "文件内容…");
        let json = serde_json::to_string(&msg).unwrap();
        assert!(json.contains(r#""role":"tool""#));
        assert!(json.contains(r#""tool_call_id":"call_1""#));

        let back: Message = serde_json::from_str(&json).unwrap();
        assert_eq!(msg, back);
    }

    /// 从原始 API 风格 JSON 反序列化出 LlmResponse（含 usage）。
    #[test]
    fn llm_response_deserializes_from_api_shape() {
        let raw = r#"{
            "content": "完成",
            "finish_reason": "stop",
            "usage": { "prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15 }
        }"#;
        let resp: LlmResponse = serde_json::from_str(raw).unwrap();
        assert_eq!(resp.content, "完成");
        assert_eq!(resp.finish_reason, "stop");
        assert_eq!(resp.usage.unwrap().total_tokens, 15);
        assert!(resp.tool_calls.is_none());
    }
}
