# Agent 主循环：错误语义与职责边界

原版 `Agent.run()`（[agent.py](https://github.com/MiniMax-AI/Mini-Agent/blob/main/mini_agent/agent.py)）把三种迥异的结果——模型正常收敛、LLM 调用失败、步数耗尽——**全部塞进同一个返回字符串**，调用方只能靠 `startswith("Task couldn't")` 之类的字符串嗅探来区分；同时 `run()` 内部夹杂大量 `print`，把"循环编排"与"过程呈现"两个职责焊死。重写时我们用 Rust 的类型系统把这两件事拆开。

## 决策

**1. 错误三分**。新增 `AgentError { Llm(#[from] LlmError), MaxSteps { max_steps } }`，`run()` 签名为 `Result<String, AgentError>`：

- **工具执行失败**（含未知工具）→ 折成 `"Error: ..."` 文本塞回 `messages`，走 **`Ok`** 继续循环，让模型自我修正（忠实原版"错误也是上下文"哲学）。
- **LLM 调用失败**（网络/API/解码）→ `?` 把 `LlmError` 升为 `AgentError::Llm` 向外 **`Err`** 传播，由 CLI 层决定呈现。
- **max_steps 耗尽** → **`Err(AgentError::MaxSteps)`**。这是对原版的优化：用类型而非字符串区分"模型主动收敛"（`Ok`）与"步数耗尽未完成"（`Err`）。过程信息不丢，仍在 `self.messages` 里。

**2. Agent 不持有 `workspace`**。Agent 不做任何文件 IO（路径解析全在工具内部），`workspace` 对它是死状态。`new(client, system_prompt, tools, max_steps)` 收一个**已组装好**的完整 system prompt，workspace 信息块的注入由 main/config 层在构造 prompt 时完成。

**3. Agent 静默**。`run()` 只驱动循环、返回最终答复，不 `print`。过程留在 `self.messages`，呈现职责归 S4 的 CLI。保证 `run()` 可离线单测、无 stdout 噪声，且未来接 ACP/Zed 时 Agent 内部零改动。

## Consequences

- `run()` 是纯编排逻辑，可用 stub client 离线测试四条路径（收敛 / 工具失败继续 / 未知工具 / max_steps），契合"逻辑/IO 分离"。
- 长任务执行期间用户**看不到实时中间过程**——live feedback 明确推迟到 S4，届时用 tokio channel 或事件回调补上（本身是个独立学习切片）。
- workspace 注入逻辑离开 Agent，MVP 阶段暂落在 main，S4 有 config 后归位。

## Considered Options

- **忠实原版（全塞字符串 + 内部 print）**：代码最少、开箱有实时反馈，但语义模糊（调用方靠字符串嗅探区分成败）、职责耦合 stdout、单测有噪声，违背项目的逻辑/IO 分离原则。
- **回调/observer 注入呈现**：分离最干净，但 MVP 阶段属过度抽象，推迟到 S4 真有交互界面时再引入。
