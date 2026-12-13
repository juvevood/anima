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

主动关怀默认至少间隔 45 分钟，每天最多 4 次。只有桌面活跃且允许提醒时才出现，安静时段、休息、持续专注和近期连续关闭提醒都会抑制关怀。其他通知和成功聊天会延后下次关怀。“聊一会儿”打开对话窗口，“安静陪我”暂停主动关怀一小时。暂停状态保存在当前后台进程中，服务重启会清除暂停。

间隔可设为 15 至 240 分钟，每日上限最多 12 次，设为 0 可以关闭这种问候。`reminders`、`quiet_start` 和 `quiet_end` 继续生效。每日计数通过本地记录恢复，服务重启后仍保留。

对话会关注具体处境和已保存的偏好，允许简短回应和安静陪伴。`share_memory` 和 `share_system_context` 分别控制向配置的模型共享记忆和系统观察，默认均关闭。开启前者会在聊天时发送保存的偏好与相关记忆。聊天自身的最近对话仍作为会话历史发送，可用 `anima chat-reset` 清空。主动通知的模型润色不发送聊天历史。模型不可用时，主动关怀仍使用本地文案。

Anima 的陪伴由本地规则、记忆和配置的模型共同实现。它不会从桌面活动推断你未表达的情绪，也不会要求回复或承诺始终在线。

可用构建产物运行隔离集成测试。

```sh
python3 tests/companion-integration.py /path/to/anima
```
