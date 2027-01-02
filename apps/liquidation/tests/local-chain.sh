#!/usr/bin/env bash
# A local chain with the real programs, loans and other people, for the app's journeys: a
# standalone LEZ sequencer in RISC Zero dev mode with a stablecoin, its liquidation program, and
# for each app under test ("a b c") a wallet of its own.
#
#     LEZ_DIR=<logos-execution-zone> WORK_DIR=<empty folder> \
#       apps/liquidation/tests/local-chain.sh a b c
#
# Needs what e2e/README.md lists. It leaves the sequencer running and writes, in WORK_DIR:
#   basecamp.env    the variables to start Basecamp with
#   accounts.json   who is who, for journeys.mjs
#   state.sh        for local-chain-act.sh, which acts as the others and stops the sequencer
#
# For each app: `own` is its loan. `early`, `late`, `big` and `spare` are loans of others, and `rival` bids
# and liquidates. `whale` is a loan far above the line. All but that one can be liquidated some
# minutes after the start. Amounts have 17 digits, as tokens with many decimals have.
#
# BLOCK_SECONDS (default 15) is the time between blocks once all is set up, and
# MAXIMUM_PRICE_AGE_MS how old the collateral's price may be. With FAR_PORT the app reads the chain
# through far-node.mjs on that port.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
apps=("${@:-a}")
# shellcheck source=../../../e2e/lib/chain.sh
. "$REPO_ROOT/e2e/lib/chain.sh"
# shellcheck source=../../../e2e/lib/common.sh
. "$REPO_ROOT/e2e/lib/common.sh"
# shellcheck source=../../../e2e/lib/liquidation.sh
. "$REPO_ROOT/e2e/lib/liquidation.sh"
[ -z "${PRICE_AGE_MS:-}" ] || MAXIMUM_PRICE_AGE_MS="$PRICE_AGE_MS"
UNIT=100000000
DEBT_CEILING=$((1000000000000 * UNIT))
COLLATERAL_SUPPLY=$((10000000000 * UNIT))
DEBT=$((100000000 * UNIT))
COLLATERAL=$((DEBT * 3 / 2 + 100 * UNIT))

chain_init
# Quick blocks while everything is set up.
jq '.block_create_timeout = "4s"' "$SEQ_TEMPLATE" >"$WORK_DIR/local.json"
SEQ_TEMPLATE="$WORK_DIR/local.json"
chain_start
main_wallet="$LEE_WALLET_HOME_DIR"
work="$WORK_DIR/spel" log="$WORK_DIR/spel/last.log" passed=0 failed=0 step_timeout=300
wallet_fee_payer="Public/$FEE_PAYER"
mkdir -p "$work"
run_id=lq
start_block="$(wallet chain-info current-block-id 2>/dev/null | grep -oE '[0-9]+' | tail -1)"
liquidation_setup

