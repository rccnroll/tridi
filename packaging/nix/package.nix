# tridi for Nix, built from this checkout: the binary, its STEP helper
# against nixpkgs' OpenCASCADE, and the files the other packages install
# (thumbnailer entry, MIME types, .desktop, icons, man pages, completions).
# The flake at the repository root exposes it.
{
  lib,
  rustPlatform,
  opencascade-occt,
  libglvnd,
  wayland,
  libxkbcommon,
  installShellFiles,
}:

let
  root = ../..;
in
rustPlatform.buildRustPackage {
  pname = "tridi";
  version = (lib.importTOML (root + "/Cargo.toml")).workspace.package.version;

  # what the build reads, not target/ or the packages built next to it
  src = lib.fileset.toSource {
    inherit root;
    fileset = lib.fileset.unions [
      (root + "/Cargo.toml")
      (root + "/Cargo.lock")
      (root + "/crates")
      (root + "/share")
      (root + "/LICENSE-MIT")
      (root + "/LICENSE-APACHE")
    ];
  };
  cargoLock.lockFile = root + "/Cargo.lock";
  cargoBuildFlags = [ "-p" "tridi-cli" ];
  # the tests render on llvmpipe through EGL and read tests/data, neither
  # of which the build sandbox has; CI runs them
  doCheck = false;

  nativeBuildInputs = [ installShellFiles ];
  buildInputs = [ opencascade-occt ];
  # tridi-step's build.rs: OpenCASCADE outside /usr, its lib dir kept as the
  # helper's rpath
  env = {
    OCCT_INCLUDE_DIR = "${opencascade-occt}/include/opencascade";
    OCCT_LIB_DIR = "${opencascade-occt}/lib";
  };

  postInstall = ''
    $out/bin/tridi generate assets
    installManPage assets/*.1
    installShellCompletion --bash --name tridi assets/tridi.bash
    installShellCompletion --zsh assets/_tridi
    installShellCompletion --fish assets/tridi.fish
    install -Dm644 share/thumbnailers/tridi.thumbnailer -t $out/share/thumbnailers
    substituteInPlace $out/share/thumbnailers/tridi.thumbnailer --replace-fail /usr/bin/tridi $out/bin/tridi
    install -Dm644 share/mime/packages/tridi.xml -t $out/share/mime/packages
    install -Dm644 share/applications/io.github.rccnroll.tridi.desktop -t $out/share/applications
    install -Dm644 share/metainfo/io.github.rccnroll.tridi.metainfo.xml -t $out/share/metainfo
    cp -a share/icons $out/share/
  '';

  # GL/EGL, Wayland and xkbcommon are dlopened: where to find them
  postFixup = ''
    patchelf --add-rpath ${
      lib.makeLibraryPath [
        libglvnd
        wayland
        libxkbcommon
      ]
    } $out/bin/tridi
  '';

  meta = {
    description = "Point cloud, mesh and STEP viewer, with file manager thumbnails";
    homepage = "https://github.com/rccnroll/tridi";
    license = with lib.licenses; [
      mit
      asl20
    ];
    mainProgram = "tridi";
    platforms = [ "x86_64-linux" ];
  };
}
