{
  description = "tridi: point cloud, mesh and STEP viewer, with file manager thumbnails";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  # nix profile install github:rccnroll/tridi    (one user, no rebuild)
  # or, in a NixOS configuration with this flake as the input `tridi`:
  #   environment.systemPackages = [ tridi.packages.x86_64-linux.default ];
  outputs =
    { self, nixpkgs }:
    let
      system = "x86_64-linux";
      pkgs = nixpkgs.legacyPackages.${system};
    in
    {
      packages.${system} = {
        tridi = pkgs.callPackage ./packaging/nix/package.nix { };
        default = self.packages.${system}.tridi;
      };
      overlays.default = final: _prev: { tridi = final.callPackage ./packaging/nix/package.nix { }; };
    };
}
