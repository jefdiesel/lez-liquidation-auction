# shellcheck shell=bash
# shellcheck disable=SC2154 # common.sh sets log, work, repo_root and wallet_fee_payer
# What the two liquidation suites share: a stablecoin with a liquidation program, two borrowers
# and two bidders. Source it after common.sh and e2e_init.
#
# Test parameters, chosen so that a position goes from healthy to unhealthy in about 3 minutes.
# They are not recommendations:
#
# - the stability fee is the program's maximum, about 100 % a year, or 1.32 millionths a minute;
# - a position is opened at the 150 % borrowing ratio, and the liquidation ratio is 149.9994 %,
#   which that fee crosses in about 3 minutes. A real one would be several percent lower;
# - the discount starts at 2 % and grows by 0.02 % a second to 10 %, so it takes 400 seconds, and
#   bids some blocks apart get different discounts;
# - the feed is a key's price of 1.25 collateral per stablecoin, set once, and the house accepts it
#   for 6 hours, so that a run with real proofs doesn't outlast it. A real one would be minutes.
FEE_PER_MS=1000000000021965000000000000
BORROWING_RATIO=1500000000000000000000000000
LIQUIDATION_RATIO=1499994000000000000000000000
FIXED_POINT_ONE=1000000000000000000000000000
PRICE_Q64=23058430092136939520
MAXIMUM_PRICE_AGE_MS=21600000
INITIAL_DISCOUNT=20000000000000000000000000
DISCOUNT_PER_MS=200000000000000000000
MAXIMUM_DISCOUNT=100000000000000000000000000
REWARD_RATIO=50000000000000000000000000
# No protocol token: no surplus and no debt auction.
NO_SYSTEM_AUCTIONS=(--protocol-token-definition-id none --surplus-threshold 0 --surplus-lot 0
  --surplus-initial-price 0 --surplus-step-ratio 0
  --surplus-step-milliseconds 0 --surplus-price-floor 0 --debt-lot 0 --debt-initial-price 0
  --debt-step-ratio 0 --debt-step-milliseconds 0 --debt-price-cap 0)
# What the house starts with, and the actors its initialization names for it. A suite can change
# both in before_initializing.
SYSTEM_AUCTIONS=("${NO_SYSTEM_AUCTIONS[@]}")
SYSTEM_ACTORS=()
WINDOW_MS=16384000

DEBT_CEILING=1000000000000
COLLATERAL_SUPPLY=5000000000
# 100 units over the ratio, for the rounding of the debt.
COLLATERAL=1500000100
DEBT=1000000000

# tx <description> <expected exit> <spel args...>: `send`, and what the block charged.
tx() {
  send "$@"
  sed -n 's/^Fee charged: /      charged /p' "$log"
}

# field <name> <output>: the value after <name> in an example's "name value" lines.
field() { awk -v name="$1" '$1 == name { print $2 }' <<<"$2"; }

# example <name> <args...>: run a crate's PDA example.
example() { "$examples/$1" "${@:2}"; }

# read_chain <ACCOUNT@PROGRAM> <jq filter>: a value from the chain.
read_chain() { spel_ inspect "$1" 2>"$log" | jq -r "$2"; }
balance() { read_chain "$1@token" .Holding.balance; }

# check <description> <shell arithmetic condition>
check() {
  echo "expected: $2" >"$log"
  if (($2)); then pass "$1"; else fail "$1"; fi
}

holding() {
  tx "initialize $1's holding of $2" 0 --program token send --root "$1" --signer "$1" -- \
    initialize-holding --definition "$3"
}

transfer() {
  tx "transfer $3 $1 -> $2" 0 --program token send --root "$1" --signer "$1" -- \
    transfer --to "$2" --amount "$3"
}

# configure <description> <expected exit> <stablecoin> <liquidation program> [<stablecoin's binary>
# <liquidation program's binary>]: as an operator does, with the script that checks both programs.
configure() {
  run "$1" "$2" env STABLECOIN_PROGRAM_ID="$3" LIQUIDATION_PROGRAM_ID="$4" \
    STABLECOIN_PROGRAM_BIN="${5:-}" LIQUIDATION_PROGRAM_BIN="${6:-}" \
    STABLECOIN_ADMIN="$admin" LIQUIDATION_RATIO="$LIQUIDATION_RATIO" FEE_PAYER="$FEE_PAYER" \
    RISC0_SKIP_BUILD=1 "$repo_root/scripts/configure-liquidation.sh"
}

