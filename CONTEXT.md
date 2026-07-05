# Hikari Agent

一个用 Rust 重写 [MiniMax-AI/Mini-Agent](https://github.com/MiniMax-AI/Mini-Agent) 的学习型 Agent 运行时。本文件是领域术语表，只定义概念**是什么**，不含实现细节。

## Language

**Agent**:
持有消息历史、工具集与一个 LLM 客户端，并驱动主循环直到任务完成或达到步数上限的运行实体。
_Avoid_: Assistant（指模型本身时用 LLM）、Bot

**Step**:
主循环的一次迭代——一次 LLM 调用，加上该次回复所请求的全部工具执行。达到 `max_steps` 即终止。
_Avoid_: Iteration、Turn、Round

**Turn**:
一次完整的"用户输入 → Agent 执行到给出最终答复"的往返，通常跨越多个 Step。
_Avoid_: Conversation、Exchange

**Message**:
对话历史的一条记录，角色为 `system` / `user` / `assistant` / `tool` 之一。是所有层之间流转的统一内部表示。
_Avoid_: Entry、Record

**Tool**:
Agent 可调用的一个能力单元（读文件、执行命令等），对外暴露名称、描述、参数 schema 与执行入口。
_Avoid_: Function、Action、Capability

**Tool Call**:
LLM 在一次 assistant 回复中发起的、对某个 Tool 的一次执行请求，带唯一 id 与参数。
_Avoid_: Invocation、Function Call

**Thinking**:
模型在正式答复之外产生的扩展推理内容（MiniMax M2.5 的 interleaved thinking）。必须随 assistant 消息跨轮回传给模型，否则推理链断裂。
_Avoid_: Reasoning（指 OpenAI 协议字段名 `reasoning_details` 时例外）、Scratchpad

**Context Summary**:
当消息历史 token 数超过上限时，把若干 Step 的执行过程压缩成的摘要文本，用以替换原始执行消息、为长任务腾出上下文。
_Avoid_: Compaction、Digest

**Workspace**:
Agent 进行文件读写与命令执行的根目录；相对路径都相对它解析。
_Avoid_: Project dir、Root、CWD
