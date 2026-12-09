# Codex Atomic

> 把 Codex Cloud 的 `aeon_child` 线程服务包装成标准 OpenAI API，让**任何 Agent / 任何客户端**都能免费用上 GPT-6.2-Sol / Astra 等最新模型——**不消耗你自己的 API 额度**。

一个把 Codex Desktop / CLI 的云端会话能力"借"出来给第三方客户端用的本地网关。双击一个 exe，弹出独立应用窗口，配置一次即可在 Claude Code / OpenCode / 任何支持 OpenAI 兼容接口的客户端里调用最新版 GPT 模型。

---

## 🦀 Rust 版（推荐）

仓库现在有两套实现，**功能等价，优先用 Rust 版**：

| | Rust（`rust/`） | Node/Go（`src/`，旧版） |
| --- | --- | --- |
| 交付物 | 单个 `codex-atomic.exe` | `standalone.mjs` + Go GUI |
| 运行时依赖 | 无 | 需要 Node |
| 体积 | **2.1 MB**（strip + thin LTO） | 113 MB |
| 状态文件 | `~/.config/magpie/codex-atomic-state.json` | 同左，**完全互通** |

```powershell
cd rust
./build.ps1                 # 产出 rust/target/release/codex-atomic.exe
./codex-atomic.exe --open   # 起服务并弹出应用窗口
```

同一个二进制顺带就是 **magpie 插件**的上游：`magpie-plugin/` 里是一个 pi 包，把网关注册为 magpie 的 `codex-atomic` provider。细节见 [`rust/README.md`](rust/README.md) 与 [`magpie-plugin/README.md`](magpie-plugin/README.md)。

---

## ⚡ 它能干什么

- **不烧 API 额度**：走的是你 ChatGPT 账号自带的 Codex 云端会话额度，不是 OpenAI API 按量计费。免费账号能用 `gpt-6-luna`；Plus / Pro 等付费账号可以无限用 `gpt-6.2-sol`、`gpt-6.2-astra` 等最新模型。
- **三种协议原生支持**：OpenAI Responses、Chat Completions、Anthropic Messages——Claude Code、Codex CLI、Cursor、OpenCode 都能接。
- **工具调用闭环**：完整支持 OpenAI `function_call` / Chat `tool_calls` / Anthropic `tool_use`，含并行调用与超时降级重放。
- **多轮会话复用**：本地维护线程映射，不重复开新会话，首字延迟低。
- **速度档位**：支持 `fast` / `priority` / `flex` / `default`，可全局配置或按请求覆盖。
- **真·桌面应用**：双击 `Codex Atomic.exe` 弹出独立窗口（无地址栏/标签页），内置 Q 版角色图标和可视化控制台。

> ⚠️ **且用且珍惜**：这是利用官方接口的宽松校验实现的，属于"官方 bug"。账号风控升级后随时可能失效，别拿主力账号高频滥用。

---

## 📦 下载与安装

### 方式一：直接下载 exe（推荐）

