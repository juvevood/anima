{pkgs, lib, rust-bin}:
let
  toolchain = rust-bin.stable."1.100.0".default;
  rustPlatform = pkgs.makeRustPlatform {
    cargo = toolchain;
    rustc = toolchain;
  };
in
rustPlatform.buildRustPackage {
  pname = "anima";
  version = "0.1.0";
  src = lib.cleanSource ./.;
  cargoLock.lockFile = ./Cargo.lock;
  nativeBuildInputs = [pkgs.pkg-config pkgs.makeWrapper];
  buildInputs = with pkgs; [wayland libxkbcommon fontconfig freetype openssl vulkan-loader];
  postFixup = ''
    wrapProgram $out/bin/anima --prefix PATH : ${lib.makeBinPath (with pkgs; [gtk3 wireplumber brightnessctl systemd curl pipewire libcanberra networkmanager coreutils ])} --set ANIMA_SOUND_DIR ${pkgs.sound-theme-freedesktop}/share/sounds/freedesktop/stereo --prefix LD_LIBRARY_PATH : ${lib.makeLibraryPath (with pkgs; [wayland libxkbcommon vulkan-loader libGL])}
  '';
}
