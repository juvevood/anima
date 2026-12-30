# Anima

English | [简体中文](README.zh-CN.md)

Anima is a native desktop companion for Linux Wayland, built with Rust and GPUI.

- System awareness, proactive reminders, and desktop notifications
- Text conversations, configurable personalities, and local memory
- Task feedback and desktop actions

## Nix

```sh
nix build github:juvevood/anima
nix run github:juvevood/anima -- search
```

## Home Manager

`anima search` builds and refreshes its index in the background, including when the daemon is stopped. By default it searches readable files and directories under your home directory, `/home`, `/etc`, `/usr`, `/opt`, and `/var/log`, alongside applications and PATH commands. Hidden directories are included, with caches, build output, and `.git` skipped. Search matches names and paths. Directory symlinks are not traversed.

Configure `roots` and `exclude` arrays in `~/.config/anima/search.json`, with support for `~` and `~/`. The `search` section in `config.json` takes precedence. Initial indexing publishes batches, and refreshes preserve existing results. Rebuilds run five minutes after each completed scan. Command results show executable paths without waiting for `whatis` lookups.

Add Anima to your flake inputs.

```nix
anima = {
  url = "github:juvevood/anima";
};
```

Include `inputs.anima.homeManagerModules.default` in your Home Manager imports.

The module provides the Super+F global search binding, notification and companion services, and Zsh task feedback.

See [DESIGN.md](DESIGN.md) for the architecture and configuration.

All settings live in `~/.config/anima/config.json`. Start from `config.example.json` and edit it as needed. With `XDG_CONFIG_HOME` set, the file lives at `$XDG_CONFIG_HOME/anima/config.json`.

### Weather

Set `amap.api_key` to an Amap Web Service key. Chat models with tool calling can answer “成都天气怎么样？” and follow-ups like “那明天呢？”. The model receives the city and weather report, not the Amap key.

To bypass the model, run `anima weather` or `anima weather 成都 --forecast`, or use `/天气` or `/天气 成都 预报` in chat.

Set `amap.city_adcode` to a six-digit code (e.g. `"510100"` for Chengdu) to pin the default city. Manual queries otherwise use public IP location. Naming another city only overrides that query.

With `amap.weather_reminders` and `persona.reminders` enabled, the daemon checks the pinned city at startup and hourly. It checks Amap conditions and recent National Meteorological Center warnings for the city and its districts. No pinned city means no polling. Notices respect quiet hours and suppress repeat risks for six hours. The public feed can be delayed or incomplete; keep official alerts enabled.

### Codex approvals

Register `/absolute/path/to/anima codex-approve` as a synchronous command hook for
`PermissionRequest` matching `Bash` in `~/.codex/hooks.json`. Review trust in Codex with `/hooks`.
Anima keeps notifications with action buttons open, including D-Bus notifications
and Codex approvals. Codex can still terminate the hook at its configured timeout. Each native card shows the working
directory and command. Allow and deny apply to one request. Dismissal, terminal
handoff, multiline or oversized commands, and an inactive
or locked logind session leave the decision to Codex. This hook is independent
of the `codex-notify` turn completion handler.
