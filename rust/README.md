# Codex Atomic · Rust 版

把 Codex Cloud 的 `aeon_child` 线程服务包成一个**标准 OpenAI / Anthropic 兼容 API**。
这是原 Node 版（`src/*.mjs` + `src/gui-go`）的 Rust 重写：单文件二进制、零运行时依赖、内嵌控制台。

```
Codex Desktop / Codex CLI / magpie / 任意 SDK
        │  OpenAI Responses / Chat Completions / Anthropic Messages
        ▼
  codex-atomic.exe  ── 协议翻译 · 线程池 · 工具调用挂起
        │  gRPC-over-HTTP(JSON) + x-ndjson
        ▼
  codex-cloud-backend.chatgpt.com
```

## 为什么重写

| | Node 版 | Rust 版 |
| --- | --- | --- |
| 交付物 | `standalone.mjs`（115 KB 打包脚本）+ Go GUI（13 MB） | 单个 `codex-atomic.exe`（**2.1 MB**） |
| 运行时 | 需要 Node | 不需要 |
| 内存占用 | V8 常驻 | 常驻约 10–20 MB |
| 首次出字 | 依赖 JS 事件循环调度 | 原生 async，线程池逻辑一致 |

对外 HTTP 契约、状态文件、caller key 全部保持兼容——**老的 `~/.config/magpie/codex-atomic-state.json` 直接可用**。

## 编译

```powershell
cd rust
./build.ps1              # release
./build.ps1 -Gui         # 无控制台窗口 + 启动即开应用窗口
./build.ps1 -Check       # 只做 cargo check
```

`build.ps1` 会把 GNU 工具链和 MinGW 的 `bin` 塞进 `PATH`（本机默认 `rustc` 是 MSVC 目标但没装 Visual Studio 链接器；有 VS 的环境可以直接 `cargo build --release`）。

产物：`rust/target/release/codex-atomic.exe`。

## 运行

```powershell
codex-atomic.exe                     # 默认 127.0.0.1:14336
codex-atomic.exe --port 14337 --open # 换端口并弹出应用窗口
codex-atomic.exe --state D:\atomic.json
```

启动后会打印控制台地址（带一次性 UI token）、OpenAI base URL、Anthropic base URL 和当前 caller key。

| 端点 | 说明 |
| --- | --- |
| `GET /` | 内嵌控制台 |
| `GET /health` | 存活、版本、上游凭据摘要 |
| `GET /v1/models` | 已勾选模型（顺带同步线上目录） |
| `POST /v1/responses` | OpenAI Responses |
| `POST /v1/chat/completions` | OpenAI Chat Completions |
| `POST /v1/messages` | Anthropic Messages |
| `POST /api/ui/*` | 控制台控制面（`X-UI-Token` 校验） |

鉴权：`Authorization: Bearer <caller key>` 或 `X-Api-Key`。
默认 `requireCallerKey=false`（本机放行）；打开后除了 state 里的 key，也接受 Codex 桌面端自带的 OAuth JWT（`eyJ…`），否则 `requires_openai_auth = true` 的客户端会 401。

## 实现地图

| 文件 | 职责 |
| --- | --- |
| `main.rs` | CLI、端口回退、内嵌窗口、优雅退出 |
| `config.rs` | 常量、路径、模型目录默认值、effort/service tier 归一化 |
| `auth.rs` | `~/.codex/auth.json`、magpie `logins.json`、JWT 解析、OAuth refresh |
| `rpc.rs` | `POST /grpc` 一元调用、`Attach` 的 NDJSON 流、动态工具应答 |
| `session.rs` | 预热线程池、`previous_response_id` 链、会话前缀复用、挂起轮次 |
| `translate.rs` | 三种协议 → 内部 turn，工具命名空间/别名、指令拆分、前缀哈希 |
| `engine.rs` | 一轮对话的完整生命周期：选线程 → attach → 加消息 → 泵事件 → 挂起/结束 |
| `sse.rs` | 三种协议的 SSE 帧与非流式 JSON |
| `server.rs` | 路由、CORS、控制面 API、`~/.codex` 一键接入 |

## 相对原版的改动

- **并发安全**：会话表、状态文件都改为显式锁，不再有 JS 单线程假设。
- **端口冲突自愈**：占用时自动顺延 14336→14345，并把实际端口写回 state 和 `baseUrl`。
- **代理更聪明**：`CODEX_ATOMIC_PROXY` 优先；环境里 `HTTPS_PROXY` 指向死端口（63422/60095/60430）时自动切 `127.0.0.1:7897`。
- **`/health` 更完整**：版本、uptime、默认档位、上游账号/套餐/过期时间。
- **`~/.codex` 接入更稳**：`config.toml` 不存在时也会正确写入 `model_catalog_json`；catalog 备份、幂等合并、`--restore` 还原逻辑保留。
- **日志**：启动横幅 + 关键错误走 stderr，不再依赖 `Debug.LogBuf`。
- 去掉了 Go GUI 的 WebView 依赖，改用 Edge/Chrome 的 `--app` 窗口（`--open`）。

## magpie 插件

`magpie-plugin/` 是一个 pi 包，把本网关注册成 magpie 的 `codex-atomic` provider。详见该目录的 README。

## 兼容性备注

- 状态文件：`~/.config/magpie/codex-atomic-state.json`（`CODEX_ATOMIC_STATE_PATH` 可覆盖）。
- 凭据：`~/.codex/auth.json` → magpie `logins.json` → 控制台手工 Token，依次回退。
- 模型目录：`~/.codex/config.toml` 的 `model_catalog_json`；没有则自建 `codex-atomic-models.json`。

## 验证记录

release 二进制（2.11 MB）在本机跑过一轮真实上游回归：

| 用例 | 结果 |
| --- | --- |
| `GET /health` | `connected=true`，读到 `~/.codex/auth.json` 的账号与套餐 |
| `GET /v1/models` | 同步线上目录后返回免费号可见模型 |
| `POST /v1/chat/completions`（非流式） | 3.8 s 冷启返回，usage 正常（`prompt 9289 / cached 8192`） |
| `POST /v1/chat/completions`（SSE） | 增量帧 + `finish_reason=stop` + 裸 `data: [DONE]` |
| `POST /v1/responses` + `function_call` | 返回 `function_call`，`previous_response_id` 回灌 `function_call_output` 后模型续答，`cached_tokens=5760` |
| `POST /v1/messages`（Anthropic） | `type=message`、`stop_reason=end_turn`、usage 对上 |
| `~/.codex` 接入 | 隔离 `CODEX_HOME` 下 catalog 追加 8 个 `codex-atomic/*`、保留原有模型、生成 `.bak-codex-atomic` |

已知细微差异：工具调用那一轮的上游 usage 由续跑轮给出，暂停轮本身可能是 0；不影响客户端统计总量。
