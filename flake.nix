{
  description = "Anima - native Wayland desktop companion";
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  inputs.rust-overlay.url = "github:oxalica/rust-overlay";
  outputs = {nixpkgs, rust-overlay, ...}: {
    packages = nixpkgs.lib.genAttrs ["x86_64-linux" "aarch64-linux"] (system: let
      pkgs = import nixpkgs {
        inherit system;
        overlays = [rust-overlay.overlays.default];
      };
      anima = pkgs.callPackage ./package.nix {};
    in {
      inherit anima;
      default = anima;
    });
    homeManagerModules.default = import ./default.nix;
  };
}
