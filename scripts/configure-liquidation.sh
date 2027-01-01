#!/usr/bin/env bash
#
# configure-liquidation.sh
# ------------------------
# Name the stablecoin's liquidation program and its ratio (`ConfigureLiquidation`), after checking
# on chain what can't be repaired afterwards. The engine takes this message once.
#
# It refuses, before sending anything, unless:
#
# - both program headers are immutable. Whoever has the key of a mutable one can upload another
#   program at the same address, and take the collateral of every position that is under the ratio;
# - the liquidation program is initialized, for this engine and this stablecoin program, and with
#   the engine's token program, collateral and stablecoin. With any other, every liquidation would
#   fail, for good;
# - each program runs the code of the binary you give for it, if you give one. An immutable program
#   can still be the wrong one, so give both.
#
# From then on the liquidation program may also spend the engine's surplus: it burns it against bad
# debt and sells it in surplus auctions.
#
# It prints the feed, the discount, the reward and the terms of the surplus and debt auctions, which
# are set for good too, and which it can't judge. The program itself has checked that it can mint the
# protocol token and nobody else can. `spel program-info <address>` shows a header, `spel finalize` makes one immutable. Borrowers
# should look at all this themselves, and at the token program's and the feed's programs.
#
# Required (base58 account ids; the admin can be a wallet label):
#   STABLECOIN_PROGRAM_ID     the initialized stablecoin
#   LIQUIDATION_PROGRAM_ID    the initialized liquidation program
#   STABLECOIN_ADMIN          the engine's admin; signs
#   LIQUIDATION_RATIO         27-decimal fixed point, above 1.0 and below the borrowing ratio
# Optional:
#   STABLECOIN_PROGRAM_BIN    the binary (.bin) the stablecoin must run
#   LIQUIDATION_PROGRAM_BIN   the binary (.bin) the liquidation program must run
#   FEE_PAYER                 funded public wallet account; defaults to STABLECOIN_ADMIN
#
# Needs `spel`, `cargo` and `jq` on PATH, and LEE_WALLET_HOME_DIR for a wallet with the admin's key.
# Exits as `spel send` does: 0 configured, 2 refused by the engine; 1 when a check here fails.
set -euo pipefail

die() { echo "configure-liquidation: $*" >&2; exit 1; }

for name in STABLECOIN_PROGRAM_ID LIQUIDATION_PROGRAM_ID STABLECOIN_ADMIN LIQUIDATION_RATIO; do
  [ -n "${!name:-}" ] || die "$name is required"
done
for tool in spel cargo jq; do
  command -v "$tool" >/dev/null || die "missing '$tool' on PATH"
done
# Absolute, before leaving the caller's directory.
for name in STABLECOIN_PROGRAM_BIN LIQUIDATION_PROGRAM_BIN; do
  bin="${!name:-}"
  [ -n "$bin" ] || continue
  [ -f "$bin" ] || die "$name: no file at $bin"
  printf -v "$name" '%s' "$(cd "$(dirname "$bin")" && pwd)/$(basename "$bin")"
done
cd "$(dirname "${BASH_SOURCE[0]}")/.."

# check_program <STABLECOIN|LIQUIDATION>: immutable, and the given code.
check_program() {
  local id_name="$1_PROGRAM_ID" bin_name="$1_PROGRAM_BIN" info code=0
  local id="${!id_name}" bin="${!bin_name:-}"
  # With --verify, exit 2 means that the code differs; the JSON says so too.
  if [ -n "$bin" ]; then
    info="$(spel program-info "$id" --verify "$bin" --format json)" || code=$?
    [ "$code" = 0 ] || [ "$code" = 2 ] || die "cannot read the header of $id_name $id"
  else
    info="$(spel program-info "$id" --format json)" || die "cannot read the header of $id_name $id"
  fi
  case "$(jq -r .immutable <<<"$info")" in
    true) ;;
    false) die "$id_name $id is mutable: its key could replace the program after the configuration" ;;
    *) die "$id_name $id: no 'immutable' in what spel reports" ;;
  esac
  if [ -z "$bin" ]; then
    echo "$id_name $id: only immutability was checked, NOT which code it runs (set $bin_name)" >&2
    return
  fi
  case "$code $(jq -r .verify.matches <<<"$info")" in
    "0 true") echo "$id_name $id is immutable and runs $bin" >&2 ;;
    "2 false") die "$id_name $id does not run the code of $bin" ;;
    *) die "$id_name $id: cannot tell whether it runs $bin" ;;
  esac
}
check_program STABLECOIN
check_program LIQUIDATION

# pda <crate> <example> <name> <args...>
pda() {
  cargo run -q -p "$1" --example "$2" -- "${@:4}" | awk -v name="$3" '$1 == name { print $2 }'
}
engine="$(pda stablecoin_program stablecoin_pdas engine "$STABLECOIN_PROGRAM_ID")"
house="$(pda liquidation_program liquidation_pdas house "$LIQUIDATION_PROGRAM_ID")"
ledger="$(pda liquidation_program liquidation_pdas ledger "$LIQUIDATION_PROGRAM_ID")"
[ -n "$engine" ] && [ -n "$house" ] && [ -n "$ledger" ] \
  || die "cannot derive the accounts of the engine, the house and the ledger"

# inspect <what> <account@program> <idl>: the actor's state as JSON; `null` when it has none.
inspect() {
  local state
  state="$(spel --idl "artifacts/$3-idl.json" inspect "$2")" || die "cannot read the $1 $2"
  jq -e 'type == "object" or type == "null"' <<<"$state" >/dev/null 2>&1 \
    || die "cannot parse the $1 $2"
  echo "$state"
}
# get <what> <json> <path>: a value that must be there.
get() {
  jq -er "$3 | if . == null then error(\"missing\") else tostring end" <<<"$2" 2>/dev/null \
    || die "the $1 has no $3"
}

