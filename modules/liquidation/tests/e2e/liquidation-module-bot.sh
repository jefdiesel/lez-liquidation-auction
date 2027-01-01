#!/usr/bin/env bash
# The liquidator bot (modules/liquidation/bot) over liquidation_module and a headless logoscore
# daemon. Of three loans one goes bad. The bot brings a stale price back, is killed in the middle of
# a send and doesn't send twice, liquidates while a second bot does the same, bids up to its limit,
# and stops at its fee limit for the day. What it did is checked on chain.
#
# e2e/run.sh starts a local sequencer and runs every suite against it. To run this one against a
# sequencer of your own, with `spel`, the LEZ `wallet`, jq, cargo, nix and python3 on PATH:
#
#   FEE_PAYER=<funded public account> LEE_WALLET_HOME_DIR=<wallet> \
#     modules/liquidation/tests/e2e/liquidation-module-bot.sh
#
# The stablecoin and the liquidation program must be fresh, as for liquidation-module.sh.
# e2e/lib/liquidation.sh has the test parameters: a loan goes bad in about 3 minutes.
#
# Programs: token twap_oracle stablecoin liquidation
set -euo pipefail

e2e_lib="$(dirname "${BASH_SOURCE[0]}")/../../../../e2e/lib"
source "$e2e_lib/common.sh"
source "$e2e_lib/logoscore.sh"
e2e_init cargo nix python3
source "$e2e_lib/liquidation.sh"
logoscore_init liquidation_module

# The price counts for five minutes, and the setup alone takes longer: it is stale by then. A
# record every 32 seconds at most, and 128 seconds to publish after one: a few blocks.
MAXIMUM_PRICE_AGE_MS=300000
WINDOW_MS=65536000

bot="$repo_root/modules/liquidation/bot/liquidation-bot"
bots=()
stop_bots() {
  local pid
  for pid in ${bots[@]+"${bots[@]}"}; do kill "$pid" 2>/dev/null || true; done
  for pid in ${bots[@]+"${bots[@]}"}; do wait "$pid" 2>/dev/null || true; done
  bots=()
}
trap 'code=$?; stop_bots; logoscore_exit $code' EXIT

run_id="e2elb$(date +%s)"
liquidation_setup

echo "# Three loans, of which dan's goes bad"
alice_vault="$(field position_vault "$(example stablecoin_pdas "$stablecoin" "$(id_of "$alice")")")"
transfer "$carol" "$alice" 1700000000
borrow "$dan" "$dan_vault"
COLLATERAL=1600000000 borrow "$carol" "$carol_vault"
COLLATERAL=1700000000 borrow "$alice" "$alice_vault"

logoscore_start "LIQUIDATION_PROGRAM_ID=$liquidation" \
  "LIQUIDATION_START_BLOCK=${LIQUIDATION_START_BLOCK:-1}" "LIQUIDATION_PRICE_WINDOW_MS=$WINDOW_MS"
keeper_id="$(id_of "$keeper")"
reward_id="$(id_of "$reward")"

# settings <name> <payer> [<jq object filter>]: writes a bot's settings.
settings() {
  jq -n --arg payer "$2" --arg reward "$reward_id" --arg bidder "$(id_of "$alice-stable")" \
    --arg to "$(id_of "$alice")" '{payer: $payer, reward_to: $reward, fee_per_transaction: "30000000",
      fee_per_day: "600000000", fee_token_value: "0.5", margin: "1000", seconds_between_rounds: 3,
      patience_blocks: 2} + '"${3:-{\}}" >"$work/$1.json"
}
# bot_ <name> <args...>: the bot with its own state and home, so nothing is left behind.
bot_() {
  env HOME="$work" "$bot" --config "$work/$1.json" --state "$work/state-$1" \
    --session "$work/session" --logosctl "${bot_logosctl:-$LOGOSCTL}" "${@:2}"
}
# start_bot <name>: in the background, sending.
start_bot() {
  env HOME="$work" "$bot" --config "$work/$1.json" --state "$work/state-$1" \
    --session "$work/session" --logosctl "$LOGOSCTL" --send >>"$work/$1.log" 2>&1 &
  bots+=($!)
}
# says <description> <text>: whether the last round, in $log, said it.
says() { if grep -qF -- "$2" "$log"; then pass "$1"; else fail "$1"; fi; }
# shown <name>: what a bot that runs in the background has said.
shown() { sed 's/^/      /' "$work/$1.log"; }
nonce() {
  module_call accountNonces "json:{\"accountIds\":[\"$1\"]}" | jq -r ".result.nonces[\"$1\"]"
}
overview() {
  module_call sync 'json:{}' >/dev/null
  module_call overview | jq -r ".result | $1"
}
stale() { module_call deployment | jq -c '[.result.deployment.blockers[].code]'; }