**[⬇️ 下载 Codex.Atomic.exe](https://github.com/cv-superding/codex-atomic/releases/latest/download/Codex.Atomic.exe)**（约 113 MB，单文件，免安装）

双击即弹出独立应用窗口。

首次使用需要提供 Codex 凭据，**两种方式任选**：

**方式 A：粘贴 Token（不用装 Codex CLI，推荐给"借号"场景）**

打开应用 → 点顶部「**手动 Token**」→ 粘贴以下任一内容：
- 直接贴 `access_token`（`eyJ...` 开头）
- **或者贴整段 `auth.json` 内容**（从自己/别人的 Codex 电脑上 `~/.codex/auth.json` 拷过来）

点确定，验证通过即可用。

**方式 B：`codex login`（推荐长期使用）**

```bash
# Windows
%USERPROFILE%\.local\bin\codex.exe login
# 任意平台
codex login
```

浏览器弹出 ChatGPT 授权页，点同意。之后 `~/.codex/auth.json` 会自动生成并**自动续期**，应用启动时自动读取。

> 两种方式的区别：`codex login` 带 refresh token，能自动续期；只贴 `access_token` 大约 8-10 天后过期，需要重新贴。

### 方式二：从源码构建

```bash
git clone https://github.com/cv-superding/codex-atomic.git
cd codex-atomic

# 1) 生成自包含服务入口（把 UI 内嵌进 server）
python build.py

# 2) 用 Bun 编译网关服务（需 Bun 1.3+）
bun build src/standalone.mjs --compile --target=bun \
  --windows-icon=icon.ico --outfile=src/gui-go/codex-atomic.exe

# 3) 用 Go 编译桌面启动器（把服务 embed 进单文件）
cd src/gui-go
go build -ldflags="-H windowsgui -s -w" -o "Codex Atomic.exe" .

# 4) 运行
./Codex Atomic.exe
```

依赖：Python 3、Bun 1.3+、Go 1.21+（Windows 还需 Edge 或 Chrome 用于弹出应用窗口）。

---

## 🚀 快速上手

1. 确保已 `codex login`（见上）。
2. 双击 `Codex Atomic.exe`，弹出独立应用窗口。
3. 窗口里能看到：
   - 顶部：账号状态、额度进度条（5h / 7d）
   - 中间：协议开关、速度档位、Base URL、模型列表
   - 底部：**「一键配置到 Codex」** 按钮
4. 点 **「追加模型到 Codex」**（推荐，不会影响你已有的 magpie / 其他上游）：把 Atomic 的模型**追加**进当前 `model_catalog_json` 指向的模型目录，原有模型一个不动。
   - 如果不用 magpie，也可以点 **「接管桌面端」**：把默认 provider 改成 Codex Atomic（会覆盖原 provider，自动备份）。
   - 点错了？点 **「恢复原配置」** 一键还原。
5. 无论哪种方式，都会同时生成 `~/.codex/atomic.config.toml`（CLI 专用 profile）。
6. **重启 ChatGPT 桌面端 / Codex**，模型下拉框里就能看到追加的 `(Atomic)` 条目。
5. 之后在任意终端：

```bash
codex -p atomic
# 或一次性执行
codex exec -p atomic "帮我写个快速排序"
```

### 接到其他客户端

- **Base URL**：`http://127.0.0.1:14336/v1`
- **API Key**：窗口里显示（形如 `cae_...`）
- **模型 ID**：`gpt-6.2-sol` / `gpt-6.2-astra` / `gpt-6.1-sol` / `gpt-6-luna` 等

客户端里按 OpenAI 兼容接口配置即可。Anthropic 客户端用 `/v1/messages`，Chat 客户端用 `/v1/chat/completions`。

### 代理

国内直连 `codex-cloud-backend.chatgpt.com` 不通，需要本地代理。程序启动时会自动检测失效代理并切到 `http://127.0.0.1:7897`。如果你用的是别的端口，设置环境变量 `CODEX_ATOMIC_PROXY=http://你的代理:端口` 即可覆盖，无需重新构建。

---

## 🧠 原理

简单说，它不是普通中转站，而是一个**协议翻译器 + 线程编排器**：

```
你的 Agent (Responses / Chat / Anthropic)
        ↓ 标准 API 请求
本地网关（本程序）
        ↓ 翻译成 gRPC 风格调用
Codex Cloud aeon_child 线程服务
   ThreadService/Prewarm   → 开一个云端线程
   ThreadService/Attach    → 建立 NDJSON 流
   ThreadService/AddUserMessage → 投递消息
        ↓ NDJSON 流
本地网关翻译回 SSE / Anthropic 事件
        ↓
你的 Agent 收到标准响应
```

关键点：
- **虚拟 baseURL**：它对外声明 `https://codex-cloud-backend.chatgpt.com/v1`，但 `loader.fetch` 根本不往那儿发普通请求——全部拦截并翻译成线程调用。
- **线程复用**：三张状态表（`standby` 预热线程 / `chains` 多轮链 / `convThreads` 会话前缀）保证多轮对话连贯、首字延迟低。
- **工具闭环**：云侧 `itemToolCall` → 本地执行 → `RespondServerRequest` 回传，云侧 turn 挂起等待；turn 过期则降级为无状态重放。
- **认证**：必须用 Codex CLI/Desktop 的 OAuth token（`client_id=app_EMoam...`）。浏览器网页 `/api/auth/session` 拿的 token（`client_id=app_X8zY...`）会被 401 拒绝。

---

## 📁 项目结构

```
codex-atomic/
├── src/
│   ├── server.mjs          # 网关服务（HTTP + UI + 一键配置）
│   ├── standalone.mjs      # build.py 生成的内嵌 UI 版本
│   ├── lib/
│   │   ├── constants.mjs   # 品牌、端口、模型清单、协议常量
│   │   ├── auth.mjs        # Codex CLI 凭据读取与刷新
│   │   ├── store.mjs       # 本地状态存储
│   │   ├── translator.mjs  # 协议转换
│   │   └── aeon-client.mjs # aeon_child RPC 客户端
│   ├── ui/index.html       # 控制台页面
│   └── gui-go/             # Go 桌面启动器（embed 服务 exe）
├── build.py                # 把 UI 内嵌进 server.mjs
├── make_chibi_icon.py      # 从 Q 版图生成各尺寸图标
├── icon.svg / icon.ico     # Q 版角色图标
└── README.md
```

---

## ⚙️ 配置说明

所有配置在窗口里可视化操作，无需手改文件：

| 选项 | 说明 |
|---|---|
| 启用/停用 | 开关本地网关 |
| 协议 | Responses / Chat / Anthropic，按需开启 |
| 速度档位 | 默认标准，可选 Fast / Flex |
| Base URL | 对外服务地址（默认 14336 端口） |
| 模型列表 | 勾选要暴露的模型 |
| 一键配置到 Codex | 写 `~/.codex/atomic.config.toml` |

状态文件：`~/.config/magpie/codex-atomic-state.json`（可用 `CODEX_ATOMIC_STATE_PATH` 覆盖）。

---

## ⚠️ 风险与免责声明

- 本项目依赖 Codex Cloud 的非公开接口，**随时可能因为官方更新而失效**。
- 使用官方校验宽松的"bug"获取模型访问，**不是官方支持的行为**。请遵守 OpenAI 服务条款，不要用于商业牟利或高频滥用。
- 本项目不存储、不上传你的任何对话内容或凭据。所有请求在本地翻译后直连 Codex Cloud。
- 作者不对账号封禁、额度异常或任何损失负责。**且用且珍惜。**

---

## 📄 License

MIT License. 详见 [LICENSE](LICENSE)。
