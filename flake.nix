{
  description = "Anima - native Wayland desktop companion";
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  outputs = {nixpkgs, ...}: {
    packages = nixpkgs.lib.genAttrs ["x86_64-linux" "aarch64-linux"] (system: let
      pkgs = nixpkgs.legacyPackages.${system};
      anima = pkgs.callPackage ./package.nix {};
    in {
      inherit anima;
      default = anima;
    });
    homeManagerModules.default = import ./default.nix;
  };
}
