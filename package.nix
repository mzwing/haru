{
  lib,
  pkgs,
}: let
  version = (lib.importTOML ./Cargo.toml).workspace.package.version;
  workspaceCrates = builtins.attrNames cargoNix.workspaceMembers;
  crateSrc = name: let
    crateDir = ./crates + "/${name}";
  in
    lib.fileset.toSource {
      root = crateDir;
      fileset = lib.fileset.unions [
        (crateDir + "/Cargo.toml")
        (crateDir + "/src")
        (lib.fileset.maybeMissing (crateDir + "/assets"))
      ];
    };
  cargoNix = import ./Cargo.nix {
    inherit pkgs;
    defaultCrateOverrides =
      pkgs.defaultCrateOverrides
      // lib.genAttrs workspaceCrates (
        name: _: {
          RUSTC_BOOTSTRAP = 1;
          src = crateSrc name;
        }
      );
  };
in
  cargoNix.workspaceMembers.haru.build.overrideAttrs (old: {
    name = "haru-${version}";

    # buildRustCrate's split "lib" output and the binary reference each other, a cycle Nix rejects
    outputs = ["out"];
    outputDev = ["out"];
    installPhase = ''
      runHook preInstall
      mkdir -p $out/bin
      cp -rP target/bin/* $out/bin/
      runHook postInstall
    '';

    doInstallCheck = true;
    installCheckPhase = ''
      runHook preInstallCheck
      $out/bin/haru --version | grep -F "${version}"
      $out/bin/haru --help >/dev/null
      runHook postInstallCheck
    '';

    meta =
      old.meta
      // {
        description = "A tiny cat living in your terminal.";
        homepage = "https://github.com/mzwing/haru";
        license = lib.licenses.mit;
        mainProgram = "haru";
        platforms = [
          "x86_64-linux"
          "aarch64-linux"
          "aarch64-darwin"
        ];
      };
  })
