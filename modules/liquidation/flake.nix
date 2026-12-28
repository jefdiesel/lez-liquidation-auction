{
  description = "Logos liquidation core module — risky positions, collateral auctions and public transactions for LEZ 0.4";

  inputs = {
    logos-module-builder.url = "github:logos-co/logos-module-builder/0.3.3";
    # Same lez_core rev as the repo-root flake (0.8.1 plus PR #90); see there for the rationale.
    lez_core.url = "github:logos-blockchain/logos-execution-zone-module?rev=c4a403de2e8a9eb5b02e51890090b636740956d3";

    # The repo-root flake supplies the liquidation_ffi crate. liquidation_ffi is a Cargo
    # workspace member (it path-depends on liquidation_core / stablecoin_core under programs/*), so it can only be built with the whole
    # workspace as source — which the root flake does via `self`. Reference the
    # root flake here and pull liquidation_ffi from it, so this module builds standalone
    # (module_path=modules/liquidation) under the release CI's `nix build .#lgx-portable`.
    lez_programs.url = "path:../..";
  };

  outputs = inputs@{ logos-module-builder, lez_programs, ... }:
    logos-module-builder.lib.mkLogosModule {
      src = ./.;
      configFile = ./metadata.json;
      flakeInputs = inputs;
      externalLibInputs = {
        liquidation_ffi = { input = lez_programs; packages.default = "liquidation_ffi"; };
      };
    };
}
