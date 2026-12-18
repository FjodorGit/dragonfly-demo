# The server's own config with dragonfly added, so ~/.dotfiles stays untouched.
# Evaluated on the server; see deploy.sh.
{
  inputs = {
    host.url = "path:/home/fjk/.dotfiles";
    dragonfly.url = "path:/home/fjk/Projects/dragonfly";
  };

  outputs =
    { host, dragonfly, ... }:
    {
      nixosConfigurations.server = host.nixosConfigurations.server.extendModules {
        modules = [
          dragonfly.nixosModules.default
          {
            services.dragonfly = {
              enable = true;
              domain = "dragonfly.fjodor.dev";
            };
          }
        ];
      };
    };
}
