#!/usr/bin/env bash
# One collateral auction through `spel` and the wallet only: borrow, go unhealthy, liquidate, two
# partial bids by different bidders, a last bid cut at the debt, and the owner's claim. Every
# balance is read back from the chain. Also a liquidation that the chain itself refuses, because
# the owner repaid before it landed, and a configuration that is refused because a program in it can
# be replaced.
#
# e2e/run.sh starts a local sequencer and runs every suite against it. To run this one against
# a local sequencer of your own, with `spel`, the LEZ `wallet`, jq and cargo on PATH, at the
# versions e2e/README.md names:
#
#   FEE_PAYER=<funded public account> LEE_WALLET_HOME_DIR=<wallet> e2e/suites/liquidation.sh
#
# <PROGRAM>_PROGRAM reuses a deployed program instead of deploying target/guest/<program>.bin.
# The stablecoin and the liquidation program must be fresh: each is initialized once, and their
# headers sign it. e2e/lib/liquidation.sh has the test parameters: a position goes unhealthy in
# about 3 minutes, and the suite takes about 20.
#
# Programs: token twap_oracle stablecoin liquidation
set -euo pipefail

source "$(dirname "${BASH_SOURCE[0]}")/../lib/common.sh"
e2e_init cargo
source "$(dirname "${BASH_SOURCE[0]}")/../lib/liquidation.sh"

run_id="e2el$(date +%s)"

# "Set once" is worth nothing if a program can be replaced: with one mutable header of the two, the
# script refuses before it sends anything.
before_configuring() {
  local mutable
  echo "  deploying the liquidation program again, mutable..."
  mutable="$(spel_ deploy "$(program_binary liquidation)" --fee-payer "$FEE_PAYER" --no-save \
    2>"$log")" || { cat "$log" >&2; exit 1; }
  configure "REFUSED: configure a liquidation program that can be replaced" 1 \
    "$stablecoin" "$mutable"
  because "LIQUIDATION_PROGRAM_ID $mutable is mutable"
  configure "REFUSED: configure a stablecoin that can be replaced" 1 "$mutable" "$liquidation"
  because "STABLECOIN_PROGRAM_ID $mutable is mutable"
  expect "the engine is not configured" "$engine@stablecoin" 'keys[0]' Engine
}
liquidation_setup
expect "the engine is configured" "$engine@stablecoin" 'keys[0]' LiquidatableEngine

echo "# Two loans at the borrowing limit"
borrow "$carol" "$carol_vault"
borrow "$dan" "$dan_vault"
expect "dan's vault holds his collateral" "$dan_vault@token" .Holding.balance "$COLLATERAL"
expect "dan holds what he borrowed" "$dan-stable@token" .Holding.balance "$DEBT"

echo "# REFUSED: a healthy position"
liquidate_args "$dan_id" "$dan_vault"
position_before="$(read_chain "$dan@stablecoin" .Position)"
send "REFUSED: liquidate dan while he is healthy" 2 "${args[@]}" "${message[@]}"
because "Position is not undercollateralized"
expect "dan's vault is untouched" "$dan_vault@token" .Holding.balance "$COLLATERAL"

# The wallet simulated that one and never sent it. So also let the chain decide: sign carol's
# liquidation while it is valid, and submit it after she has repaid.
transfer "$carol-stable" "$alice-stable" 800000000
transfer "$dan-stable" "$bob-stable" 300000000
liquidate_args "$carol_id" "$carol_vault"
once_unhealthy "the keeper signs carol's liquidation once she is unhealthy" \
  "${args[@]}" --export "$work/late.json" "${message[@]}"
tx "carol repays 100000000 first" 0 --program stablecoin send --root "$carol" --signer "$carol" \
  --signer "$carol-stable" --no-auto-actors --actor "$engine@stablecoin" --actor "$clock" \
  --actor "$definition@token" --actor "$surplus@token" --actor "$carol-stable@token" -- \
  repay-debt --stablecoin-holding "$carol-stable" --maximum-amount 100000000
position_after="$(read_chain "$carol@stablecoin" .Position)"
keeper_before="$(read_chain "$keeper@native" .balance)"
run "REFUSED by the chain: the keeper's liquidation lands after the repayment" 2 \
  spel_ submit "$work/late.json"
because "it reverted"
sed -n 's/^Fee charged: /      charged /p' "$log"
keeper_after="$(read_chain "$keeper@native" .balance)"
check "the keeper paid for it: $keeper_before -> $keeper_after" "keeper_after < keeper_before"
expect "carol's position is untouched" "$carol@stablecoin" '.Position | tostring' \
  "$(jq -c . <<<"$position_after")"