echo "# A price that nobody kept going"
settings one "$payer"
settings two "$keeper_id"
eventually "the price is stale" '["price_stale"]' stale
before="$(nonce "$payer")"
bot_ one --once >"$log" 2>&1 || true
says "a dry run sees it" "No loan can be liquidated now: price_stale"
says "a source that never moved isn't published" "never moved since it was made"
bot_ one --once --send >"$log" 2>&1 || true
says "the same when it may send" "never moved since it was made"
check "nothing was sent" "$(nonce "$payer") == before"
tx "the source moves, to the same price" 0 --program twap_oracle send --root "$source" \
  --signer "$source" --no-auto-actors --actor "$clock" -- update-current-tick --price "$PRICE_Q64"

echo "# Killed in the middle of a send"
# The module gets the transaction and sends it, and the bot is gone before it has the answer.
cat >"$work/killing-logosctl" <<KILLER
#!/usr/bin/env bash
out="\$("$LOGOSCTL" "\$@")"
case " \$* " in *" updatePrice "*) kill -9 \$PPID; echo "\$out" >"$work/killed" ;; esac
echo "\$out"
KILLER
chmod +x "$work/killing-logosctl"
before="$(nonce "$payer")"
code=0
bot_logosctl="$work/killing-logosctl" bot_ one --once --send >"$log" 2>&1 || code=$?
check "the bot was killed" "code == 137"
sleep 2
check "the module had sent the record" \
  "$(jq -r 'if .result.transactionId then 1 else 0 end' "$work/killed") == 1"
check "its note is there, without the transaction" \
  "$(jq 'if .kind == "price" and (has("transactionId") | not) then 1 else 0 end' \
    "$work/state-one/last-transaction.json") == 1"
bot_ one --once --send >"$log" 2>&1 || true
says "started again, it waits" "Waiting for record the price"
eventually "the record is in" "$((before + 1))" nonce "$payer"
rounds=0
while [ -f "$work/state-one/last-transaction.json" ] && ((rounds < 60)); do
  bot_ one --once --send >"$log" 2>&1 || true
  rounds=$((rounds + 1))
  sleep 3
done
says "it says that it can't tell" "record the price (without a transaction id)"
check "nothing was sent twice" "$(nonce "$payer") == before + 1"

echo "# Two bots and one bad loan"
start_bot one
start_bot two
wait_secs=600 eventually "the price counts again" '[]' stale
wait_secs=900 eventually "one auction, and the two good loans" "1 2" \
  overview '"\(.auctions | length) \([.loans[] | select(.debt != "0")] | length)"'
check_auction
expect "one reward was paid" "$reward@token" .Holding.balance "$rewarded"
# Both have to hear what came of theirs.
settled() {
  if [ -f "$work/state-one/last-transaction.json" ] || [ -f "$work/state-two/last-transaction.json" ]; then
    echo waiting
  else
    echo settled
  fi
}
wait_secs=300 eventually "both know what came of theirs" settled settled
stop_bots
echo "      the first bot:"
shown one
echo "      the second bot:"
shown two
check "exactly one liquidation went through" \
  "$(cat "$work/one.log" "$work/two.log" | grep -c 'Done: liquidate') == 1"
check "neither ever broke" "$(cat "$work/one.log" "$work/two.log" | grep -c Traceback || true) == 0"

echo "# Bids, up to the limit"
settings one "$payer" '{bid: true, bidder: $bidder, collateral_to: $to, minimum_discount_percent: "4",
  pay_per_transaction: "300000000", pay_per_day: "500000000", pay_in_total: "900000000"}'
start_bot one
wait_secs=600 eventually "it bid all that the day allows" 500000000 \
  overview '.auctions[0].debtCovered'
sleep 30
stop_bots
check_auction
check "and no more" "covered == 500000000"
check "the collateral went where it should: $(balance "$alice")" "$(balance "$alice") == sold"
check "the limit is said" "$(grep -c 'a limit for bids is reached' "$work/one.log") >= 1"

echo "# The day's fee limit"
spent() { jq '[.entries[].fee | tonumber] | add' "$work/state-one/bot-ledger.json"; }
# Always due, and one more transaction fits.
fee="$(module_call previewUpdatePrice \
  "json:{\"step\":\"publish\",\"feePayerId\":\"$payer\"}" | jq -r .result.fee.maximum)"
limit=$(($(spent) + fee + fee / 2))
settings one "$payer" "{refresh_price_at_percent: 1, fee_per_day: \"$limit\", price_fee_per_day: \"$limit\"}"
rounds=0
: >"$log"
while ! grep -qF "Over a limit" "$log" && ((rounds < 80)); do
  bot_ one --once --send >"$log" 2>&1 || true
  rounds=$((rounds + 1))
  sleep 3
done
says "it stops at the limit" "Over a limit"
check "the day's fees, $(spent), are within $limit" "$(spent) <= limit"
before="$(nonce "$payer")"
bot_ one --once --send >"$log" 2>&1 || true
says "and stays there" "Over a limit"
check "nothing was sent" "$(nonce "$payer") == before"

e2e_finish
