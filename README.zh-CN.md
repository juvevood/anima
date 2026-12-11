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
