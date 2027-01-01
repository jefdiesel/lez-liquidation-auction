# shellcheck shell=bash
# shellcheck disable=SC2154 # common.sh sets log
# What the suites with private accounts in liquidation_module share. Source it after logoscore.sh.

# proven <description> <method> <request>: sends what this device has to prove, and waits for it.
# Its id is in $transaction afterwards.
proven() {
  local description="$1" out proof state started=$SECONDS
  transaction=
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
receipt() {
  module_call transactionStatus "json:{\"transactionId\":\"$1\"}" | jq -r .result.transactionStatus
}
# held <private id> <native|stablecoins|collateral|protocolTokens>
held() {
  module_call privateHoldings | jq -r --arg id "$1" ".result.accounts[] | select(.id == \$id) | .$2"
}

# names_only <transaction> <private id> <public id>...: that it names the public accounts only.
names_only() {
  # What the sequencer gives out of the transaction, searched for the accounts' ids.
  if python3 - "$(call lez_core get_sequencer_addr | jq -r .result)" "$@" >"$log" 2>&1 <<'PYTHON'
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
    pass "the transaction names the public accounts, and not the bidder"
  else
    fail "the transaction names the public accounts, and not the bidder"
  fi
  sed 's/^/      /' "$log"
}