# Deploys everything, creates the accounts and initializes the three programs.
liquidation_setup() {
  # From the repo, whose rust-toolchain.toml picks the compiler.
  (cd "$repo_root" && RISC0_SKIP_BUILD=1 cargo build -q -p stablecoin_program \
    -p twap_oracle_program -p liquidation_program --examples)
  examples="$(cd "$repo_root" && cargo metadata -q --format-version 1 --no-deps \
    | jq -r .target_directory)/debug/examples"

  echo "# Programs"
  local program
  for program in token twap_oracle stablecoin liquidation; do
    printf -v "$program" '%s' "$(program_address "$program")"
    echo "  $program ${!program}"
    use_program "$program" "${!program}"
  done
  clock="$(find_clock_actor)"

  local name
  for name in usdc admin source carol carol-stable dan dan-stable alice alice-stable bob \
    bob-stable keeper reward; do
    wallet account new public --label "$run_id-$name" >/dev/null
  done
  usdc="$(id_of "$run_id-usdc")" admin="$(id_of "$run_id-admin")" source="$(id_of "$run_id-source")"
  # A borrower's position and collateral are on one account, its stablecoin on another; a bidder's
  # collateral and stablecoin likewise.
  carol="$run_id-carol" dan="$run_id-dan" alice="$run_id-alice" bob="$run_id-bob"
  reward="$run_id-reward" keeper="$run_id-keeper"
  carol_id="$(id_of "$carol")" dan_id="$(id_of "$dan")"

  local pdas
  pdas="$(example stablecoin_pdas "$stablecoin")"
  engine="$(field engine "$pdas")"
  definition="$(field stablecoin_definition "$pdas")"
  surplus="$(field surplus_holding "$pdas")"
  carol_vault="$(field position_vault "$(example stablecoin_pdas "$stablecoin" "$carol_id")")"
  dan_vault="$(field position_vault "$(example stablecoin_pdas "$stablecoin" "$dan_id")")"
  pdas="$(example twap_oracle_pdas "$twap_oracle" "$source" key "$WINDOW_MS")"
  observations="$(field price_observations "$pdas")"
  feed="$(field oracle_price_account "$pdas")"
  pdas="$(example liquidation_pdas "$liquidation" "$dan_id" 0)"
  house="$(field house "$pdas")" ledger="$(field ledger "$pdas")" auction="$(field auction "$pdas")"
  proceeds="$(field proceeds "$pdas")"
  echo "  accounts $run_id-*"
  echo "  auction $auction"

  echo "# Setup"
  run "fund the keeper, who pays for its liquidations" 0 wallet auth-transfer send \
    --from "$wallet_fee_payer" --to "$keeper" --amount 1000000000
  tx "create the collateral, all of it to carol" 0 --program token send --root "$usdc" \
    --signer "$usdc" --signer "$carol" -- new-definition --name USDC \
    --total-supply "$COLLATERAL_SUPPLY" --mint-authority none --holding "$carol"
  tx "the oracle's source sets 1.25 collateral per stablecoin" 0 --program twap_oracle send \
    --root "$source" --signer "$source" --no-auto-actors -- \
    create-current-tick-account --initial-price "$PRICE_Q64"
  tx "open the oracle's window" 0 --program twap_oracle send --root "$source" \
    --signer "$source" --no-auto-actors --actor "$clock" --actor "$observations@twap_oracle" \
    --actor "$feed@twap_oracle" -- create-price-accounts --window-duration "$WINDOW_MS" \
    --base-asset "$definition" --quote-asset "$usdc"
  tx "initialize the stablecoin" 0 --program stablecoin send --root "$stablecoin" \
    --signer "$stablecoin" --no-auto-actors --actor "$definition@token" \
    --actor "$stablecoin@token" --actor "$surplus@token" --actor "$engine@stablecoin" \
    --actor "$clock" -- initialize --initial-admin-account-id "$admin" \
    --freeze-authority-account-id "$admin" --token-program-id "$token" \
    --collateral-definition-id "$usdc" --market-price-oracle-id "$feed" \
    --market-price-oracle-program-id "$twap_oracle" \
    --initial-stability-fee-per-millisecond "$FEE_PER_MS" \
    --initial-controller-proportional-gain 1000000000 \
    --initial-controller-integral-gain 0 \
    --initial-minimum-collateralization-ratio "$BORROWING_RATIO" \
    --minimum-milliseconds-between-rate-updates 60000 \
    --maximum-oracle-price-age-milliseconds 86400000 \
    --initial-redemption-price "$FIXED_POINT_ONE" --stablecoin-name "Liquidation test" \
    --minimum-debt-amount 10 --debt-ceiling "$DEBT_CEILING"
  # A suite can define this to give the house a protocol token.
  if declare -F before_initializing >/dev/null; then before_initializing; fi
  tx "initialize the liquidation program" 0 --program liquidation send --root "$liquidation" \
    --signer "$liquidation" --no-auto-actors --actor "$house@liquidation" \
    --actor "$ledger@liquidation" ${SYSTEM_ACTORS[@]+"${SYSTEM_ACTORS[@]}"} -- initialize \
    --host-engine-id "$engine" --host-program-id "$stablecoin" --token-program-id "$token" \
    --collateral-definition-id "$usdc" --stablecoin-definition-id "$definition" \
    --price-feed-id "$feed" --price-feed-program-id "$twap_oracle" \
    --maximum-price-age-milliseconds "$MAXIMUM_PRICE_AGE_MS" \
    --initial-discount "$INITIAL_DISCOUNT" --discount-per-millisecond "$DISCOUNT_PER_MS" \
    --maximum-discount "$MAXIMUM_DISCOUNT" --reward-ratio "$REWARD_RATIO" \
    "${SYSTEM_AUCTIONS[@]}"
  # A suite can define this to test what the configuration refuses.
  if declare -F before_configuring >/dev/null; then before_configuring; fi
  configure "configure the liquidation, before the first loan" 0 "$stablecoin" "$liquidation" \
    "$(program_binary stablecoin)" "$(program_binary liquidation)"
  sed -nE -e 's/^(STABLECOIN|LIQUIDATION)_PROGRAM_ID/      &/p' -e '/^The house/,/^  reward/s/^/      /p' "$log"
  sed -n 's/^Fee charged: /      charged /p' "$log"

  local account
  for account in "$dan" "$alice" "$bob" "$reward"; do holding "$account" collateral "$usdc"; done
  for account in "$carol-stable" "$dan-stable" "$alice-stable" "$bob-stable"; do
    holding "$account" stablecoin "$definition"
  done
  transfer "$carol" "$dan" "$COLLATERAL"
}

