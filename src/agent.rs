//! Agent 主循环。
//!
//! [`Agent`] 串起 LLM 客户端、工具注册表与消息历史，驱动「LLM → 工具 → 回填」
//! 的多 Step 循环直到模型收敛或步数耗尽。
//!

use crate::error::{AgentError, ToolError};
use crate::llm::LlmClient;
use crate::schema::{Content, Message, Role, ToolCall};
use crate::tools::{Tool, ToolRegistry};

/// 单个 Agent：持有依赖与消息历史，驱动主循环。
pub struct Agent<C: LlmClient> {
    client: C,
    tools: ToolRegistry,
    messages: Vec<Message>,
    max_steps: usize,
}

impl<C: LlmClient> Agent<C> {
    /// 用已组装好的 system prompt 构造 Agent。
    pub fn new(
        client: C,
        system_prompt: impl Into<String>,
        tools: ToolRegistry,
        max_steps: usize,
    ) -> Self {
        let messages = vec![Message::new(Role::System, system_prompt)];
        Self {
            client,
            tools,
            messages,
            max_steps,
        }
    }

    /// 追加一条用户消息，开启新一轮 Turn 的输入。
    pub fn push_user(&mut self, content: impl Into<String>) {
        self.messages.push(Message::new(Role::User, content));
    }

    /// 只读访问消息历史（供 CLI 呈现 / 测试断言）。
    pub fn messages(&self) -> &[Message] {
        &self.messages
    }

    /// 驱动主循环直到模型收敛或步数耗尽。
    ///
    /// - 模型不再请求工具 → `Ok(最终答复文本)`。
    /// - LLM 调用失败 → `Err(AgentError::Llm)`（`?` 升格）。
    /// - 跑满 `max_steps` 仍未收敛 → `Err(AgentError::MaxSteps)`。
    ///
    /// 工具执行失败**不**中断循环：折成 `"Error: ..."` 回填 messages 让模型自我修正。
    pub async fn run(&mut self) -> Result<String, AgentError> {
        let tool_refs: Vec<&dyn Tool> = self.tools.iter().collect();
        for _ in 0..self.max_steps {
            let resp = self.client.generate(&self.messages, &tool_refs).await?;

            // 先落 assistant 消息：thinking 必须跨轮回传，否则推理链断裂。
            self.messages.push(Message {
                role: Role::Assistant,
                content: Content::Text(resp.content.clone()),
                thinking: resp.thinking,
                tool_calls: resp.tool_calls.clone(),
                tool_call_id: None,
                name: None,
            });

            // 无工具调用 = 模型收敛，结束本 Turn。
            let Some(calls) = resp.tool_calls else {
                return Ok(resp.content);
            };

            // 阶段 1：借 `tools`，逐个 await 出 owned 结果。
            // 此处只读 self.tools，不碰 self.messages。
            let mut results: Vec<(String, String, String)> = Vec::with_capacity(calls.len());
            for call in &calls {
                let content = self.execute_one(call).await;
                results.push((call.id.clone(), call.function.name.clone(), content));
            }

            // 阶段 2：借 `messages`，统一回填。与阶段 1 的 tools 借用错峰，无交错冲突。
            for (id, name, content) in results {
                self.messages.push(Message::tool_result(id, name, content));
            }
        }

        Err(AgentError::MaxSteps {
            max_steps: self.max_steps,
        })
    }

