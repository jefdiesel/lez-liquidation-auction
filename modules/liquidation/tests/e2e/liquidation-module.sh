#!/usr/bin/env bash
# liquidation_module through a headless logoscore daemon: it finds two loans by reading the chain's
# blocks, liquidates one as soon as it can, bids twice, the second time for more than the debt
# left, and claims the rest for the owner; also what it refuses before sending. Every step is
# checked on chain with `spel inspect`, against what the module's preview said.
#
# e2e/run.sh starts a local sequencer and runs every suite against it. To run this one against a
# sequencer of your own, with `spel`, the LEZ `wallet`, jq, cargo and nix on PATH:
#
#   FEE_PAYER=<funded public account> LEE_WALLET_HOME_DIR=<wallet> \
#     modules/liquidation/tests/e2e/liquidation-module.sh
#
# <PROGRAM>_PROGRAM reuses a deployed program instead of deploying target/guest/<program>.bin.
# The stablecoin and the liquidation program must be fresh: each is initialized once, and their
# headers sign it. LIQUIDATION_START_BLOCK (default 1) is where the module starts to read: on a
# long chain, a block from just before the run. e2e/lib/liquidation.sh has the test parameters: a
# position goes unhealthy in about 3 minutes. e2e/lib/logoscore.sh lists the rest.
#
# Programs: token twap_oracle stablecoin liquidation
set -euo pipefail

e2e_lib="$(dirname "${BASH_SOURCE[0]}")/../../../../e2e/lib"
source "$e2e_lib/common.sh"
source "$e2e_lib/logoscore.sh"
e2e_init cargo nix
source "$e2e_lib/liquidation.sh"
logoscore_init liquidation_module

run_id="e2elm$(date +%s)"
liquidation_setup

echo "# Two loans at the borrowing limit"
borrow "$carol" "$carol_vault"
borrow "$dan" "$dan_vault"
transfer "$carol-stable" "$alice-stable" 800000000
transfer "$dan-stable" "$bob-stable" 700000000

logoscore_start "LIQUIDATION_PROGRAM_ID=$liquidation" \
  "LIQUIDATION_START_BLOCK=${LIQUIDATION_START_BLOCK:-1}"

# request <jq object filter> [jq args...]: a request map as logosctl passes one.
request() {
  local filter="$1"
  shift
  echo "json:$(jq -cn --arg payer "$payer" --arg dan "$dan_id" --arg reward "$(id_of "$reward")" \
    --arg auction "$auction" "$@" "$filter")"
}
# overview <jq filter>: a value of the overview, after reading the blocks since the last one.
overview() {
  module_call sync 'json:{}' >/dev/null
  module_call overview | jq -r ".result | $1"
}
# agreed <request> <jq object filter>: the request with what the user saw, out of the last preview.
agreed() {
  echo "json:$(jq -c --argjson preview "$preview" '$preview.result as $p | . + {agreed: '"$2"'}' \
    <<<"${1#json:}")"
}
# value <jq filter>: a value of the last preview.
value() { jq -r ".result | $1" <<<"$preview"; }

echo "# What the module finds"
out="$(module_call deployment)" || true
if [ "$(jq -r .result.deployment.houseId <<<"$out")" = "$house" ]; then
  pass "deployment"
else
  echo "$out" >"$log"
  fail "deployment"
fi
eventually "every loan is listed" "2 complete 0" \
  overview '"\(.loans | length) \(.coverage) \(.unlistedDebt)"'

echo "# Liquidation"
liquidation_request="$(request '{positionId: $dan, rewardToId: $reward, feePayerId: $payer}')"
# The position may go unhealthy between the preview and here: only the owner can repay it.
preview="$(module_call previewLiquidate "$liquidation_request")"
if [ "$(value .accepted)" = false ]; then
  [ "$(value '.refusals[0].code')" = position_healthy ] && pass "the preview refuses a healthy one" \
    || { echo "$preview" >"$log"; fail "the preview refuses a healthy one"; }
fi
wait_secs=900 eventually "dan can be liquidated" true \
  overview '.loans[] | select(.positionId == "'"$dan_id"'") | .liquidatable'
preview="$(module_call previewLiquidate "$liquidation_request")"
check "the preview has a fee: $(value .fee.expected)" "$(value '.fee.expected // 0') > 0"
module_refused fee_rose liquidate "$(agreed "$liquidation_request" '{maximumFee: "1"}')"
module_refused preview_changed liquidate \
  "$(agreed "$liquidation_request" '{auctionId: $p.auctionId, reward: "\($p.reward)0"}')"
module_send liquidate "$(agreed "$liquidation_request" \
  '{auctionId: $p.auctionId, reward: $p.reward, maximumFee: $p.fee.maximum}')"
eventually "the auction is listed" "$auction open" overview '.auctions[0] | "\(.auctionId) \(.status)"'
check_auction
expect "the collateral seized is the preview's" "$auction@liquidation" .Auction.collateral_seized \
  "$(value .collateralSeized)"
expect "the reward is the preview's" "$reward@token" .Holding.balance "$(value .reward)"

echo "# Bids"
# bid_request <bidder> <pay> [<minimum>]
bid_request() {
  request '{auctionId: $auction, bidderId: $bidder, pay: $pay, collateralToId: $to,
      feePayerId: $payer} + if $minimum == "" then {} else {minimumCollateral: $minimum} end' \
    --arg bidder "$(id_of "$1-stable")" --arg to "$(id_of "$1")" --arg pay "$2" \
    --arg minimum "${3:-}"
}
module_refused minimum_missing placeBid "$(bid_request "$alice" 400000000)"
module_refused refused placeBid "$(bid_request "$alice" 400000000 "$COLLATERAL")"
preview="$(module_call previewBid "$(bid_request "$alice" 400000000)")"
minimum="$(value .suggestedMinimum)"
module_send placeBid "$(agreed "$(bid_request "$alice" 400000000 "$minimum")" \
  '{maximumFee: $p.fee.maximum}')"
eventually "alice's bid covers 400000000" 400000000 overview '.auctions[0].debtCovered'
check_auction
first="$(balance "$alice")"
check "alice got at least the preview's minimum: $first" "first >= minimum && first == sold"

left=$((debt - covered))
preview="$(module_call previewBid "$(bid_request "$bob" 700000000)")"
check "the change is the preview's: $(value .change)" "$(value .change) == 700000000 - left"
module_send placeBid "$(bid_request "$bob" 700000000 "$(value .suggestedMinimum)")"
eventually "the auction is over" claimable overview '.auctions[0].status'
expect "bob got his change" "$bob-stable@token" .Holding.balance "$((700000000 - left))"

echo "# Claim"
claim_request="$(request '{auctionId: $auction, toId: $dan, feePayerId: $payer}')"
preview="$(module_call previewClaim "$claim_request")"
dan_before="$(balance "$dan")"
module_send claimCollateral "$(agreed "$claim_request" \
  '{auctionId: $p.auctionId, collateral: $p.collateral, maximumFee: $p.fee.maximum}')"
eventually "nothing is left" finished overview '.auctions[0].status'
expect "dan has the preview's rest" "$dan@token" .Holding.balance \
  "$((dan_before + $(value .collateral)))"
module_refused refused claimCollateral "$claim_request"
module_refused auction_not_found previewClaim "$(request '{auctionId: $dan, toId: $dan}')"

e2e_finish
