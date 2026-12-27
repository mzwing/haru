{
  pkgs,
  lib,
  ...
}: {
  languages = {
    nix.enable = true;
    shell.enable = true;
    rust = {
      enable = true;
      channel = "nightly";
      components = [
        "rustc"
        "cargo"
        "clippy"
        "rustfmt"
        "rust-analyzer"
        "rust-src"
      ];
      # vello_cpu (fearless_simd) hits llvm.x86.sse2.psrl.w which panics under cranelift
      cranelift.enable = false;
      mold.enable = pkgs.stdenv.hostPlatform.isLinux;
    };
  };

  git-hooks.hooks = {
    alejandra = {
      enable = true;
      excludes = ["^Cargo\\.nix$"];
    };
    statix = {
      enable = true;
      excludes = ["^Cargo\\.nix$"];
      settings.ignore = ["Cargo.nix"];
    };
    deadnix = {
      enable = true;
      excludes = ["^Cargo\\.nix$"];
    };
    rustfmt.enable = true;
    clippy.enable = true;
  };

  packages = with pkgs;
    [
      actionlint
      alejandra
      cargo-nextest
      cargo-pretty
      cargo-zigbuild
      crate2nix
      deadnix
      python3
      sccache
      statix
      tailwindcss_4
    ]
    ++ lib.optionals stdenv.hostPlatform.isLinux [
      libxkbcommon
      pkg-config
      vulkan-loader
      wayland
      libx11
      libxcursor
      libxi
      libxrandr
    ];

  files = let
    mcpServers.devenv = {
      command = "devenv";
      args = ["mcp"];
    };
  in {
    ".mcp.json".json = {inherit mcpServers;};
    ".agents/plugins/devenv/plugin.json".json.name = "devenv";
    ".agents/plugins/devenv/mcp_config.json".json = {inherit mcpServers;};
  };

  enterTest = ''
    rustc --version
    cargo --version
    cargo nextest --version
    cargo-zigbuild --version
    tailwindcss --help >/dev/null
    python3 --version
    sccache --version
    which cargo-pretty
    crate2nix --version
    rustfmt --version
    clippy-driver --version
    rust-analyzer --version
    alejandra --version
    statix --help >/dev/null
    deadnix --version
    actionlint -version
  '';
}
