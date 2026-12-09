# Codex Atomic

> 把 Codex Cloud 的 `aeon_child` 线程服务包装成标准 OpenAI / Anthropic API，让**任何 Agent / 任何客户端**都能免费用上 GPT-6.2-Sol / Astra 等最新模型——**不消耗你自己的 API 额度**。

一个把 Codex Desktop / CLI 的云端会话能力"借"出来给第三方客户端用的本地网关：单个 2 MB 的 exe，双击弹出独立应用窗口，配置一次即可在 Claude Code / Codex CLI / Cursor / OpenCode / magpie 里调用最新版 GPT 模型。

- **不烧 API 额度**：走的是你 ChatGPT 账号自带的 Codex 云端会话额度，不是 OpenAI API 按量计费。
- **三种协议原生支持**：OpenAI Responses、Chat Completions、Anthropic Messages。
- **工具调用闭环**：完整支持 `function_call` / `tool_calls` / `tool_use`，含并行调用与超时降级重放。
- **多轮会话复用**：本地维护线程映射，不重复开新会话，首字延迟低。
- **速度档位**：`fast` / `priority` / `flex` / `default`，可全局配置或按请求覆盖。
- **也是 magpie 插件**：一行命令把网关注册成 magpie 的 provider。

> ⚠️ **且用且珍惜**：这是利用官方接口的宽松校验实现的，属于"官方 bug"。账号风控升级后随时可能失效，别拿主力账号高频滥用。

## 下载

