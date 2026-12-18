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
    inputs@{ self, flake-parts, ... }:
    flake-parts.lib.mkFlake { inherit inputs; } {
      imports = [ inputs.process-compose-flake.flakeModule ];

      flake.nixosModules.default = import ./deploy/module.nix self;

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

          inherit (pkgs) lib;
          rustPlatform = pkgs.makeRustPlatform {
            cargo = rustToolchain;
            rustc = rustToolchain;
          };
          webSource = lib.fileset.toSource {
            root = ./web;
            fileset = lib.fileset.difference ./web (
              lib.fileset.unions [
                (lib.fileset.maybeMissing ./web/node_modules)
                (lib.fileset.maybeMissing ./web/dist)
              ]
            );
          };
          # Fixed-output, so it may fetch; update the hash when deno.lock changes.
          webDeps = pkgs.stdenvNoCC.mkDerivation {
            name = "dragonfly-web-deps";
            src = lib.fileset.toSource {
              root = ./web;
              fileset = lib.fileset.unions [
                ./web/package.json
                ./web/deno.lock
              ];
            };
            nativeBuildInputs = [ pkgs.deno ];
            buildPhase = ''
              export HOME=$TMPDIR DENO_DIR=$TMPDIR/deno
              deno install --frozen
              rm -f node_modules/.deno/.setup-cache.bin
            '';
            installPhase = "cp -r node_modules $out";
            dontFixup = true;
            outputHashMode = "recursive";
            outputHash = "sha256-7OwmU7uHJzKFjf0PNJDQ0hsRZMNvKifcBpo/ANGweA4=";
          };
        in
        {
          packages = {
            default = config.packages.dragonfly;

            dragonfly = rustPlatform.buildRustPackage {
              pname = "dragonfly";
              version = "0.1.0";
              src = lib.fileset.toSource {
                root = ./.;
                fileset = lib.fileset.unions [
                  ./Cargo.toml
                  ./Cargo.lock
                  ./src
                  ./domain
                  ./migrations
                  ./.sqlx
                ];
              };
              cargoLock.lockFile = ./Cargo.lock;
              env.SQLX_OFFLINE = "true";
              nativeBuildInputs = [
                pkgs.pkg-config
                pkgs.removeReferencesTo
                rustPlatform.bindgenHook
              ];
              buildInputs = [ pkgs.aws-lc ];
              # Panic locations name the toolchain's sources, which would keep it in the closure.
              postFixup = "remove-references-to -t ${rustToolchain} $out/bin/dragonfly";
              doCheck = false;
            };

            web = pkgs.stdenvNoCC.mkDerivation {
              name = "dragonfly-web";
              src = webSource;
              nativeBuildInputs = [ pkgs.deno ];
              buildPhase = ''
                export HOME=$TMPDIR DENO_DIR=$TMPDIR/deno
                cp -r ${webDeps} node_modules
                chmod -R u+w node_modules
                patchShebangs node_modules
                deno task build
              '';
              installPhase = "cp -r dist $out";
            };
          };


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
