# magpie 插件 · Codex Atomic

把 codex-atomic 注册成 magpie 里的一个模型来源（provider id：`codex-atomic`）。
它本身不实现任何协议转换——真正的 Codex Cloud `aeon_child` 调用、线程预热、工具调用挂起都在 Rust 网关里，插件只做三件事：

1. 读取 `~/.config/magpie/codex-atomic-state.json`，拿到 base URL、caller key 和已勾选的模型；
2. 调 `pi.registerProvider("codex-atomic", …)`，协议声明为 `openai-responses`；
3. 网关没起来时按 `CODEX_ATOMIC_BIN` 拉一次后台进程（`--no-open`）。

## 安装

```bash
# 方式一：当作本地 pi 包
magpie plugin add /path/to/codex-atomic/magpie-plugin

# 方式二：拷进 magpie 的插件目录后重启
cp -r magpie-plugin ~/.config/magpie/plugins/codex-atomic
```

然后在 magpie 的模型选择里就能看到 `Codex Atomic · GPT-6.2-Sol` 这类条目。

## 环境变量

| 变量 | 作用 |
| --- | --- |
| `CODEX_ATOMIC_BIN` | `codex-atomic.exe` 的绝对路径，用于自动拉起网关 |
| `CODEX_ATOMIC_STATE_PATH` | 覆盖状态文件路径 |
| `CODEX_ATOMIC_PORT` | 覆盖端口（默认 14336） |
| `CODEX_ATOMIC_BASE_URL` | 直接指定上游 base URL，优先级最高 |
| `CODEX_ATOMIC_SERVICE_TIER` | 注入 `X-Codex-Service-Tier`，比如 `fast` |

## 说明

- 模型列表不会在插件里写死：你在 Codex Atomic 控制台勾选了哪些模型，magpie 里就出现哪些。
- 如果网关没启动、`CODEX_ATOMIC_BIN` 也没配，插件依然会注册成功——只是第一次请求会失败，先手动跑一次 `codex-atomic.exe` 即可。
- 反向依赖也仍然成立：codex-atomic 会读 magpie 的 `logins.json` 里的 Codex 登录态，两边共用同一份凭据。
