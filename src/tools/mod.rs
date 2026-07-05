//! 工具抽象层。
//!
//! 一组异构工具通过 [`Tool`] trait 装进同一个注册表统一调度。
//! - `execute` 返回 `Result<String, ToolError>`，失败统一走 `Err`

use std::collections::HashMap;

use async_trait::async_trait;

use crate::error::ToolError;

pub mod bash;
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

    /// 参数的 JSON Schema。
    fn parameters(&self) -> serde_json::Value;

    /// 执行工具。参数解析失败、IO 失败、约束违反都走 `Err`。
    async fn execute(&self, args: serde_json::Value) -> Result<String, ToolError>;
}

/// 工具注册表：名称 → 工具实例。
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

    /// 迭代所有已注册工具。
    pub fn iter(&self) -> impl Iterator<Item = &dyn Tool> {
        self.tools.values().map(|b| b.as_ref() as &dyn Tool)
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

    /// iter 能遍历所有工具，元信息直出无转换层。
    #[test]
    fn registry_iter_yields_all_tools() {
        let mut reg = ToolRegistry::new();
        reg.register(Box::new(EchoTool));
        let names: Vec<&str> = reg.iter().map(|t| t.name()).collect();
        assert_eq!(names, vec!["echo"]);
    }
}
