#!/usr/bin/env bash
# Private accounts through liquidation_module and its command line tool, in a headless logoscore
# daemon: a private account is prepared and filled, a public and a private bid end an auction,
# and the owner claims to a private account. Every step is checked on chain or in the wallet,
# against what the preview said.
#
# Runs in RISC Zero dev mode like the other private suites. With E2E_REAL_PROOFS=1 and
# RISC0_DEV_MODE=0, and a sequencer started the same way, every private step is really proven: 6
# proofs, each about 5 minutes on an M4. PROOF_SECONDS (default 1800) bounds each.
#
# e2e/run.sh starts a local sequencer and runs every suite against it; liquidation-module.sh says
# how to run it against one of your own.
#
# Programs: token twap_oracle stablecoin liquidation
set -euo pipefail

e2e_lib="$(dirname "${BASH_SOURCE[0]}")/../../../../e2e/lib"
source "$e2e_lib/common.sh"
source "$e2e_lib/logoscore.sh"
e2e_init --private cargo nix python3
source "$e2e_lib/liquidation.sh"
logoscore_init liquidation_module

run_id="e2elmp$(date +%s)"
liquidation_setup
for name in eve vera; do wallet account new private --label "$run_id-$name" >/dev/null; done
eve="$(id_of "$run_id-eve")" vera="$(id_of "$run_id-vera")"
alice_id="$(id_of "$alice")" alice_stable="$(id_of "$alice-stable")"

echo "# Two loans at the borrowing limit"
borrow "$carol" "$carol_vault"
borrow "$dan" "$dan_vault"
transfer "$carol-stable" "$bob-stable" 700000000
transfer "$dan-stable" "$alice-stable" 500000000

logoscore_start "LIQUIDATION_PROGRAM_ID=$liquidation" "LIQUIDATION_START_BLOCK=${LIQUIDATION_START_BLOCK:-1}"

cli() {
  "$repo_root/modules/liquidation/cli/liquidation" --logosctl "$LOGOSCTL" \
    --session "$work/session" --state "$work/cli" "$@"
}
# cli_run <description> <expected exit> <args...>
cli_run() {
  local description="$1" expected="$2" code=0
  shift 2
  cli "$@" >"$log" 2>&1 </dev/null || code=$?
  if [ "$code" = "$expected" ]; then pass "$description"; else fail "$description (exit $code)"; fi
  sed 's/^/      /' "$log"
}
request() { echo "json:$(jq -cn "$@")"; }
# proven <description> <method> <request>: sends what this device has to prove, and waits for it.
proven() {
  local description="$1" out proof state started=$SECONDS transaction
  shift
  out="$(module_call "$@")" || out="{}"
  proof="$(jq -r '.result.proofId // empty' <<<"$out")"
  if [ -z "$proof" ]; then echo "$out" >"$log"; fail "$description"; return; fi
  while :; do
    out="$(module_call proofStatus "json:{\"proofId\":\"$proof\"}")" || out="{}"
    state="$(jq -r '.result.state // empty' <<<"$out")"
    [ "$state" = proving ] || [ -z "$state" ] || break
    if ((SECONDS - started > ${PROOF_SECONDS:-1800})); then break; fi
    sleep 2
  done
  transaction="$(jq -r '.result.transactionId // empty' <<<"$out")"
  if [ -z "$transaction" ]; then echo "$out" >"$log"; fail "$description"; return; fi
  pass "$description: $transaction (proof $((SECONDS - started)) s)"
  eventually "it is settled" applied receipt "$transaction"
}
# sent_openly <description> <request>: a transfer between public accounts, which needs no proof.
sent_openly() {
  local out transaction
  out="$(module_call moveTokens "$2")" || out="{}"
  transaction="$(jq -r '.result.transactionId // empty' <<<"$out")"
  if [ -z "$transaction" ]; then echo "$out" >"$log"; fail "$1"; return; fi
  eventually "$1" applied receipt "$transaction"
}
receipt() {
  module_call transactionStatus "json:{\"transactionId\":\"$1\"}" | jq -r .result.transactionStatus
}
# held <private id> <native|stablecoins|collateral>
held() {
  module_call privateHoldings | jq -r --arg id "$1" ".result.accounts[] | select(.id == \$id) | .$2"
}

echo "# A private bidder"
prepare="$(request --arg a "$eve" --arg p "$payer" '{accountId: $a, asset: "stablecoins", feePayerId: $p}')"
proven "eve can hold stablecoins" prepareHolding "$prepare"
eventually "she holds none" 0 held "$eve" stablecoins
module_refused refused prepareHolding "$prepare"
proven "alice puts 500000000 in" moveTokens "$(request --arg a "$alice_stable" --arg b "$eve" \
  --arg p "$payer" '{fromId: $a, toId: $b, asset: "stablecoins", amount: "500000000", feePayerId: $p}')"
