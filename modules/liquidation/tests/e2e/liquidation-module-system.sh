#!/usr/bin/env bash
# liquidation_module and the ledger, through a headless logoscore daemon: an auction of collateral
# that ends short and leaves bad debt, a debt auction that two bidders cover for new protocol
# tokens, settling the rest with surplus, and a surplus auction that is paid for with protocol
# tokens and closed before all of it is sold; also what is refused before sending. Every step is
# checked on chain with `spel inspect`, against what the module's preview said.
#
# Runs like liquidation-module.sh, whose header says how, and takes the same variables. The price
# is twice that suite's, so that the collateral is worth a good half of the debt. No position
# notices: the stablecoin judges them by its redemption price.
#
# Programs: token twap_oracle stablecoin liquidation
set -euo pipefail

e2e_lib="$(dirname "${BASH_SOURCE[0]}")/../../../../e2e/lib"
source "$e2e_lib/common.sh"
source "$e2e_lib/logoscore.sh"
e2e_init cargo nix
source "$e2e_lib/liquidation.sh"
logoscore_init liquidation_module

run_id="e2els$(date +%s)"
source "$e2e_lib/system-auctions.sh"
liquidation_setup

echo "# Two loans at the borrowing limit"
borrow "$carol" "$carol_vault"
borrow "$dan" "$dan_vault"
transfer "$carol-stable" "$alice-stable" 900000000
transfer "$dan-stable" "$bob-stable" 800000000

logoscore_start "LIQUIDATION_PROGRAM_ID=$liquidation" \
  "LIQUIDATION_START_BLOCK=${LIQUIDATION_START_BLOCK:-1}"

payer_only="$(request '{feePayerId: $payer}')"
start_debt="$(request '{kind: "debt", feePayerId: $payer}')"
start_surplus="$(request '{kind: "surplus", feePayerId: $payer}')"

echo "# The ledger before any loss"
eventually "there is a ledger with both auctions" "true true 0 null null" \
  system '"\(.available) \(.auctionsAvailable) \(.badDebt) \(.debtAuction) \(.surplusAuction)"'
module_refused refused settle "$payer_only"
module_refused refused startAuction "$start_debt"
module_refused refused startAuction "$start_surplus"

end_short

echo "# A debt auction"
module_refused refused startAuction "$start_surplus"
bad_before="$(system .badDebt)"
step previewStartAuction startAuction "$start_debt"
debt_auction="$(value .auctionId)"
# Starting it settles first, with the fees that have accrued.
eventually "a lot of the bad debt is on auction" "$debt_auction open $DEBT_LOT" \
  system '.debtAuction | "\(.auctionId) \(.status) \(.left)"'
bad="$(system .badDebt)"
check "the rest stays bad debt: $bad" "bad <= bad_before - DEBT_LOT && bad > 0"
module_refused refused startAuction "$start_debt"
module_refused refused closeAuction \
  "$(request '{auctionId: $auction, feePayerId: $payer}' --arg auction "$debt_auction")"
alice_votes="$(balance "$run_id-alice-votes")"
bid "$debt_auction" "$alice-stable" "$run_id-alice-votes" 120000000
eventually "alice covers a part" 180000000 system .debtAuction.left
got=$(($(balance "$run_id-alice-votes") - alice_votes))
check "alice got new tokens, at least one for each stablecoin: $got" \
  "got >= 120000000 && got <= 480000000 && got >= $(value .suggestedMinimum)"
bob_before="$(balance "$bob-stable")"
bid "$debt_auction" "$bob-stable" "$run_id-bob-votes" 250000000
eventually "the debt is covered" "covered 0" system '.debtAuction | "\(.status) \(.left)"'
expect "bob paid for the rest only" "$bob-stable@token" .Holding.balance "$((bob_before - 180000000))"
minted="$(system .debtAuction.protocolTokensMinted)"
expect "every token that is new was minted here" "$votes@token" .Definition.total_supply \
  "$((VOTES_SUPPLY + minted))"
eventually "none of it is on auction any more" "0 $bad" system '"\(.debtOnAuction) \(.badDebt)"'

echo "# Settling"
# In place of years of fees.
transfer "$bob-stable" "$surplus" 500000000
eventually "the surplus has it" true system "(.surplus | tonumber) >= 500000000"
step previewSettle settle "$payer_only"
check "it settles all of the bad debt: $(value .settled)" "$(value .settled) == bad"
eventually "no bad debt is left" 0 system .badDebt

echo "# A surplus auction"
step previewStartAuction startAuction "$start_surplus"
surplus_auction="$(value .auctionId)"
eventually "a lot of the surplus is on auction" "$surplus_auction open $SURPLUS_LOT" \
  system '.surplusAuction | "\(.auctionId) \(.status) \(.left)"'
supply="$(read_chain "$votes@token" .Definition.total_supply)"
stable_before="$(balance "$alice-stable")"
bid "$surplus_auction" "$run_id-alice-votes" "$alice-stable" 60000000
eventually "the tokens are burned" "60000000" system .surplusAuction.protocolTokensBurned
expect "no one has them" "$votes@token" .Definition.total_supply "$((supply - 60000000))"
got=$(($(balance "$alice-stable") - stable_before))
check "alice got stablecoins, 30000000 or more: $got" \
  "got >= 30000000 && got >= $(value .suggestedMinimum)"
wait_secs=300 eventually "its last price has stood long enough" true system .surplusAuction.closable
module_refused preview_changed closeAuction "$(request '{auctionId: $auction, feePayerId: $payer,
  agreed: {auctionId: $dan}}' --arg auction "$surplus_auction")"
step previewCloseAuction closeAuction \
  "$(request '{auctionId: $auction, feePayerId: $payer}' --arg auction "$surplus_auction")"
eventually "the rest went back" "closed $((SURPLUS_LOT - got)) 0" \
  system '"\(.surplusAuction.status) \(.surplusAuction.returned) \(.surplusOnAuction)"'
eventually "every loan is still accounted for" "complete 0" \
  overview '"\(.coverage) \(.unread)"'

e2e_finish