engine_state="$(inspect engine "$engine@$STABLECOIN_PROGRAM_ID" stablecoin)"
case "$(jq -r 'if . == null then "none" else keys[0] end' <<<"$engine_state")" in
  Engine) ;;
  LiquidatableEngine) die "the engine $engine is already configured, once and for good" ;;
  none) die "the engine $engine is not initialized" ;;
  *) die "cannot parse the engine $engine" ;;
esac
house_state="$(inspect house "$house@$LIQUIDATION_PROGRAM_ID" liquidation)"
case "$(jq -r 'if . == null then "none" else keys[0] end' <<<"$house_state")" in
  House) ;;
  none) die "the house $house is not initialized: LIQUIDATION_PROGRAM_ID needs its Initialize first" ;;
  *) die "cannot parse the house $house" ;;
esac
ledger_state="$(inspect ledger "$ledger@$LIQUIDATION_PROGRAM_ID" liquidation)"
case "$(jq -r 'if . == null then "none" else keys[0] end' <<<"$ledger_state")" in
  Ledger) ;;
  none) die "the ledger $ledger does not exist: LIQUIDATION_PROGRAM_ID runs an older program" ;;
  *) die "cannot parse the ledger $ledger" ;;
esac

# All the differences, not only the first.
wrong=0
same() {
  [ "$2" = "$3" ] && return
  echo "configure-liquidation: the house's $1 is $2, the engine's is $3" >&2
  wrong=1
}
for field in token_program_id collateral_definition_id stablecoin_definition_id; do
  ours="$(get house "$house_state" ".House.$field")"
  theirs="$(get engine "$engine_state" ".Engine.parameters.$field")"
  same "$field" "$ours" "$theirs"
done
ours="$(get house "$house_state" .House.host_engine_id)"
same host_engine_id "$ours" "$engine"
ours="$(get house "$house_state" .House.host_program_id)"
same host_program_id "$ours" "$STABLECOIN_PROGRAM_ID"
[ "$wrong" = 0 ] || die "the house $house is set up for another stablecoin, and could never liquidate for this one"

# term <path>: one of the house's terms; percent <path>: the same, 1.0 being 27 decimals.
term() { get house "$house_state" ".House.$1"; }
percent() {
  local value
  value="$(term "$1")" || exit 1
  awk -v value="$value" -v times="${2:-1}" 'BEGIN { printf "%.6g %%", value * times / 1e25 }'
}
feed="$(term price_feed_id)"
feed_program="$(term price_feed_program_id)"
age="$(term maximum_price_age_milliseconds)"
start="$(percent discount.initial_discount)"
growth="$(percent discount.discount_per_millisecond 1000)"
most="$(percent discount.maximum_discount)"
reward="$(percent reward_ratio)"
cat >&2 <<TERMS
The house's terms, which nobody can change. This script does not judge them:
  price feed   $feed@$feed_program
  price age    at most $age ms
  discount     $start, growing by $growth a second to $most
  reward       $reward of the collateral, to the liquidator
TERMS

# auction_term <path>; number <path> <scale>: the same, divided by the scale.
auction_term() { get ledger "$ledger_state" ".Ledger.terms.auctions.$1"; }
number() {
  local value
  value="$(auction_term "$1")" || exit 1
  awk -v value="$value" -v scale="$2" 'BEGIN { printf "%.6g", value / scale }'
}
if [ "$(jq -r '.Ledger.terms.auctions == null' <<<"$ledger_state")" = true ]; then
  cat >&2 <<TERMS
No protocol token: no surplus and no debt auctions. Only stability fees pay bad debt.
TERMS
else
  token="$(auction_term protocol_token_definition_id)"
  threshold="$(auction_term surplus_threshold)"
  surplus_lot="$(auction_term surplus_lot)"
  surplus_start="$(number surplus_price.initial_price 1e27)"
  surplus_floor="$(number surplus_price.limit 1e27)"
  surplus_step="$(number surplus_price.step_ratio 1e27)"
  surplus_seconds="$(number surplus_price.step_milliseconds 1000)"
  debt_lot="$(auction_term debt_lot)"
  debt_start="$(number debt_price.initial_price 1e27)"
  debt_cap="$(number debt_price.limit 1e27)"
  debt_step="$(number debt_price.step_ratio 1e27)"
  debt_seconds="$(number debt_price.step_milliseconds 1000)"
  cat >&2 <<TERMS
The auctions' terms, which nobody can change either. Amounts and prices are in the tokens' smallest
units, prices in protocol tokens for one stablecoin:
  protocol token   $token
  surplus auction  $surplus_lot at a time, above $threshold;
                   from $surplus_start, times $surplus_step every $surplus_seconds s, to $surplus_floor
  debt auction     $debt_lot at a time;
                   from $debt_start, times $debt_step every $debt_seconds s, to $debt_cap
TERMS
fi

exec spel --idl artifacts/stablecoin-idl.json --program "$STABLECOIN_PROGRAM_ID" \
  --fee-payer "${FEE_PAYER:-$STABLECOIN_ADMIN}" send --root "$STABLECOIN_ADMIN" \
  --signer "$STABLECOIN_ADMIN" --no-auto-actors --actor "$engine@$STABLECOIN_PROGRAM_ID" -- \
  configure-liquidation --liquidation-account-id "$house" \
  --liquidation-program-id "$LIQUIDATION_PROGRAM_ID" --liquidation-ratio "$LIQUIDATION_RATIO"
