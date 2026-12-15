# Anima

[English](README.md) | 简体中文

面向 Linux Wayland 的原生桌面智能伙伴，使用 Rust 和 GPUI 开发。

- 系统状态感知、主动提醒与桌面通知
- 文字对话、可配置人格与本地记忆
- 任务反馈及桌面操作

## Nix

```sh
nix build github:juvevood/anima
nix run github:juvevood/anima -- companion-ui
```

## Home Manager

在 flake inputs 中加入：

```nix
anima = {
  url = "github:juvevood/anima";
  inputs.nixpkgs.follows = "nixpkgs";
};
```

将 `inputs.anima.homeManagerModules.default` 加入 Home Manager 的 imports。
模块提供桌面入口、通知服务、后台服务及 Zsh 任务反馈。

详细设计与配置参见 [DESIGN.zh-CN.md](DESIGN.zh-CN.md)。

全部配置统一保存在 `~/.config/anima/config.json`，可从仓库中的 `config.example.json` 复制后修改。设置 `XDG_CONFIG_HOME` 时，文件位于该目录下的 `anima/config.json`。

## 温柔的主动陪伴

在 `~/.config/anima/config.json` 的 `persona` 分区中合并以下设置，可以启用伴侣表达与主动关怀。其他配置可放在同一文件的 `llm`、`embedding`、`routines`、`automations` 和 `reminders` 分区。

```json
{
  "persona": {
    "personality": "lover",
    "interaction_mode": "companion",
    "affection_interval_minutes": 45,
    "affection_daily_limit": 4
  }
}
```

主动关怀默认至少间隔 45 分钟，每天最多 4 次。只有桌面活跃且允许提醒时才出现，安静时段、休息、持续专注和近期连续关闭提醒都会抑制关怀。成功聊天、问候和主动关怀会重新计算完整间隔；温度、休息等其他后台提醒只让关怀避开接下来的 5 分钟。“聊一会儿”打开对话窗口，“安静陪我”暂停主动关怀一小时。暂停状态保存在当前后台进程中，服务重启会清除暂停。

间隔可设为 15 至 240 分钟，每日上限最多 12 次，设为 0 可以关闭这种问候。`reminders`、`quiet_start` 和 `quiet_end` 继续生效。每日计数通过本地记录恢复，服务重启后仍保留。

对话会关注具体处境和已保存的偏好，允许简短回应和安静陪伴。`share_memory` 和 `share_system_context` 分别控制向配置的模型共享记忆和系统观察，默认均关闭。开启前者会在聊天时发送保存的偏好与相关记忆。聊天自身的最近对话仍作为会话历史发送，可用 `anima chat-reset` 清空。主动通知的模型润色不发送聊天历史。模型不可用时，主动关怀仍使用本地文案。

Anima 的陪伴由本地规则、记忆和配置的模型共同实现。它不会从桌面活动推断你未表达的情绪，也不会要求回复或承诺始终在线。

## 跟进任务与目标

在聊天窗口输入以下命令可以直接更新本地记忆，不调用模型。命令和回复不写入聊天历史。保存的偏好和目标仍会按共享设置用于后续对话。

- `/目标 整理发布清单`：保存一个待跟进目标。
- `/完成 整理发布清单`：按完整名称完成目标，停止跟进。
- `/记住 回顾时先说结论`：保存明确的偏好。

后台沿用桌面活跃采样和任务记录。到允许主动关怀的时机，先看最近两小时的最新任务结果，至少等待五分钟再跟进。按同名任务统计连续失败和重试成功，不推断失败原因。没有合适的结果时，再看保存至少一小时的最近未完成目标，以及今天累计活跃满一小时的记录。都没有时使用普通问候。不会因新增话题提高频率或绕过免打扰。当天已发出的同一结果、同一目标或活跃时间话题不会重复，重启后仍生效。

桌面问题不显示任务名或目标正文。点“接着聊”后，聊天窗口会在本地重新核对记录。首条回复时，向模型提供目标需开启 `share_memory`，提供活跃时间或任务结果摘要需开启 `share_system_context`，提供该话题中的任务名需要两者都开启。话题本身不写进会话历史；你发出的消息和模型回复仍按普通聊天保存。选题不读取屏幕、键盘输入或聊天历史。

`anima initiative` 预览本地候选问题，不发送通知，不检查当下是否允许打扰，也不标记已读。`anima context` 查看更详细的本地观察。更新 Home Manager 配置并重开 Zsh 后，白名单命令运行不足三秒也记录结果，但不弹窗。其他工具可用 `anima event 编辑器 started 构建`、`anima event 编辑器 failed 构建`、`anima event 编辑器 completed 构建` 上报同名任务。

## 桌面脉冲与主动判断

在 `companion` 模式下，以下四个 `persona` 开关默认开启，其他模式默认关闭。可分别设为 `false` 禁用。

- `desktop_presence`：Home Manager 的 `anima-presence.service` 在右下角显示随情绪变色的脉冲入口。点击展开对话，收起保留草稿。通知的脉冲也可直接打开紧凑对话。更改后重启该服务。
- `observe_apps`：每累计约一分钟桌面活动，尝试读取前台应用，只保存匹配的类别。半小时内类别多次切换时可以提议整理清单。该采样不保存标题，已有的系统上下文共享仍可能包含当前窗口标题。
- `project_context`：为 Zsh 和 `anima run` 的任务名增加当前目录末级名称。同名目录不是唯一项目标识。
- `daily_memory`：启动及换日时为过去七天中有记录的日期补写本地统计摘要，包含活跃时间、任务结果和聊天次数。可用 `anima memories` 管理记录，删除摘要前先关闭自动补写。

关怀还会跟进昨天失败且没有新结果的同名任务。开启 `adaptive_learning` 时，最近 14 天的明确反馈影响话题顺序，最近 7 天的关闭和暂停最多增加 30 分钟间隔。超时不算拒绝。开启 `model_decisions` 时，模型在通过本地打扰检查后可选择允许共享的话题、延迟两分钟或跳过本轮并暂停 15 分钟。模型不可用时沿用本地判断，不授予桌面操作权限。

可用构建产物运行隔离集成测试。

```sh
python3 tests/companion-integration.py /path/to/anima
```