    /// 执行单次工具调用，把成功输出或任何失败都折成回填文本。
    ///
    /// 未知工具与执行失败统一折成 `"Error: ..."。
    async fn execute_one(&self, call: &ToolCall) -> String {
        let name = &call.function.name;
        let outcome = match self.tools.get(name) {
            Some(tool) => tool.execute(call.function.arguments.clone()).await,
            None => Err(ToolError::NotFound(format!("Unknown tool: {name}"))),
        };
        match outcome {
            Ok(text) => text,
            Err(e) => format!("Error: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use async_trait::async_trait;
    use serde_json::json;

    use super::*;
    use crate::error::LlmError;
    use crate::llm::LlmClient;
    use crate::schema::{FunctionCall, LlmResponse};
    use crate::tools::Tool;

    /// 按预设脚本逐 Step 返回响应的假客户端；脚本耗尽则 panic（测试不该走到那）。
    struct StubClient {
        script: Mutex<std::collections::VecDeque<LlmResponse>>,
    }

    impl StubClient {
        fn new(responses: Vec<LlmResponse>) -> Self {
            Self {
                script: Mutex::new(responses.into()),
            }
        }
    }

    impl LlmClient for StubClient {
        async fn generate(
            &self,
            _messages: &[Message],
            _tools: &[&dyn Tool],
        ) -> Result<LlmResponse, LlmError> {
            let resp = self
                .script
                .lock()
                .unwrap()
                .pop_front()
                .expect("stub 脚本被耗尽：循环步数超出预期");
            Ok(resp)
        }
    }

    /// 始终成功、回显固定文本的工具。
    struct OkTool;

    #[async_trait]
    impl Tool for OkTool {
        fn name(&self) -> &str {
            "ok_tool"
        }
        fn description(&self) -> &str {
            "测试用：永远成功"
        }
        fn parameters(&self) -> serde_json::Value {
            json!({ "type": "object", "properties": {} })
        }
        async fn execute(&self, _args: serde_json::Value) -> Result<String, ToolError> {
            Ok("工具输出".into())
        }
    }

    /// 始终失败的工具，用于验证错误折叠。
    struct FailTool;

    #[async_trait]
    impl Tool for FailTool {
        fn name(&self) -> &str {
            "fail_tool"
        }
        fn description(&self) -> &str {
            "测试用：永远失败"
        }
        fn parameters(&self) -> serde_json::Value {
            json!({ "type": "object", "properties": {} })
        }
        async fn execute(&self, _args: serde_json::Value) -> Result<String, ToolError> {
            Err(ToolError::Exec("故意失败".into()))
        }
    }

    /// 构造一条「无工具调用」的收敛响应。
    fn converged(content: &str) -> LlmResponse {
        LlmResponse {
            content: content.into(),
            thinking: None,
            tool_calls: None,
            finish_reason: "end_turn".into(),
            usage: None,
        }
    }

    /// 构造一条「请求调用某工具」的响应。
    fn calls_tool(id: &str, name: &str) -> LlmResponse {
        LlmResponse {
            content: String::new(),
            thinking: None,
            tool_calls: Some(vec![ToolCall {
                id: id.into(),
                call_type: "function".into(),
                function: FunctionCall {
                    name: name.into(),
                    arguments: json!({}),
                },
            }]),
            finish_reason: "tool_use".into(),
            usage: None,
        }
    }

    fn agent_with(client: StubClient, tools: ToolRegistry, max_steps: usize) -> Agent<StubClient> {
        Agent::new(client, "系统提示", tools, max_steps)
    }

    /// 模型首步即收敛：返回 Ok(content)，历史含 system+user+assistant。
    #[tokio::test]
    async fn converges_without_tool_calls() {
        let client = StubClient::new(vec![converged("最终答复")]);
        let mut agent = agent_with(client, ToolRegistry::new(), 5);
        agent.push_user("你好");

        let out = agent.run().await.unwrap();
        assert_eq!(out, "最终答复");
        // system, user, assistant
        assert_eq!(agent.messages().len(), 3);
        assert_eq!(agent.messages()[2].role, Role::Assistant);
    }

    /// 一步工具调用后第二步收敛：工具结果应作为 tool 消息回填。
    #[tokio::test]
    async fn executes_tool_then_converges() {
        let mut reg = ToolRegistry::new();
        reg.register(Box::new(OkTool));
        let client = StubClient::new(vec![calls_tool("c1", "ok_tool"), converged("完成")]);
        let mut agent = agent_with(client, reg, 5);
        agent.push_user("跑个工具");

        let out = agent.run().await.unwrap();
        assert_eq!(out, "完成");
        // system, user, assistant(tool_use), tool(result), assistant(final)
        let msgs = agent.messages();
        assert_eq!(msgs.len(), 5);
        assert_eq!(msgs[3].role, Role::Tool);
        assert_eq!(msgs[3].content, Content::Text("工具输出".into()));
        assert_eq!(msgs[3].tool_call_id.as_deref(), Some("c1"));
    }

    /// 工具执行失败：折成 "Error: ..." 回填，循环继续直至收敛（走 Ok）。
    #[tokio::test]
    async fn tool_failure_folds_into_messages_and_continues() {
        let mut reg = ToolRegistry::new();
        reg.register(Box::new(FailTool));
        let client = StubClient::new(vec![calls_tool("c1", "fail_tool"), converged("已知悉错误")]);
        let mut agent = agent_with(client, reg, 5);
        agent.push_user("跑个会失败的工具");

        let out = agent.run().await.unwrap();
        assert_eq!(out, "已知悉错误");
        let tool_msg = &agent.messages()[3];
        assert_eq!(tool_msg.role, Role::Tool);
        match &tool_msg.content {
            Content::Text(t) => assert!(t.starts_with("Error: "), "应折成 Error 前缀: {t}"),
            _ => panic!("tool 结果应为文本"),
        }
    }

    /// 未知工具：折成 "Error: Unknown tool: X" 回填，走 Ok 继续。
    #[tokio::test]
    async fn unknown_tool_folds_into_messages() {
        let client = StubClient::new(vec![calls_tool("c1", "ghost_tool"), converged("换个工具")]);
        let mut agent = agent_with(client, ToolRegistry::new(), 5);
        agent.push_user("调用不存在的工具");

        let out = agent.run().await.unwrap();
        assert_eq!(out, "换个工具");
        match &agent.messages()[3].content {
            Content::Text(t) => assert!(t.contains("Unknown tool: ghost_tool"), "实际: {t}"),
            _ => panic!("tool 结果应为文本"),
        }
    }

    /// 模型始终请求工具、永不收敛：跑满 max_steps 后返回 Err::MaxSteps。
    #[tokio::test]
    async fn exhausts_max_steps_returns_err() {
        let mut reg = ToolRegistry::new();
        reg.register(Box::new(OkTool));
        // 3 步都请求工具，永不收敛
        let client = StubClient::new(vec![
            calls_tool("c1", "ok_tool"),
            calls_tool("c2", "ok_tool"),
            calls_tool("c3", "ok_tool"),
        ]);
        let mut agent = agent_with(client, reg, 3);
        agent.push_user("死循环");

        let err = agent.run().await.unwrap_err();
        assert!(matches!(err, AgentError::MaxSteps { max_steps: 3 }));
    }

    /// LLM 调用失败应升格为 AgentError::Llm 向外传播（不折进 messages）。
    #[tokio::test]
    async fn llm_error_propagates() {
        // 用一个直接返回 Err 的客户端
        struct FailingClient;
        impl LlmClient for FailingClient {
            async fn generate(
                &self,
                _m: &[Message],
                _t: &[&dyn Tool],
            ) -> Result<LlmResponse, LlmError> {
                Err(LlmError::Api {
                    status: 500,
                    body: "boom".into(),
                })
            }
        }
        let mut agent = Agent::new(FailingClient, "系统提示", ToolRegistry::new(), 5);
        agent.push_user("触发错误");

        let err = agent.run().await.unwrap_err();
        assert!(matches!(err, AgentError::Llm(LlmError::Api { status: 500, .. })));
    }
}

