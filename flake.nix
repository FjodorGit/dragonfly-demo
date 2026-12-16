{
  description = "A Nix-flake-based Rust development environment";

  inputs = {
    nixpkgs.url = "github:nixos/nixpkgs/nixos-unstable";
    flake-parts.url = "github:hercules-ci/flake-parts";
    process-compose-flake.url = "github:Platonic-Systems/process-compose-flake";
    services-flake.url = "github:juspay/services-flake";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    inputs@{ flake-parts, ... }:
    flake-parts.lib.mkFlake { inherit inputs; } {
      imports = [ inputs.process-compose-flake.flakeModule ];

      systems = [
        "x86_64-linux"
        "aarch64-linux"
        "x86_64-darwin"
        "aarch64-darwin"
      ];

      perSystem =
        { config, system, ... }:
        let
          pkgs = import inputs.nixpkgs {
            inherit system;
            overlays = [ inputs.rust-overlay.overlays.default ];
          };

          rustToolchain = pkgs.rust-bin.stable.latest.default.override {
            extensions = [
              "clippy"
              "rust-src"
            ];
          };

          dbName = "dragonfly";
          services = config.process-compose.services.services;
          postgres = services.postgres.postgres;
        in
        {
          process-compose.services = {
            imports = [ inputs.services-flake.processComposeModules.default ];

            # Needed for `services -D` and `services down`
            cli.options = {
              no-server = false;
              port = 8079;
            };

            services.postgres.postgres = {
              enable = true;
              package = pkgs.postgresql_18;
              superuser = "postgres";
              initialDatabases = [ { name = dbName; } ];
            };
          };

          devShells.default = pkgs.mkShell {
            inputsFrom = [ services.outputs.devShell ];
            packages = with pkgs; [
              config.packages.services
              sqlx-cli
              rustToolchain
              openssl
              pkg-config
              deno
              pgcli
              # Local model server for development; Vulkan uses the GPU and is in the binary cache.
              ollama-vulkan
            ];
            env = {
              RUST_SRC_PATH = "${rustToolchain}/lib/rustlib/src/rust/library";
              DATABASE_URL = "postgres://${postgres.superuser}@${postgres.listen_addresses}:${toString postgres.port}/${dbName}";
              PAGER = "nvim -R -c 'set nowrap' -";
            };
          };

          formatter = pkgs.nixfmt;
        };
    };
}