# fund <account> <amount> [its first key]: a new account of another wallet is paid with that key.
fund() {
  local to=(--to "$1")
  [ $# -lt 3 ] || to=(--to-initial-key "$3")
  run "fund $1" 0 wallet auth-transfer send --from "$wallet_fee_payer" "${to[@]}" --amount "$2"
}
key_of() { wallet account get --account-id "$1" --keys | sed -n 's/^initial key //p'; }
# Makes an account in the open wallet and prints its id.
make() { wallet account new public --label "$1" >/dev/null; id_of "$1"; }
app_wallet() { export LEE_WALLET_HOME_DIR="$WORK_DIR/app-$1"; }
others() { export LEE_WALLET_HOME_DIR="$main_wallet"; }

echo "# Accounts"
make whale >/dev/null && make whale-stable >/dev/null
for app in "${apps[@]}"; do
  for name in early late big spare; do
    make "$app-$name" >/dev/null
    make "$app-$name-stable" >/dev/null
  done
  for name in rival rival-stable rival-pay; do make "$app-$name" >/dev/null; done
  mkdir -p "$WORK_DIR/app-$app"
  cp "$main_wallet/wallet_config.json" "$WORK_DIR/app-$app/"
  app_wallet "$app"
  for name in pay pay-short own own-stable chest; do make "$name" >/dev/null; done
  pay="$(id_of pay)" short="$(id_of pay-short)" pay_key="$(key_of pay)" short_key="$(key_of pay-short)"
  others
  fund "Public/$pay" 5000000000 "$pay_key"
  fund "Public/$short" 20000000 "$short_key"
  fund "$app-rival-pay" 20000000000
done
[ "$failed" = 0 ] || { echo "the setup failed" >&2; exit 1; }

# The pay account of each app's others pays for its loans, so that they are made side by side.
# loan <name> <collateral> <debt>
loan() {
  local COLLATERAL="$2" DEBT="$3" vault
  vault="$(field position_vault "$(example stablecoin_pdas "$stablecoin" "$(id_of "$1")")")"
  borrow "$1" "$vault"
}
echo "# The whale, who supplies the stablecoin"
holding whale collateral "$usdc"
holding whale-stable stablecoin "$definition"
transfer "$carol" whale $((COLLATERAL * 40))
loan whale $((COLLATERAL * 40)) $((DEBT * 16))

setup_app() {
  local app="$1" name own chest purse
  FEE_PAYER="$(id_of "$app-rival-pay")" log="$work/$app.log" failed=0
  for name in early late big spare rival; do
    holding "$app-$name" collateral "$usdc"
    holding "$app-$name-stable" stablecoin "$definition"
  done
  app_wallet "$app"
  own="$(id_of own)" chest="$(id_of chest)" purse="$(id_of own-stable)" FEE_PAYER="$(id_of pay)"
  holding "$own" collateral "$usdc"
  holding "$chest" collateral "$usdc"
  holding "$purse" stablecoin "$definition"
  others
  [ "$failed" = 0 ]
}
in_turn() { for app in "${apps[@]}"; do "$1" "$app" & pids+=($!); done; }
finish_all() {
  local pid
  for pid in "${pids[@]}"; do wait "$pid" || { echo "a part of the setup failed" >&2; exit 1; }; done
  pids=()
}
pids=()
in_turn setup_app
finish_all
for app in "${apps[@]}"; do
  app_wallet "$app"; own="$(id_of own)" purse="$(id_of own-stable)"; others
  for name in early late big spare; do transfer "$carol" "$app-$name" "$COLLATERAL"; done
  transfer "$carol" "$own" $((COLLATERAL + 5))
  transfer whale-stable "$purse" $((DEBT * 2))
  transfer whale-stable "$app-rival-stable" $((DEBT * 2))
done
open_loans() {
  local app="$1" name
  FEE_PAYER="$(id_of "$app-rival-pay")" log="$work/$app.log" failed=0
  for name in early late big spare; do loan "$app-$name" "$COLLATERAL" "$DEBT"; done
  app_wallet "$app"
  FEE_PAYER="$(id_of pay)"
  loan own "$COLLATERAL" "$DEBT"
  others
  [ "$failed" = 0 ]
}
in_turn open_loans
finish_all
[ "$failed" = 0 ] || { echo "the setup failed" >&2; exit 1; }

{
  declare -p SEQUENCER_BIN SEQUENCER_PORT SEQUENCER_METRICS_PORT REPO_ROOT PATH examples token twap_oracle \
    stablecoin liquidation clock engine definition surplus usdc source observations feed house admin WINDOW_MS PRICE_Q64
} >"$WORK_DIR/state.sh"
# Until now this chain only made quick blocks.
echo "$SEQ_PID" >"$WORK_DIR/sequencer.pid"
trap - EXIT
WORK_DIR="$WORK_DIR" "$REPO_ROOT/apps/liquidation/tests/local-chain-act.sh" block-seconds "${BLOCK_SECONDS:-15}"

{
  for app in "${apps[@]}"; do
    app_wallet "$app"
    for name in pay pay-short own own-stable chest; do echo "$app $name $(id_of $name)"; done
    others
    for name in early late big spare rival rival-stable rival-pay; do echo "$app $name $(id_of "$app-$name")"; done
  done
  echo "all whale $(id_of whale)"
} | jq -Rn '[inputs / " "] | reduce .[] as [$app, $name, $id] ({}; .[$app][$name] = $id)' >"$WORK_DIR/accounts.json"
if [ -n "${FAR_PORT:-}" ]; then
  setsid nohup node "$REPO_ROOT/apps/liquidation/tests/far-node.mjs" "$FAR_PORT" "$SEQUENCER_PORT" "$WORK_DIR/far.json" \
    >"$WORK_DIR/logs/far-node.log" 2>&1 </dev/null &
  echo $! >"$WORK_DIR/far.pid"
fi
images="$(program_images token "$token" twap_oracle "$twap_oracle" stablecoin "$stablecoin" liquidation "$liquidation")" || exit 1
cat >"$WORK_DIR/basecamp.env" <<ENV
LIQUIDATION_PROGRAM_ID=$liquidation
LIQUIDATION_PROGRAM_IMAGES=$images
LIQUIDATION_START_BLOCK=${start_block:-1}
LIQUIDATION_SEQUENCER_RPC_URL=http://127.0.0.1:${FAR_PORT:-$SEQUENCER_PORT}
RISC0_DEV_MODE=1
ENV
echo "TOKEN_PROGRAM_ID=$token" >"$WORK_DIR/journeys.env"
echo ready >"$WORK_DIR/status"
chain_log "Ready: LEE_WALLET_HOME_DIR=$WORK_DIR/app-<${apps[*]}>, password $LEE_WALLET_PASSWORD"
