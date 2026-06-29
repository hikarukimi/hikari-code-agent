use thiserror::Error;

/// LLM 调用过程中的错误。
#[derive(Debug, Error)]
pub enum LlmError {
    /// 网络/传输层失败（连接、超时、TLS 等）。
    #[error("http error: {0}")]
    Http(#[from] reqwest::Error),

    /// API 返回非 2xx 状态。
    #[error("API error: status {status}, body: {body}")]
    Api { status: u16, body: String },

    /// 响应体 JSON 解析失败。
    #[error("failed to decode LLM response: {0}")]
    Decode(#[from] serde_json::Error),

    /// 重试耗尽后仍失败。
    #[error("retry exhausted after {attempts} attempts")]
    RetryExhausted { attempts: u32 },
}

/// 工具执行错误。
///
/// Agent 主循环会把 `Err` 转成失败的工具结果文案回填进消息历史，
/// 让模型据此自我修正
#[derive(Debug, Error)]
pub enum ToolError {
    /// 找不到目标（文件不存在、工具名未注册等）。
    #[error("not found: {0}")]
    NotFound(String),

    /// 文件系统 IO 失败。
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    /// LLM 给的参数 JSON 无法解析成期望结构。
    #[error("bad arguments: {0}")]
    BadArgs(#[from] serde_json::Error),

    /// 执行期错误（命令失败、约束违反等）。
    #[error("execution failed: {0}")]
    Exec(String),
}

/// 配置加载错误。
#[derive(Debug, Error)]
pub enum ConfigError {
    /// 读取配置文件失败。
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    /// 缺少必填的 API Key。
    #[error("missing api_key in config")]
    MissingApiKey,
}

/// Agent 主循环错误。
///
/// 工具执行失败不在此列——它被折成 `"Error: ..."` 文本回填进 messages 走 `Ok`，
/// 让模型自我修正。这里只收两类**真正不可恢复**的情况。
#[derive(Debug, Error)]
pub enum AgentError {
    /// LLM 调用失败（网络/API/解码），由 `?` 从 [`LlmError`] 升格。
    #[error("LLM 调用失败: {0}")]
    Llm(#[from] LlmError),

    /// 达到 max_steps 仍未收敛。用类型区分"未完成"与正常答复。
    #[error("达到 max_steps ({max_steps}) 仍未收敛")]
    MaxSteps { max_steps: usize },
}