# borrow <owner> <vault>: open a position at the borrowing ratio and borrow against it.
borrow() {
  local owner="$1" vault="$2"
  tx "$owner opens a position with $COLLATERAL" 0 --program stablecoin send --root "$owner" \
    --signer "$owner" --no-auto-actors --actor "$engine@stablecoin" --actor "$vault@token" \
    --actor "$usdc@token" --actor "$owner@token" -- open-position \
    --collateral-holding "$owner" --initial-collateral-amount "$COLLATERAL"
  tx "$owner borrows $DEBT" 0 --program stablecoin send --root "$owner" --signer "$owner" \
    --no-auto-actors --actor "$engine@stablecoin" --actor "$clock" --actor "$definition@token" \
    --actor "$surplus@token" --actor "$owner-stable@token" -- generate-debt \
    --to "$owner-stable" --amount "$DEBT"
}

# liquidate_args <position id> <vault>: fills args with the call that liquidates a position into
# its auction 0. Nobody signs it but the fee payer.
liquidate_args() {
  local position="$1" vault="$2" pdas lot
  pdas="$(example liquidation_pdas "$liquidation" "$position" 0)"
  lot="$(field auction "$pdas")"
  args=(--program liquidation send --root "$house" --no-auto-actors
    --actor "$lot@token" --actor "$(field proceeds "$pdas")@token" --actor "$usdc@token"
    --actor "$engine@stablecoin" --actor "$position@stablecoin" --actor "$clock"
    --actor "$definition@token" --actor "$surplus@token" --actor "$vault@token"
    --actor "$lot@liquidation" --actor "$reward@token" --actor "$feed@twap_oracle")
  message=(-- liquidate --position "$position" --nonce 0 --reward-to "$reward")
}

# once_unhealthy <description> <spel args...>: send as the keeper as soon as the position is
# unhealthy. Any other refusal fails at once.
once_unhealthy() {
  local description="$1" started=$SECONDS code
  shift
  while :; do
    code=0
    spel_ --fee-payer "$keeper" "$@" >"$log" 2>&1 || code=$?
    if [ "$code" = 0 ]; then
      pass "$description (waited $((SECONDS - started)) s)"
      sed -n 's/^Fee charged: /      charged /p' "$log"
      return
    fi
    if ! grep -qF "Position is not undercollateralized" "$log" || ((SECONDS - started > 900)); then
      fail "$description (exit $code)"
      return
    fi
    sleep 5
  done
}

# bid_args <bidder's stablecoin account> <pay> <minimum> <collateral to> <change to>
bid_args() {
  args=(--program liquidation send --root "$1" --signer "$1" --no-auto-actors
    --actor "$1@token" --actor "$proceeds@token" --actor "$auction@liquidation" --actor "$clock"
    --actor "$definition@token" --actor "$auction@token" --actor "$4@token")
  [ "$5" = "$1" ] || args+=(--actor "$5@token")
  message=(-- bid --auction "$auction" --token-program-id "$token" --pay "$2"
    --minimum-collateral "$3" --collateral-to "$4" --change-to "$5")
}

# The auction's record and holdings, from the chain.
read_auction() {
  local record
  record="$(read_chain "$auction@liquidation" \
    '.Auction | "\(.collateral_seized) \(.reward) \(.collateral_sold) \(.collateral_claimed) \(.debt_to_cover) \(.debt_covered) \(.shortfall) \(.starting_price)"')"
  read -r seized rewarded sold claimed debt covered shortfall price <<<"$record"
  lot="$(balance "$auction")"
}

# Reads the auction and checks that its collateral is all accounted for and that it keeps no
# payment.
check_auction() {
  read_auction
  check "seized $seized = sold $sold + reward $rewarded + claimed $claimed + held $lot" \
    "seized == COLLATERAL && seized == sold + rewarded + claimed + lot"
  expect "the auction keeps none of the payments" "$proceeds@token" .Holding.balance 0
}

# discount <paid> <collateral bought>: the discount the bid got, in hundredths of a percent.
discount() {
  awk -v paid="$1" -v bought="$2" -v price="$price" \
    'BEGIN { printf "%d", (1 - paid * (price / 1e27) / bought) * 10000 + 0.5 }'
}
