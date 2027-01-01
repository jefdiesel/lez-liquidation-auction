#!/usr/bin/env bash
# The liquidator bot (modules/liquidation/bot) and the ledger, over liquidation_module and a headless
# logoscore daemon. An auction of collateral ends short. The bot starts the debt auction, covers it
# in two bids once the price is good enough, leaves the crumbs of new fees alone, settles when there
# is surplus, starts the surplus auction, buys up to its limit, and closes the auction on the rest.
# What it did is checked on chain.
#
# Runs like liquidation-module.sh, whose header says how, and needs python3 too.
#
# Programs: token twap_oracle stablecoin liquidation
set -euo pipefail

e2e_lib="$(dirname "${BASH_SOURCE[0]}")/../../../../e2e/lib"
source "$e2e_lib/common.sh"
source "$e2e_lib/logoscore.sh"
e2e_init cargo nix python3
source "$e2e_lib/liquidation.sh"
source "$e2e_lib/system-auctions.sh"
logoscore_init liquidation_module

bot_pid=
stop_bot() {
  [ -z "$bot_pid" ] || { kill "$bot_pid" 2>/dev/null || true; wait "$bot_pid" 2>/dev/null || true; }
  bot_pid=
}
trap 'code=$?; stop_bot; logoscore_exit $code' EXIT

run_id="e2elbs$(date +%s)"
liquidation_setup

echo "# Two loans at the borrowing limit"
borrow "$carol" "$carol_vault"
borrow "$dan" "$dan_vault"
transfer "$carol-stable" "$alice-stable" 900000000
transfer "$dan-stable" "$bob-stable" 900000000

logoscore_start "LIQUIDATION_PROGRAM_ID=$liquidation" \
  "LIQUIDATION_START_BLOCK=${LIQUIDATION_START_BLOCK:-1}"

end_short

# The keeper pays for the bot, so that it and this suite don't take each other's nonces. A protocol
# token is worth 0.6 here: a debt auction is good from its third price, 2.25 tokens, and a surplus
# auction from its second, 1 token.
jq -n --arg payer "$(id_of "$keeper")" --arg bidder "$(id_of "$bob-stable")" \
  --arg votes "$(id_of "$run_id-bob-votes")" '{payer: $payer, liquidate: false, keep_price: false,
    fee_per_transaction: "30000000", fee_per_day: "800000000", fee_token_value: "0.1", margin: "1000",
    bid_for_debt: true, bid_for_surplus: true, bidder: $bidder, protocol_account: $votes,
    protocol_token_value: "0.6", minimum_discount_percent: "20",
    pay_per_transaction: "200000000", pay_per_day: "400000000", pay_in_total: "400000000",
    protocol_tokens_per_transaction: "50000000", protocol_tokens_per_day: "70000000",
    protocol_tokens_in_total: "70000000", keep_ledger: true, settle_at_least: "100000000",
    seconds_between_rounds: 3, patience_blocks: 2}' >"$work/bot.json"
bot_() {
  env HOME="$work" "$repo_root/modules/liquidation/bot/liquidation-bot" --config "$work/bot.json" \
    --state "$work/state-bot" --session "$work/session" --logosctl "$LOGOSCTL" "$@"
}
says() { if grep -qF -- "$2" "$log"; then pass "$1"; else fail "$1"; fi; }
done_() { grep -c "Done: $1" "$work/bot.log" || true; }

echo "# A dry run"
bot_ --once >"$log" 2>&1 || true
says "it would start a debt auction" "Would start a debt auction"
expect "and doesn't" "$ledger@liquidation" .Ledger.debt_on_auction 0

echo "# The bot covers the debt"
stable_before="$(balance "$bob-stable")"
env HOME="$work" "$repo_root/modules/liquidation/bot/liquidation-bot" --config "$work/bot.json" \
  --state "$work/state-bot" --session "$work/session" --logosctl "$LOGOSCTL" --send \
  >"$work/bot.log" 2>&1 &
bot_pid=$!
wait_secs=600 eventually "a debt auction is covered" "1 covered" \
  system '"\(.debtAuctions) \(.debtAuction.status)"'
eventually "it knows of both its bids" 2 done_ "bid"
minted="$(system .debtAuction.protocolTokensMinted)"
check "it waited for 2.25 tokens a stablecoin or more: $minted" \
  "minted >= DEBT_LOT / 100 * 225 && minted <= DEBT_LOT * 4"
expect "it has the new tokens" "$run_id-bob-votes@token" .Holding.balance "$minted"
expect "and paid one lot" "$bob-stable@token" .Holding.balance "$((stable_before - DEBT_LOT))"
bad="$(system .badDebt)"
sleep 20
check "less than a lot of bad debt is left alone: $bad" \
  "bad > 0 && bad < DEBT_LOT && $(system .badDebt) == bad"

echo "# The bot settles and sells the surplus"
# In place of years of fees: the bad debt, one lot over the threshold, and too little for a second.
transfer "$bob-stable" "$surplus" "$((bad + SURPLUS_THRESHOLD + SURPLUS_LOT + 10000000))"
stable_before="$(balance "$bob-stable")"
wait_secs=300 eventually "no bad debt is left" 0 system .badDebt
wait_secs=600 eventually "a surplus auction is over" "1 closed" \
  system '"\(.surplusAuctions) \(.surplusAuction.status)"'
eventually "it knows that it closed it" 1 done_ "close surplus auction"
stop_bot
expect "it paid what its limit allows, and no more" "$run_id-bob-votes@token" .Holding.balance \
  "$((minted - 70000000))"
expect "that is burned" "$votes@token" .Definition.total_supply "$((VOTES_SUPPLY + minted - 70000000))"
got=$(($(balance "$bob-stable") - stable_before))
check "for 1 token a stablecoin or less: $got" "got >= 70000000 && got <= 140000000"
eventually "the rest went back" "$((SURPLUS_LOT - got))" system .surplusAuction.returned
sed 's/^/      /' "$work/bot.log"
cp "$work/bot.log" "$log"
says "the limit is said" "No bids for surplus: the account has no protocol tokens, or a limit for bids is reached."
check "nothing reverted and nothing broke" "$(grep -cE 'Reverted|Traceback' "$work/bot.log" || true) == 0"

e2e_finish
