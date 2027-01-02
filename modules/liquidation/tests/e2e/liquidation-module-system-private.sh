#!/usr/bin/env bash
# Private accounts in the surplus and debt auctions, through liquidation_module in a headless
# logoscore daemon: one private account covers a part of bad debt for new protocol tokens, another
# pays protocol tokens for surplus. What each pays, gets and leaves is checked on chain and in the
# wallet, and that the transaction names the public accounts and not the bidder.
#
# Runs in RISC Zero dev mode like the other private suites; liquidation-module-private.sh says how
# to really prove. liquidation-module.sh says how to run it against a sequencer of your own.
#
# Programs: token twap_oracle stablecoin liquidation
set -euo pipefail

e2e_lib="$(dirname "${BASH_SOURCE[0]}")/../../../../e2e/lib"
source "$e2e_lib/common.sh"
source "$e2e_lib/logoscore.sh"
e2e_init --private cargo nix python3
source "$e2e_lib/liquidation.sh"
source "$e2e_lib/private-accounts.sh"
source "$e2e_lib/system-auctions.sh"
logoscore_init liquidation_module

run_id="e2elsp$(date +%s)"
liquidation_setup
for name in eve vera; do wallet account new private --label "$run_id-$name" >/dev/null; done
eve="$(id_of "$run_id-eve")" vera="$(id_of "$run_id-vera")"
bob_stable="$(id_of "$bob-stable")" bob_votes="$(id_of "$run_id-bob-votes")"

echo "# Two loans at the borrowing limit"
borrow "$carol" "$carol_vault"
borrow "$dan" "$dan_vault"
transfer "$carol-stable" "$alice-stable" 900000000
transfer "$dan-stable" "$bob-stable" 900000000

images="$(program_images token "$token" twap_oracle "$twap_oracle" stablecoin "$stablecoin" liquidation "$liquidation")" || exit 1
logoscore_start "LIQUIDATION_PROGRAM_ID=$liquidation" "LIQUIDATION_PROGRAM_IMAGES=$images" \
  "LIQUIDATION_START_BLOCK=${LIQUIDATION_START_BLOCK:-1}"

# filled <name> <private id> <asset> <from> <amount>: a private account that can bid.
filled() {
  proven "$1 can hold $3" prepareHolding \
    "$(request '{accountId: $id, asset: $asset, feePayerId: $payer}' --arg id "$2" --arg asset "$3")"
  proven "$1 gets $5" moveTokens \
    "$(request '{fromId: $from, toId: $id, asset: $asset, amount: $amount, feePayerId: $payer}' \
      --arg from "$4" --arg id "$2" --arg asset "$3" --arg amount "$5")"
  eventually "$1 holds them" "$5" held "$2" "$3"
  proven "$1 gets money for the fee" moveTokens \
    "$(request '{fromId: $payer, toId: $id, asset: "native", amount: "100000000", feePayerId: $payer}' \
      --arg id "$2")"
  eventually "$1 holds it" 100000000 held "$2" native
}
# private_bid <name> <auction> <private id> <to> <change to> <pay>: it pays its own fee.
private_bid() {
  local asked
  asked="$(request '{auctionId: $auction, bidderId: $from, collateralToId: $to, changeToId: $change,
    pay: $pay, feePayerId: $from}' --arg auction "$2" --arg from "$3" --arg to "$4" \
    --arg change "$5" --arg pay "$6")"
  preview="$(module_call previewBid "$asked")"
  proven "$1 bids $6" placeBid \
    "json:$(jq -c --arg minimum "$(value .suggestedMinimum)" '. + {minimumCollateral: $minimum}' <<<"${asked#json:}")"
}

end_short

echo "# A private bid for debt"
filled eve "$eve" stablecoins "$bob_stable" 120000000
step previewStartAuction startAuction "$(request '{kind: "debt", feePayerId: $payer}')"
debt_auction="$(value .auctionId)"
eventually "a debt auction is open" "$debt_auction open $DEBT_LOT" \
  system '.debtAuction | "\(.auctionId) \(.status) \(.left)"'
stable_before="$(balance "$bob-stable")"
private_bid eve "$debt_auction" "$eve" "$bob_votes" "$bob_stable" 120000000
eventually "eve covered a part" "$((DEBT_LOT - 120000000))" system .debtAuction.left
got="$(balance "$run_id-bob-votes")"
check "new tokens are where she said, at least one for each stablecoin: $got" \
  "got >= 120000000 && got >= $(value .suggestedMinimum)"
expect "they were minted for her bid" "$votes@token" .Definition.total_supply "$((VOTES_SUPPLY + got))"
expect "nothing came back" "$bob-stable@token" .Holding.balance "$stable_before"
eventually "eve has none left" 0 held "$eve" stablecoins
names_only "$transaction" "$eve" "$bob_votes" "$bob_stable"

echo "# A private bid for surplus"
filled vera "$vera" protocolTokens "$bob_votes" 60000000
bid "$debt_auction" "$bob-stable" "$run_id-bob-votes" 180000000
eventually "the debt is covered" covered system .debtAuction.status
# In place of years of fees.
transfer "$bob-stable" "$surplus" 450000000
eventually "the surplus has it" true system "(.surplus | tonumber) >= 450000000"
step previewSettle settle "$(request '{feePayerId: $payer}')"
eventually "no bad debt is left" 0 system .badDebt
step previewStartAuction startAuction "$(request '{kind: "surplus", feePayerId: $payer}')"
surplus_auction="$(value .auctionId)"
eventually "a surplus auction is open" "$surplus_auction open $SURPLUS_LOT" \
  system '.surplusAuction | "\(.auctionId) \(.status) \(.left)"'
supply="$(read_chain "$votes@token" .Definition.total_supply)"
stable_before="$(balance "$bob-stable")"
private_bid vera "$surplus_auction" "$vera" "$bob_stable" "$bob_votes" 60000000
eventually "her tokens are burned" 60000000 system .surplusAuction.protocolTokensBurned
expect "nobody has them" "$votes@token" .Definition.total_supply "$((supply - 60000000))"
got=$(($(balance "$bob-stable") - stable_before))
check "the stablecoins are where she said, 30000000 or more: $got" \
  "got >= 30000000 && got >= $(value .suggestedMinimum)"
eventually "and they left the auction" "$((SURPLUS_LOT - got))" system .surplusAuction.left
eventually "vera has none left" 0 held "$vera" protocolTokens
names_only "$transaction" "$vera" "$bob_votes" "$bob_stable"

e2e_finish
