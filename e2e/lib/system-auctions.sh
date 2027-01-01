# shellcheck shell=bash
# shellcheck disable=SC2034,SC2154 # shared with lib/liquidation.sh and the suites
# What the suites of the surplus and debt auctions share: a protocol token, the terms of both
# auctions, calls of liquidation_module, and an auction of collateral that ends short. Source it
# after liquidation.sh, and before liquidation_setup.
PRICE_Q64=46116860184273879040
DEBT_LOT=300000000
SURPLUS_THRESHOLD=50000000
SURPLUS_LOT=200000000
VOTES_SUPPLY=1000

# The protocol token, which only the house may mint, and the terms of both auctions: a debt
# auction gives 1 token for a stablecoin, then 1.5 and so on up to 4; a surplus auction asks for 2,
# then 1, then 0.5. Each price stands for half a minute.
before_initializing() {
  local name
  for name in votes alice-votes bob-votes; do
    wallet account new public --label "$run_id-$name" >/dev/null
  done
  votes="$(id_of "$run_id-votes")"
  tx "create the protocol token, which only the house can mint" 0 --program token send \
    --root "$votes" --signer "$votes" --signer "$run_id-alice-votes" -- new-definition \
    --name VOTES --total-supply "$VOTES_SUPPLY" --mint-authority "$house" \
    --holding "$run_id-alice-votes"
  holding "$run_id-bob-votes" "the protocol token" "$votes"
  SYSTEM_ACTORS=(--actor "$votes@token")
  SYSTEM_AUCTIONS=(--protocol-token-definition-id "$votes"
    --surplus-threshold "$SURPLUS_THRESHOLD" --surplus-lot "$SURPLUS_LOT"
    --surplus-initial-price 2000000000000000000000000000
    --surplus-step-ratio 500000000000000000000000000 --surplus-step-milliseconds 30000
    --surplus-price-floor 500000000000000000000000000
    --debt-lot "$DEBT_LOT" --debt-initial-price 1000000000000000000000000000
    --debt-step-ratio 1500000000000000000000000000 --debt-step-milliseconds 30000
    --debt-price-cap 4000000000000000000000000000)
}
# request <jq object filter> [jq args...]: a request map as logosctl passes one.
request() {
  local filter="$1"
  shift
  echo "json:$(jq -cn --arg payer "$payer" --arg dan "$dan_id" --arg reward "$(id_of "$reward")" \
    "$@" "$filter")"
}
overview() {
  module_call sync 'json:{}' >/dev/null
  module_call overview | jq -r ".result | $1"
}
# system <jq filter>: a value of the ledger.
system() { module_call system | jq -r ".result.system | $1"; }
value() { jq -r ".result | $1" <<<"$preview"; }
# step <preview method> <method> <request>: previews it, and sends what the preview showed.
step() {
  preview="$(module_call "$1" "$3")"
  module_send "$2" "json:$(jq -c --argjson preview "$preview" '$preview.result as $p
    | . + {agreed: ({maximumFee: $p.fee.maximum}
        + if $p.auctionId then {auctionId: $p.auctionId} else {} end)}' <<<"${3#json:}")"
}
# bid <auction> <from> <to> <pay>: with the minimum the module suggests.
bid() {
  local asked
  asked="$(request '{auctionId: $auction, bidderId: $from, collateralToId: $to, pay: $pay,
    feePayerId: $payer}' --arg auction "$1" --arg from "$(id_of "$2")" --arg to "$(id_of "$3")" \
    --arg pay "$4")"
  preview="$(module_call previewBid "$asked")"
  module_send placeBid \
    "json:$(jq -c --arg minimum "$(value .suggestedMinimum)" '. + {minimumCollateral: $minimum}' <<<"${asked#json:}")"
}

# end_short: liquidates dan's loan once it can be, and sells its collateral to alice for too little.
end_short() {
  echo "# An auction that ends short"
  wait_secs=900 eventually "dan can be liquidated" true \
    overview '.loans[] | select(.positionId == "'"$dan_id"'") | .liquidatable'
  step previewLiquidate liquidate \
    "$(request '{positionId: $dan, rewardToId: $reward, feePayerId: $payer}')"
  eventually "the auction is listed" "$auction open" overview '.auctions[0] | "\(.auctionId) \(.status)"'
  bid "$auction" "$alice-stable" "$alice" 800000000
  eventually "all of the collateral is sold" finished overview '.auctions[0].status'
  read_auction
  check "it ended short by $shortfall, more than a lot" "shortfall > DEBT_LOT && covered + shortfall == debt"
  eventually "the shortfall is bad debt" "$shortfall" system .badDebt
  expect "the same on chain" "$ledger@liquidation" .Ledger.bad_debt "$shortfall"
}
