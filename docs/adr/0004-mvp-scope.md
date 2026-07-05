# MVP 范围 = 最小完整闭环（切片 S0–S4）

原版能力庞大（文件工具、前台/后台 bash、MCP 三传输、Skills 渐进式披露、上下文摘要、ACP/Zed、Esc 取消、slash 命令、日志），全做完是数千行。学习目标要求"一步步慢慢来"，故 MVP 限定为**能跑通 Agent 主循环的最小完整闭环**：Anthropic 客户端 + Agent 主循环 + 文件工具(read/write/edit) + 前台 bash + 最简 stdin CLI。

明确**不进** MVP：MCP、Skills、上下文摘要、后台 bash、取消机制、ACP、OpenAI 协议、tiktoken 精确计数。这些作为后续独立切片演进（见 PLAN.md 第 5 节）。

## Consequences

- MVP 完成即可真实使用（交互式让 agent 改文件/跑命令），但长任务会因无摘要而受上下文限制——这是刻意的范围取舍。
- 每个被推迟的能力都成为一个独立的、可对照原版寻找优化点的学习切片。

## Considered Options

- **闭环 + 摘要/后台**：更贴近原版体验，但拉长 MVP 周期、扩大调试面。
- **仅验证 LLM + 单写死工具**：最快见效，但不是可用 agent，闭环价值低。
