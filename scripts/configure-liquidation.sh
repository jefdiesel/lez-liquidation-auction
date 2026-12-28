#!/usr/bin/env bash
#
# configure-liquidation.sh
# ------------------------
# Name the stablecoin's liquidation program and its ratio (`ConfigureLiquidation`), after checking
# on chain that neither program can be replaced.
#
# The engine takes this once and nothing in the programs can change it. That holds only while the
# code stays what it is: whoever has the key of a mutable header can upload another program at the
# same address, and take the collateral of every position that is under the ratio. So this refuses
# unless both headers are immutable. `spel program-info <address>` shows a header, `spel finalize`
# makes one immutable. Borrowers should look at both themselves, and at the token program's.
#
# Required (base58 account ids, or wallet labels for the accounts):
#   STABLECOIN_PROGRAM_ID     the initialized stablecoin
#   LIQUIDATION_PROGRAM_ID    the initialized liquidation program
#   STABLECOIN_ADMIN          the engine's admin; signs
#   LIQUIDATION_RATIO         27-decimal fixed point, above 1.0 and below the borrowing ratio
# Optional:
#   FEE_PAYER                 funded public wallet account; defaults to STABLECOIN_ADMIN
#
# Needs `spel`, `cargo` and `jq` on PATH, and LEE_WALLET_HOME_DIR for a wallet with the admin's key.
# Exits as `spel send` does: 0 configured, 2 refused by the engine; 1 when a check here fails.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."

die() { echo "configure-liquidation: $*" >&2; exit 1; }

for name in STABLECOIN_PROGRAM_ID LIQUIDATION_PROGRAM_ID STABLECOIN_ADMIN LIQUIDATION_RATIO; do
  [ -n "${!name:-}" ] || die "$name is required"
done
for tool in spel cargo jq; do
  command -v "$tool" >/dev/null || die "missing '$tool' on PATH"
done

for name in STABLECOIN_PROGRAM_ID LIQUIDATION_PROGRAM_ID; do
  info="$(spel program-info "${!name}" --format json)" || die "cannot read the header of $name ${!name}"
  case "$(jq -r .immutable <<<"$info")" in
    true) echo "$name ${!name} is immutable" >&2 ;;
    false) die "$name ${!name} is mutable: its key could replace the program after the configuration" ;;
    *) die "$name ${!name}: no 'immutable' in what spel reports" ;;
  esac
done

# pda <crate> <example> <name> <args...>
pda() {
  cargo run -q -p "$1" --example "$2" -- "${@:4}" | awk -v name="$3" '$1 == name { print $2 }'
}
engine="$(pda stablecoin_program stablecoin_pdas engine "$STABLECOIN_PROGRAM_ID")"
house="$(pda liquidation_program liquidation_pdas house "$LIQUIDATION_PROGRAM_ID")"
[ -n "$engine" ] && [ -n "$house" ] || die "cannot derive the engine's and the house's accounts"

exec spel --idl artifacts/stablecoin-idl.json --program "$STABLECOIN_PROGRAM_ID" \
  --fee-payer "${FEE_PAYER:-$STABLECOIN_ADMIN}" send --root "$STABLECOIN_ADMIN" \
  --signer "$STABLECOIN_ADMIN" --no-auto-actors --actor "$engine@$STABLECOIN_PROGRAM_ID" -- \
  configure-liquidation --liquidation-account-id "$house" \
  --liquidation-program-id "$LIQUIDATION_PROGRAM_ID" --liquidation-ratio "$LIQUIDATION_RATIO"
