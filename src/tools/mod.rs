//! 工具抽象层。
//!
//! 一组异构工具通过 [`Tool`] trait 装进同一个注册表统一调度。
//! - `execute` 返回 `Result<String, ToolError>`，失败统一走 `Err`，
//!   由 Agent 边界折成 `"Error: ..."` 文本回填给模型自我修正；
//! - `to_anthropic_schema` 是 trait 默认方法
//!   由 `name`/`description`/`parameters` 派生，工具无需各自重写。

use std::collections::HashMap;

use async_trait::async_trait;

use crate::error::ToolError;

pub mod file;
mod utils;

/// Agent 可调用的一个能力单元。
///
/// `execute` 接收 LLM 给的结构化参数，工具内部自行
/// `serde_json::from_value` 解析为强类型；成功返回输出文本，失败返回
/// [`ToolError`]。
#[async_trait]
pub trait Tool: Send + Sync {
    /// 工具名，须与协议 schema 中的 `name` 一致。
    fn name(&self) -> &str;

    /// 给模型看的自然语言描述。
    fn description(&self) -> &str;

    /// 参数的 JSON Schema（Anthropic `input_schema` 的内容）。
    fn parameters(&self) -> serde_json::Value;

    /// 执行工具。参数解析失败、IO 失败、约束违反都走 `Err`。
    async fn execute(&self, args: serde_json::Value) -> Result<String, ToolError>;

    /// 打包成 Anthropic 工具 schema。
    ///
    /// 默认实现，由前三个方法派生。
    /// OpenAI 协议到来时再加一个对应的默认方法即可，工具零改动。
    fn to_anthropic_schema(&self) -> serde_json::Value {
        serde_json::json!({
            "name": self.name(),
            "description": self.description(),
            "input_schema": self.parameters(),
        })
    }
}

/// 工具注册表：名称 → 工具实例。
///
/// 持有 `Box<dyn Tool>` 以容纳异构工具，供 Agent 主循环按名查找调度。
#[derive(Default)]
pub struct ToolRegistry {
    tools: HashMap<String, Box<dyn Tool>>,
}

impl ToolRegistry {
    /// 构造空注册表。
    pub fn new() -> Self {
        Self::default()
    }

    /// 注册一个工具，以其 `name()` 为键。
    pub fn register(&mut self, tool: Box<dyn Tool>) {
        self.tools.insert(tool.name().to_string(), tool);
    }

    /// 按名查找工具。
    pub fn get(&self, name: &str) -> Option<&dyn Tool> {
        self.tools.get(name).map(|b| b.as_ref())
    }

    /// 导出全部工具的 Anthropic schema 列表，供请求体的 `tools` 字段使用。
    pub fn anthropic_schemas(&self) -> Vec<serde_json::Value> {
        self.tools.values().map(|t| t.to_anthropic_schema()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 一个最小工具，用于验证 trait 默认方法与注册表调度。
    struct EchoTool;

    #[async_trait]
    impl Tool for EchoTool {
        fn name(&self) -> &str {
            "echo"
        }

        fn description(&self) -> &str {
            "原样返回 text 参数"
        }

        fn parameters(&self) -> serde_json::Value {
            serde_json::json!({
                "type": "object",
                "properties": { "text": { "type": "string" } },
                "required": ["text"]
            })
        }

        async fn execute(&self, args: serde_json::Value) -> Result<String, ToolError> {
            let text = args
                .get("text")
                .and_then(|v| v.as_str())
                .ok_or_else(|| ToolError::Exec("缺少 text 参数".into()))?;
            Ok(text.to_string())
        }
    }

    /// 默认方法应由 name/description/parameters 派生出 Anthropic schema。
    #[test]
    fn default_schema_is_derived_from_accessors() {
        let schema = EchoTool.to_anthropic_schema();
        assert_eq!(schema["name"], "echo");
        assert_eq!(schema["description"], "原样返回 text 参数");
        assert_eq!(schema["input_schema"]["required"][0], "text");
    }

    /// 注册后能按名取回，并执行成功路径。
    #[tokio::test]
    async fn registry_dispatches_to_registered_tool() {
        let mut reg = ToolRegistry::new();
        reg.register(Box::new(EchoTool));

        let tool = reg.get("echo").expect("echo 应已注册");
        let out = tool
            .execute(serde_json::json!({ "text": "你好" }))
            .await
            .unwrap();
        assert_eq!(out, "你好");

        assert!(reg.get("unknown").is_none());
    }

    /// 参数缺失走 Err 通道。
    #[tokio::test]
    async fn missing_arg_returns_err() {
        let err = EchoTool.execute(serde_json::json!({})).await.unwrap_err();
        assert!(matches!(err, ToolError::Exec(_)));
    }

    /// 注册表能导出 schema 列表。
    #[test]
    fn registry_exports_schemas() {
        let mut reg = ToolRegistry::new();
        reg.register(Box::new(EchoTool));
        let schemas = reg.anthropic_schemas();
        assert_eq!(schemas.len(), 1);
        assert_eq!(schemas[0]["name"], "echo");
    }
}