expect "carol's vault is untouched" "$carol_vault@token" .Holding.balance "$COLLATERAL"
expect "the keeper has no reward" "$reward@token" .Holding.balance 0

echo "# Liquidation"
expect "nobody touched dan's position" "$dan@stablecoin" '.Position | tostring' \
  "$(jq -c . <<<"$position_before")"
liquidate_args "$dan_id" "$dan_vault"
once_unhealthy "the keeper liquidates dan" "${args[@]}" "${message[@]}"
expect "dan has no collateral in his position" "$dan@stablecoin" .Position.collateral_amount 0
expect "dan owes nothing" "$dan@stablecoin" .Position.normalized_debt_amount 0
expect "dan's vault is empty" "$dan_vault@token" .Holding.balance 0
check_auction
expect "the keeper has 5 % of the collateral" "$reward@token" .Holding.balance \
  "$((COLLATERAL / 20))"
check "the debt to cover is the loan and its fees: $debt" "debt > DEBT && debt < DEBT + 1000000"
supply="$(read_chain "$definition@token" .Definition.total_supply)"

echo "# Bids"
# The least that 1 unit of discount below the starting price would give.
minimum() { awk -v pay="$1" -v price="$price" 'BEGIN { printf "%d", pay * price / 1e27 }'; }
bid_args "$alice-stable" 400000000 "$(minimum 400000000)" "$alice" "$alice-stable"
tx "alice bids 400000000" 0 "${args[@]}" "${message[@]}"
check_auction
first="$(balance "$alice")" first_discount="$(discount 400000000 "$(balance "$alice")")"
check "alice got all that was sold: $first" "first == sold && covered == 400000000"

bid_args "$bob-stable" 300000000 "$(minimum 300000000)" "$bob" "$bob-stable"
tx "bob bids 300000000" 0 "${args[@]}" "${message[@]}"
check_auction
second="$(balance "$bob")" second_discount="$(discount 300000000 "$(balance "$bob")")"
check "bob got the rest of what was sold: $second" \
  "first + second == sold && covered == 700000000"
check "discounts, in 0.01 %: $first_discount, then $second_discount" \
  "200 <= first_discount && first_discount < second_discount && second_discount <= 1000"

send "REFUSED: the owner claims while the auction runs" 2 --program liquidation send \
  --root "$dan" --signer "$dan" --no-auto-actors --actor "$auction@liquidation" \
  --actor "$auction@token" --actor "$dan@token" -- claim --auction "$auction" --to "$dan"
because "this auction is still running"

left=$((debt - covered))
bid_args "$alice-stable" 400000000 0 "$alice" "$alice-stable"
tx "alice offers 400000000 for the last $left" 0 "${args[@]}" "${message[@]}"
check_auction
check "the debt is covered: $covered" "covered == debt && shortfall == 0"
expect "alice paid only what was left" "$alice-stable@token" .Holding.balance \
  "$((800000000 - 400000000 - left))"
expect "alice has the collateral of both bids" "$alice@token" .Holding.balance "$((sold - second))"
expect "bob has spent his stablecoin" "$bob-stable@token" .Holding.balance 0
expect "the payments were burned" "$definition@token" .Definition.total_supply "$((supply - debt))"

echo "# Claim"
rest="$lot"
dan_before="$(balance "$dan")"
tx "dan claims the $rest left" 0 --program liquidation send --root "$dan" --signer "$dan" \
  --no-auto-actors --actor "$auction@liquidation" --actor "$auction@token" --actor "$dan@token" \
  -- claim --auction "$auction" --to "$dan"
check_auction
expect "dan has it" "$dan@token" .Holding.balance "$((dan_before + rest))"
check "the auction is empty" "lot == 0 && claimed == rest"

echo "# Totals"
total=0
for account in "$carol" "$dan" "$alice" "$bob" "$reward" "$carol_vault" "$dan_vault" "$auction"; do
  held="$(balance "$account")"
  echo "  collateral $held in $account"
  total=$((total + held))
done
check "all the collateral is there: $total" "total == COLLATERAL_SUPPLY"
total=0
for account in "$carol-stable" "$dan-stable" "$alice-stable" "$bob-stable" "$surplus" "$proceeds" \
  "$stablecoin"; do
  held="$(balance "$account")"
  echo "  stablecoin $held in $account"
  total=$((total + held))
done
expect "all the stablecoin is there: $total" "$definition@token" .Definition.total_supply "$total"

e2e_finish
