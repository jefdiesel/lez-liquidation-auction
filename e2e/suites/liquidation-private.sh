#!/usr/bin/env bash
# A private bid on a collateral auction, through `spel` and the wallet only: the bidder pays from a
# private stablecoin holding and names public holdings for the collateral and the change. It makes
# the last bid, so it gets change.
#
# Runs in RISC Zero dev mode like the other private suites. With E2E_REAL_PROOFS=1 and
# RISC0_DEV_MODE=0, and a sequencer started the same way, every private call is really proven: 5
# proofs, each about 5 minutes on an M4 (set STEP_TIMEOUT to match). Each proof is a step whose
# name starts with "PROOF".
#
# e2e/run.sh starts a local sequencer and runs every suite against it. To run this one against
# a local sequencer of your own, with `spel`, the LEZ `wallet`, jq and cargo on PATH, at the
# versions e2e/README.md names:
#
#   RISC0_DEV_MODE=1 FEE_PAYER=<funded public account> LEE_WALLET_HOME_DIR=<wallet> \
#     e2e/suites/liquidation-private.sh
#
# e2e/suites/liquidation.sh says which programs must be fresh, e2e/lib/liquidation.sh has the test
# parameters.
#
# Programs: token twap_oracle stablecoin liquidation
set -euo pipefail

source "$(dirname "${BASH_SOURCE[0]}")/../lib/common.sh"
e2e_init --private cargo
source "$(dirname "${BASH_SOURCE[0]}")/../lib/liquidation.sh"

run_id="e2elp$(date +%s)"
liquidation_setup
wallet account new private --label "$run_id-eve" >/dev/null
eve="$run_id-eve"

# proven <description> <command...>: a step that proves, and how long it took.
proven() {
  local description="$1" started=$SECONDS
  shift
  "$@"
  echo "      $description took $((SECONDS - started)) s"
}

echo "# Two loans at the borrowing limit"
borrow "$carol" "$carol_vault"
borrow "$dan" "$dan_vault"
transfer "$carol-stable" "$bob-stable" 700000000
transfer "$dan-stable" "$alice-stable" 500000000

echo "# A private bidder with 500000000"
proven "PROOF 1, the fee budget" fund_private "$eve"
proven "PROOF 2, the holding" send_private "eve initializes her private holding" 0 \
  --program token send --root "$eve" --signer "$eve" --actor "$definition@token" -- \
  initialize-holding --definition "$definition"
proven "PROOF 3, the credit" send_private "alice sends eve 500000000" 0 --fee-payer "$eve" \
  --program token send --root "$alice-stable" --signer "$alice-stable" --recover "$eve" -- \
  transfer --to "$eve" --amount 500000000
proven "PROOF 4, receiving it" receive "eve receives it" 0 "$eve" "$token"
expect "eve holds 500000000" "$eve@token" .Holding.balance 500000000

echo "# Liquidation, and a public bid"
liquidate_args "$dan_id" "$dan_vault"
once_unhealthy "the keeper liquidates dan" "${args[@]}" "${message[@]}"
check_auction
bid_args "$bob-stable" 700000000 0 "$bob" "$bob-stable"
tx "bob bids 700000000, and leaves less than eve holds" 0 "${args[@]}" "${message[@]}"
check_auction

echo "# The private bid"
held_before="$(balance "$alice")" change_before="$(balance "$alice-stable")"
sold_before="$sold" covered_before="$covered"
supply="$(read_chain "$definition@token" .Definition.total_supply)"
bid_args "$eve" 500000000 0 "$alice" "$alice-stable"
proven "PROOF 5, the bid" send_private "eve bids 500000000 from her private holding" 0 \
  "${args[@]}" "${message[@]}"
check_auction
paid=$((covered - covered_before)) bought=$((sold - sold_before))
check "eve covered the last $paid of the debt and bought $bought" \
  "covered == debt && paid < 500000000 && bought > 0"
expect "eve's private holding is empty" "$eve@token" .Holding.balance 0
expect "the collateral is where she said" "$alice@token" .Holding.balance \
  "$((held_before + bought))"
expect "so is the change" "$alice-stable@token" .Holding.balance \
  "$((change_before + 500000000 - paid))"
expect "her payment was burned" "$definition@token" .Definition.total_supply "$((supply - paid))"
echo "  discount, in 0.01 %: $(discount "$paid" "$bought")"

e2e_finish
