{pkgs, lib, ...}: let
  anima = pkgs.callPackage ./package.nix {};
in {
  home.packages = [anima];
  xdg.desktopEntries.anima = {
    name = "Anima";
    exec = "${anima}/bin/anima companion-ui";
    icon = "${./assets/anima.svg}";
    terminal = false;
    categories = ["Utility"];
  };
  programs.zed-editor.userTasks = [
    { label = "Anima: Cargo build"; command = "anima"; args = ["run" "cargo" "build"]; }
    { label = "Anima: Cargo test"; command = "anima"; args = ["run" "cargo" "test"]; }
    { label = "Anima: npm test"; command = "anima"; args = ["run" "npm" "test"]; }
  ];
  programs.zsh.initContent = lib.mkAfter ''
    autoload -Uz add-zsh-hook
    _anima_task_start() {
      typeset -g _anima_task="" _anima_started=$SECONDS
      local -a words
      words=(''${(z)1})
      case "$words[1]:$words[2]" in
        cargo:build|cargo:test|cargo:check|cargo:clippy|nix:build|nix:develop|nixos-rebuild:*|home-manager:switch|home-manager:build|make:*|cmake:--build|pytest:*|npm:test|npm:run|pnpm:test|pnpm:run|bun:test|bun:run|go:build|go:test|mvn:*|gradle:*)
          case "$words[1]" in
            make|pytest|mvn|gradle|nixos-rebuild) _anima_task="$words[1]" ;;
            *) _anima_task="$words[1] $words[2]" ;;
          esac
          ;;
      esac
      return 0
    }
    _anima_task_end() {
      local task_exit_code=$?
      if [[ -n "$_anima_task" ]]; then
        local elapsed=$((SECONDS - _anima_started))
        "${anima}/bin/anima" task-result "$_anima_task" "$task_exit_code" "$elapsed" </dev/null >/dev/null 2>&1 &!
        _anima_task=""
      fi
      return 0
    }
    add-zsh-hook preexec _anima_task_start
    add-zsh-hook precmd _anima_task_end
  '';
  systemd.user.services.anima-notifications = {
    Unit = {
      Description = "Anima notification server";
      PartOf = ["graphical-session.target"];
      After = ["graphical-session.target"];
    };
    Service = {
      Type = "dbus";
      BusName = "org.freedesktop.Notifications";
      ExecStart = "${anima}/bin/anima notifications";
      Restart = "on-failure";
      RestartSec = 3;
    };
    Install.WantedBy = ["graphical-session.target"];
  };
  xdg.dataFile."dbus-1/services/org.freedesktop.Notifications.service".text = ''
    [D-BUS Service]
    Name=org.freedesktop.Notifications
    Exec=${anima}/bin/anima notifications
    SystemdService=anima-notifications.service
  '';
  systemd.user.services.anima-presence = {
    Unit = {
      Description = "Anima desktop pulse";
      PartOf = ["graphical-session.target"];
      After = ["graphical-session.target"];
    };
    Service = {
      ExecStart = "${anima}/bin/anima presence";
      Restart = "on-failure";
      RestartSec = 5;
    };
    Install.WantedBy = ["graphical-session.target"];
  };
  systemd.user.services.anima = {
    Unit = {
      Description = "Anima desktop companion";
      PartOf = ["graphical-session.target"];
      After = ["graphical-session.target"];
    };
    Service = {
      ExecStart = "${anima}/bin/anima daemon";
      Restart = "on-failure";
      RestartSec = 5;
    };
    Install.WantedBy = ["graphical-session.target"];
  };
}
