# Anima

English | [简体中文](README.zh-CN.md)

Anima is a native desktop companion for Linux Wayland, built with Rust and GPUI.

- System awareness, proactive reminders, and desktop notifications
- Text conversations, configurable personalities, and local memory
- Task feedback and desktop actions

## Nix

```sh
nix build github:juvevood/anima
nix run github:juvevood/anima -- companion-ui
```

## Home Manager

Add Anima to your flake inputs.

```nix
anima = {
  url = "github:juvevood/anima";
  inputs.nixpkgs.follows = "nixpkgs";
};
```

Include `inputs.anima.homeManagerModules.default` in your Home Manager imports.

The module provides a desktop launcher, notification and companion services, and Zsh task feedback.

See [DESIGN.md](DESIGN.md) for the architecture and configuration.

All settings live in `~/.config/anima/config.json`. Start from `config.example.json` and edit it as needed. With `XDG_CONFIG_HOME` set, the file lives at `$XDG_CONFIG_HOME/anima/config.json`.
