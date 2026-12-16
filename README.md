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

### Weather

Set `amap.api_key` to an Amap Web Service key. Chat models with tool calling can answer “成都天气怎么样？” and follow-ups like “那明天呢？”. The model receives the city and weather report, not the Amap key.

To bypass the model, run `anima weather` or `anima weather 成都 --forecast`, or use `/天气` or `/天气 成都 预报` in chat.

Amap locates the public IP by default. A VPN or proxy can change the detected city. Pass a six-digit administrative code to skip IP lookup, e.g. `anima weather 330100` or `/天气 330100 预报`.