eventually "eve holds them" 500000000 held "$eve" stablecoins
proven "and money for the fee" moveTokens "$(request --arg b "$eve" --arg p "$payer" \
  '{fromId: $p, toId: $b, asset: "native", amount: "100000000", feePayerId: $p}')"
eventually "eve holds it" 100000000 held "$eve" native

echo "# A liquidation and a public bid with the command line tool"
risky() { cli list --at-risk 2>/dev/null | grep -c "$dan_id.*CAN BE LIQUIDATED" || true; }
wait_secs=900 eventually "dan can be liquidated" 1 risky
cli_run "the keeper liquidates dan" 0 liquidate "$dan_id" --reward-to "$(id_of "$reward")" \
  --payer "$payer" --yes
check_auction
cli_run "a bid without a minimum is not sent with --yes" 2 bid "$auction" --pay 1 \
  --from "$(id_of "$bob-stable")" --collateral-to "$(id_of "$bob")" --payer "$payer" --yes
cli_run "bob bids 700000000" 0 bid "$auction" --pay 700000000 --from "$(id_of "$bob-stable")" \
  --collateral-to "$(id_of "$bob")" --payer "$payer" --minimum 1 --yes
check_auction

echo "# The private bid"
bid_with() {
  request --arg a "$auction" --arg b "$eve" --arg to "$alice_id" --arg c "$1" --arg p "$2" \
    '{auctionId: $a, bidderId: $b, pay: "500000000", collateralToId: $to, minimumCollateral: "1",
      feePayerId: $p} + if $c == "" then {} else {changeToId: $c} end'
}
module_refused change_holding_missing placeBid "$(bid_with "" "$eve")"
module_refused holding_must_be_public placeBid "$(bid_with "$eve" "$eve")"
module_refused private_payer_missing placeBid "$(bid_with "$alice_stable" "$payer")"
held_before="$(balance "$alice")" change_before="$(balance "$alice-stable")"
sold_before="$sold" covered_before="$covered"
cli_run "eve bids 500000000" 0 bid "$auction" --pay 500000000 --from "$eve" --payer "$eve" \
  --collateral-to "$alice_id" --change-to "$alice_stable" --minimum 1 --yes --wait "$wait_secs"
transaction="$(sed -n 's/^Sent: //p' "$log")"
check_auction
paid=$((covered - covered_before)) bought=$((sold - sold_before))
check "eve covered the last $paid of the debt and bought $bought" \
  "covered == debt && paid < 500000000 && bought > 0"
expect "the collateral is where she said" "$alice@token" .Holding.balance "$((held_before + bought))"
expect "so is the change" "$alice-stable@token" .Holding.balance \
  "$((change_before + 500000000 - paid))"
eventually "eve has none left" 0 held "$eve" stablecoins
# What the sequencer gives out of the transaction, searched for the accounts' ids.
if python3 - "$(call lez_core get_sequencer_addr | jq -r .result)" "$transaction" "$eve" "$alice_id" \
  "$alice_stable" >"$log" 2>&1 <<'PYTHON'
import base64, json, sys, urllib.request
url, transaction, private, *public = sys.argv[1:]
body = json.dumps({"jsonrpc": "2.0", "id": 1, "method": "getTransaction", "params": [transaction]})
ask = urllib.request.Request(url, body.encode(), {"content-type": "application/json"})
encoded = json.load(urllib.request.urlopen(ask, timeout=30))["result"][0]
try:
    data = bytes.fromhex(encoded)
except ValueError:
    data = base64.b64decode(encoded)
def raw(text):
    number = 0
    for letter in text:
        number = number * 58 + "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz".index(letter)
    return number.to_bytes(32, "big")
print(len(data), "bytes; the bidder:", raw(private) in data, "; the public accounts:", [raw(id) in data for id in public])
sys.exit(raw(private) in data or not all(raw(id) in data for id in public))
PYTHON
then
  pass "the transaction names the two public accounts, and not eve"
else
  fail "the transaction names the two public accounts, and not eve"
fi
sed 's/^/      /' "$log"

echo "# The owner claims to a private account"
proven "vera can hold collateral" prepareHolding "$(request --arg a "$vera" --arg p "$payer" \
  '{accountId: $a, asset: "collateral", feePayerId: $p}')"
rest="$lot"
# He pays himself: the account that signs the claim is also the one the fee comes from.
sent_openly "dan gets money for the fee" "$(request --arg b "$dan_id" --arg p "$payer" \
  '{fromId: $p, toId: $b, asset: "native", amount: "100000000", feePayerId: $p}')"
cli_run "dan claims to vera" 0 claim "$auction" --to "$vera" --payer "$dan_id" --yes --wait "$wait_secs"
eventually "vera holds all of the rest" "$rest" held "$vera" collateral
read_auction
check "nothing is left" "lot == 0 && claimed == rest"

e2e_finish
