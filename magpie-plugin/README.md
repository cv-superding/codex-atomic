# magpie 插件 · Codex Atomic

把 codex-atomic 注册成 magpie 里的一个模型来源（provider id：`codex-atomic`）。
它本身不实现任何协议转换——真正的 Codex Cloud `aeon_child` 调用、线程预热、工具调用挂起都在 Rust 网关里，插件只做三件事：

1. 读取 `~/.config/magpie/codex-atomic-state.json`，拿到 base URL、caller key 和已勾选的模型；
2. 调 `pi.registerProvider("codex-atomic", …)`，协议声明为 `anthropic-messages`（magpie 把 pi provider 的请求按 Anthropic Messages 送下来，网关的 `/v1/messages` 正好是这个形状）；
3. 网关没起来时按 `CODEX_ATOMIC_BIN` 拉一次后台进程（`--no-open`）。

## 安装

```bash
# 方式一：直接从 GitHub 装（推荐）
magpie plugin add github:cv-superding/codex-atomic

# 方式二：本地路径（改代码时用）
magpie plugin add /path/to/codex-atomic/magpie-plugin

magpie plugin list            # 应该出现：codex-atomic (Codex Atomic, 2 models)
```

装完还要把网关的 caller key 交给 magpie 一次（它按 API key 类型登记）：

```bash
magpie plugin login codex-atomic      # 粘贴 state 文件里 accounts[0].key（cae_ 开头）
```

之后重开 magpie（托盘图标退出再打开）让它把新 provider 装进正在跑的网关。

## 环境变量

| 变量 | 作用 |
| --- | --- |
| `CODEX_ATOMIC_BIN` | `codex-atomic.exe` 的绝对路径，用于自动拉起网关 |
| `CODEX_ATOMIC_STATE_PATH` | 覆盖状态文件路径 |
| `CODEX_ATOMIC_PORT` | 覆盖端口（默认 14336） |
| `CODEX_ATOMIC_BASE_URL` | 直接指定上游 base URL，优先级最高（会自动补 `/v1`） |
| `CODEX_ATOMIC_SERVICE_TIER` | 注入 `X-Codex-Service-Tier`，比如 `fast` |

## 实测记录（magpie 0.1.6012）

```text
$ magpie plugin add "F:\...\codex atomic\magpie-plugin"
  codex-atomic (Codex Atomic, 2 models)  not signed in · magpie plugin login codex-atomic
```

pi host 对插件的要求与坑：

- `pi.registerProvider(name, { name, baseUrl, api, apiKey, models, headers })`；
- `pi.registerCommand(name, { handler })`——字段名必须是 `handler`，写成 `run`/`execute` 会让整个插件加载失败（`must define handler()`）；
- 命令名不要带冒号（`codex-atomic:status` 会被拒绝），用 `codex-atomic-status`；
- 模型数组里的 `api: { id, url, npm }` 与 `baseUrl` 是给 pi 自己用的，magpie 列表里 `url` 可能显示为空，请求仍走 `baseUrl`。

## 说明

- 模型列表不会在插件里写死：你在 Codex Atomic 控制台勾选了哪些模型，magpie 里就出现哪些。
- 如果网关没启动、`CODEX_ATOMIC_BIN` 也没配，插件依然会注册成功——只是第一次请求会失败，先手动跑一次 `codex-atomic.exe` 即可。
- 反向依赖也仍然成立：codex-atomic 会读 magpie 的 `logins.json` 里的 Codex 登录态，两边共用同一份凭据。
