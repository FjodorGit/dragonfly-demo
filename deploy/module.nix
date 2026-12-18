self:
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.services.dragonfly;
  packages = self.packages.${pkgs.stdenv.hostPlatform.system};
  databaseUrl = "postgresql://dragonfly@localhost/dragonfly?host=/run/postgresql";
  service = {
    User = "dragonfly";
    Group = "dragonfly";
    EnvironmentFile = cfg.environmentFile;
    StateDirectory = "dragonfly";
    WorkingDirectory = "/var/lib/dragonfly";
    NoNewPrivileges = true;
    PrivateTmp = true;
    ProtectSystem = "strict";
    ProtectHome = true;
  };
  # Runs the CLI as the service does, e.g. `sudo dragonfly add <name>`.
  cli = pkgs.writeShellScriptBin "dragonfly" ''
    exec ${pkgs.systemd}/bin/systemd-run --quiet --pty --wait --collect \
      -p User=dragonfly -p EnvironmentFile=${cfg.environmentFile} \
      -p WorkingDirectory=/var/lib/dragonfly -E DATABASE_URL='${databaseUrl}' \
      ${packages.dragonfly}/bin/dragonfly "$@"
  '';
in
{
  options.services.dragonfly = {
    enable = lib.mkEnableOption "dragonfly";
    domain = lib.mkOption {
      type = lib.types.str;
      description = "Domain Caddy serves the primer on.";
    };
    port = lib.mkOption {
      type = lib.types.port;
      default = 8091;
    };
    schedule = lib.mkOption {
      type = lib.types.str;
      default = "00/4:15";
      description = "When `dragonfly run` starts, as a systemd calendar event.";
    };
    environmentFile = lib.mkOption {
      type = lib.types.str;
      default = "/etc/dragonfly/env";
      description = "OPENAI_API_KEY, DRAGONFLY_USER_AGENT and optionally DRAGONFLY_PING_URL.";
    };
    authFile = lib.mkOption {
      type = lib.types.str;
      default = "/etc/dragonfly/caddy.env";
      description = "DRAGONFLY_AUTH_USER and DRAGONFLY_AUTH_HASH (from `caddy hash-password`) for basic auth.";
    };
  };

  config = lib.mkIf cfg.enable {
    users.users.dragonfly = {
      isSystemUser = true;
      group = "dragonfly";
    };
    users.groups.dragonfly = { };

    environment.systemPackages = [ cli ];

    services.postgresql = {
      enable = true;
      package = pkgs.postgresql_18;
      ensureDatabases = [ "dragonfly" ];
      ensureUsers = [
        {
          name = "dragonfly";
          ensureDBOwnership = true;
        }
      ];
    };

    systemd.services.dragonfly-serve = {
      description = "dragonfly: serve the primer";
      wantedBy = [ "multi-user.target" ];
      requires = [ "postgresql.target" ];
      after = [
        "postgresql.target"
        "network-online.target"
      ];
      wants = [ "network-online.target" ];
      environment.DATABASE_URL = databaseUrl;
      serviceConfig = service // {
        ExecStart = "${packages.dragonfly}/bin/dragonfly serve --listen 127.0.0.1:${toString cfg.port} --web ${packages.web}";
        Restart = "on-failure";
      };
    };

    systemd.services.dragonfly-run = {
      description = "dragonfly: search, read and bring the primers up to date";
      requires = [ "postgresql.target" ];
      after = [
        "postgresql.target"
        "network-online.target"
      ];
      wants = [ "network-online.target" ];
      environment.DATABASE_URL = databaseUrl;
      serviceConfig = service // {
        Type = "oneshot";
        ExecStart = "${packages.dragonfly}/bin/dragonfly run";
        # A hung run is killed; the missing success ping then raises the alert.
        TimeoutStartSec = "3h";
        Nice = 10;
      };
    };

    systemd.timers.dragonfly-run = {
      wantedBy = [ "timers.target" ];
      timerConfig = {
        OnCalendar = cfg.schedule;
        Persistent = true;
        RandomizedDelaySec = "5m";
      };
    };

    services.caddy = {
      enable = true;
      virtualHosts.${cfg.domain}.extraConfig = ''
        basic_auth {
          {$DRAGONFLY_AUTH_USER} {$DRAGONFLY_AUTH_HASH}
        }
        encode zstd gzip
        # Store files all date from 1970, so their validators never change: never cache the page,
        # and keep the hashed bundles forever.
        header /assets/* Cache-Control "public, max-age=31536000, immutable"
        @page not path /assets/* /api/*
        header @page Cache-Control no-store
        reverse_proxy 127.0.0.1:${toString cfg.port}
      '';
    };
    systemd.services.caddy.serviceConfig.EnvironmentFile = [ cfg.authFile ];

    networking.firewall.allowedTCPPorts = [
      80
      443
    ];
  };
}