**[⬇️ 下载 codex-atomic.exe](https://github.com/cv-superding/codex-atomic/releases/latest/download/codex-atomic.exe)**（约 2 MB，单文件，免安装，无运行时依赖）

旧版 Node + Go 的 113 MB 版本已归档到 [`legacy/`](legacy/)，只作对照。

## 快速上手

**双击 `codex-atomic.exe` 就会弹出应用窗口**（无地址栏的独立窗口，和 Codex Atomic 1.x 一样），背后同时起本地网关。

```powershell
codex-atomic.exe                 # 双击等价：起服务 + 弹出控制台窗口
codex-atomic.exe --no-open       # 只跑服务，不开窗（当后台服务用）
codex-atomic.exe --port 14337    # 换端口，被占用时自动顺延
codex-atomic.exe --help
```

窗口里是一个完整的控制台：账号/凭据状态、模型勾选与测试、caller key 管理、限流读数、"接入 Codex CLI" 一键按钮。窗口地址带一次性 `?token=`，所以不需要手抄 token。

为什么之前看着像"没有界面"：0.1 版的 `--open` 只打开了不带 token 的裸地址，控制台直接 403；现在默认就开窗、且 URL 自带 token。无控制台窗口是因为发布版用 `--features gui` 编译（`windows_subsystem = "windows"`），和旧版 Go 启动器一个路子。

首次使用需要 Codex 凭据，三种来源按顺序自动尝试：

1. `~/.codex/auth.json`（跑一次 `codex login` 就有，能自动续期，最省心）
2. `~/.config/magpie/logins.json`（装了 magpie 并且登录过 Codex 的话已经在了）
3. 控制台里手动粘贴 access token（`eyJ...`）或整段 `auth.json`；旧 state 里存的手动 token 失效时会自动回退到前两种，`/health` 的 `source` 会显示实际用的是哪一路

手动凭据入口是多行输入框，整段 `auth.json`（哪怕夹着说明文字、CRLF 换行、`tokens{}` 嵌套）都能直接贴，也可以点下面的文件选择器挑一个本机的 `auth.json`。解析不出来会明确报错，而不是假装成功——之前单行输入框会把多行 JSON 截成一行，正是"粘贴没反应"的根源。

拿到凭据后，控制台会显示 OpenAI base URL、Anthropic base URL 和 caller key，把这两样填进客户端即可：

```bash
# OpenAI 兼容
OPENAI_BASE_URL=http://127.0.0.1:14336/v1
OPENAI_API_KEY=cae_xxxxxxxx

# Anthropic 兼容
ANTHROPIC_BASE_URL=http://127.0.0.1:14336
ANTHROPIC_AUTH_TOKEN=cae_xxxxxxxx
```

## 接口

| 端点 | 说明 |
| --- | --- |
| `GET /` | 内嵌控制台（每次启动一个一次性 UI token） |
| `GET /health` | 存活、版本、uptime、上游凭据摘要 |
| `GET /v1/models` | 已勾选模型（顺带同步线上目录） |
| `POST /v1/responses` | OpenAI Responses |
| `POST /v1/chat/completions` | OpenAI Chat Completions |
| `POST /v1/messages` | Anthropic Messages |
| `POST /api/ui/*` | 控制台控制面（`X-UI-Token` 校验） |

鉴权：`Authorization: Bearer <caller key>` 或 `X-Api-Key`。也可以打开 `requireCallerKey`，只放行 state 里的 key 和 Codex 桌面端自带的 OAuth JWT。

## 接入 Codex 桌面端 / CLI

有两个按钮，差别很大：

- **接管桌面端**：把 `model_provider` 改成 `codex-atomic`，桌面端所有请求直接打到本机网关。**没有装 magpie 的机器只有这条能通**，改之前自动备份成 `config.toml.bak-codex-atomic`，随时「恢复原配置」。
- **追加模型到 Codex**：只在现有 `model_catalog_json` 里追加 `codex-atomic/*` 条目，不动默认 provider。这时模型列表里能看到带 `(Atomic)` 的条目，但请求会被转发给**当前** provider——如果那个 provider 不是 `codex-atomic`（比如 magpie），就得靠 magpie 插件在中间路由，否则桌面上会显示「此模型不可用」。

两种方式都会确保 `~/.codex/config.toml` 里有 `[model_providers.codex-atomic]` 表（旧版本只在接管时写，所以追加模式下模型一律不可用——已修）。

### 桌面端为什么会说「此模型不可用」

Codex 核心先做模型解析，认不出就把请求里的模型换成 provider 的默认模型，日志里是：

```
replaced unavailable requested model with provider default model_provider=... fallback_model=...
```

换完的模型网关根本没有，于是「此模型不可用」+ `request timed out`。让自定义模型 ID 被认出来，需要四个开关同时成立（2.0.6 起两模式自动写全）：

| 写入内容 | 作用 |
| --- | --- |
| `[model_providers.codex-atomic]` | 让 `codex-atomic/*` 有地方解析 |
| `[model_providers.codex-atomic.models]` | 静态模型表，不联网也认识这些 ID |
| `model_catalog_url = http://127.0.0.1:<port>/v1/models` | 实时从网关取模型清单 |
| `features.api_key_model_discovery = true` | 打开上面那条发现逻辑（合并写入，不动你已有的 features） |
| `requires_openai_auth = false` | 不借用 ChatGPT 登录；没登录的机器否则会卡在发请求之前 |

**接入自检**：控制台底部「接入自检」逐条检查这八项（config、默认 provider、provider 表与端口、目录条目、默认模型、不借用登录、模型发现、静态模型表），✗ 的那条就是原因，并可直接从报告里一键重写接入段。

**模型能不能用**：模型列表每个 chip 右边有个「测」，点一下就走一次真实请求（`Reply with exactly: OK`），通过显示耗时、失败显示「失败」并把错误挂在 tooltip 上；「逐个检测已选模型」会把这个过程对全部已选模型跑一遍。

## 编译

```powershell
cd rust
./build.ps1                  # release，产出 rust/target/release/codex-atomic.exe
./build.ps1 -Gui             # 无控制台窗口 + 启动即开应用窗口
./build.ps1 -Check           # 只做 cargo check
```

本机 `rustc` 是 MSVC 目标但没装 Visual Studio 链接器，`build.ps1` 会自动切到随包的 GNU 工具链；有 VS 的环境直接 `cargo build --release` 也行。CI 里走 MSVC。

## magpie 插件

```bash
magpie plugin add github:cv-superding/codex-atomic
magpie plugin login codex-atomic     # 粘贴控制台里的 caller key（cae_ 开头）
```

之后 magpie 的模型列表里就会多出 `Codex Atomic · GPT-6.2-Sol` 这类条目，网关没起来时插件会自动拉起。细节见 [`magpie-plugin/README.md`](magpie-plugin/README.md)。

## 目录

```
rust/               # 主体实现（axum + tokio，单文件 exe）
  src/rpc.rs        #   Codex Cloud /grpc 一元调用 + Attach 的 NDJSON 流
  src/session.rs    #   预热线程池、previous_response_id 链、挂起轮次
  src/translate.rs  #   三种协议解析、工具命名空间、前缀哈希
  src/engine.rs     #   一轮对话的完整生命周期
  src/sse.rs        #   三种协议的 SSE 帧与非流式 JSON
magpie-plugin/      # pi 包：把网关注册成 magpie provider
legacy/             # v1 的 Node + Go 实现（归档）
```

## 原理

```
客户端 (OpenAI / Anthropic 协议)
   │
   ▼
codex-atomic (本地, 127.0.0.1:14336)
   │  翻译成 Codex Cloud 的线程调用；预热线程、复用会话、挂起工具调用
   ▼
codex-cloud-backend.chatgpt.com/grpc
   │  ThreadService/Prewarm · Attach (application/x-ndjson) · AddUserMessage · Respond
   ▼
你 ChatGPT 账号的 Codex 云端额度
```

MIT License。
