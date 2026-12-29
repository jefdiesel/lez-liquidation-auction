#!/usr/bin/env bash
# Acts as everybody but the app on a chain that local-chain.sh started:
#
#     WORK_DIR=<the chain's> local-chain-act.sh liquidate <loan>            pays the rival's account
#     WORK_DIR=<the chain's> local-chain-act.sh bid <app> <loan> <pay>      into that loan's auction
#     WORK_DIR=<the chain's> local-chain-act.sh repay <loan> <amount>
#     WORK_DIR=<the chain's> local-chain-act.sh freeze | unfreeze | price
#     WORK_DIR=<the chain's> local-chain-act.sh drain <app>                 empties its pay-short
#     WORK_DIR=<the chain's> local-chain-act.sh fund <account id> <amount>
#     WORK_DIR=<the chain's> local-chain-act.sh flood <accounts>            names that many that don't exist
#     WORK_DIR=<the chain's> local-chain-act.sh far <blocks> <milliseconds> how far behind and how slow far-node.mjs is
#     WORK_DIR=<the chain's> local-chain-act.sh signal STOP|CONT            the network goes and comes back
#     WORK_DIR=<the chain's> local-chain-act.sh block-seconds <seconds>     restarts it with this block time
#     WORK_DIR=<the chain's> local-chain-act.sh end                         stops it for good
#
# <loan> is a label of the others' wallet (a-early) or a position id.
set -euo pipefail

WORK_DIR="$(cd "$WORK_DIR" && pwd)"
# shellcheck disable=SC1091
. "$WORK_DIR/state.sh"
export RISC0_DEV_MODE=1 LEE_WALLET_HOME_DIR="$WORK_DIR/wallet" LEE_WALLET_PASSWORD=e2e PATH
# shellcheck source=../../../e2e/lib/common.sh
. "$REPO_ROOT/e2e/lib/common.sh"
# shellcheck source=../../../e2e/lib/liquidation.sh
. "$REPO_ROOT/e2e/lib/liquidation.sh"
work="$WORK_DIR/spel" log="$WORK_DIR/spel/act-$$.log" passed=0 failed=0 step_timeout=1500
home="$WORK_DIR/sequencer"

# Only the sequencer of this chain.
pid_of() {
  local pid
  pid="$(cat "$WORK_DIR/sequencer.pid")"
  grep -qzxF -- "$home" "/proc/$pid/cmdline" 2>/dev/null && echo "$pid"
}
stop_sequencer() {
  local pid
  pid="$(pid_of)" || return 0
  kill "$pid"
  while [ -e "/proc/$pid" ]; do sleep 0.2; done
}
answers() { (exec 3<>"/dev/tcp/127.0.0.1/$SEQUENCER_PORT") 2>/dev/null; }
position_of() { case "$1" in *-*) id_of "$1" ;; *) echo "$1" ;; esac; }

action="$1"
shift
case "$action" in
  signal) kill "-$1" "$(pid_of)" ;;
  end)
    stop_sequencer
    far="$(cat "$WORK_DIR/far.pid" 2>/dev/null || true)"
    [ -z "$far" ] || ! grep -qaF "$WORK_DIR/far.json" "/proc/$far/cmdline" 2>/dev/null || kill "$far" ;;
  block-seconds)
    stop_sequencer
    jq --arg time "$1s" '.block_create_timeout = $time
      | .genesis.channel_params.posting_timeout = 1200 | .genesis.channel_params.posting_timeframe = 1200' "$home/sequencer_config.json" >"$home/next.json"
    mv "$home/next.json" "$home/sequencer_config.json"
    cd "$home"
    RUST_LOG=info,risc0_zkvm=warn setsid nohup "$SEQUENCER_BIN" start "$home" \
      --rpc-listen-address "127.0.0.1:$SEQUENCER_PORT" --metrics-listen-address "127.0.0.1:$SEQUENCER_METRICS_PORT" \
      --gossip-listen-addr 127.0.0.1:0 >>"$WORK_DIR/logs/sequencer.log" 2>&1 </dev/null &
    echo $! >"$WORK_DIR/sequencer.pid"
    # It goes through what it has first, which takes a minute or more.
    for _ in $(seq 1 600); do answers && exit 0; [ -e "/proc/$(cat "$WORK_DIR/sequencer.pid")" ] || break; sleep 1; done
    echo "the sequencer didn't come back" >&2; exit 1 ;;
  liquidate)
    app="${1%%-*}" reward="${1%%-*}-rival" FEE_PAYER="$(id_of "${1%%-*}-rival-pay")"
    position="$(position_of "$1")"
    liquidate_args "$position" "$(field position_vault "$(example stablecoin_pdas "$stablecoin" "$position")")"
    tx "$app's rival liquidates $1" 0 "${args[@]}" "${message[@]}" ;;
  bid)
    FEE_PAYER="$(id_of "$1-rival-pay")"
    pdas="$(example liquidation_pdas "$liquidation" "$(position_of "$2")" 0)"
    auction="$(field auction "$pdas")" proceeds="$(field proceeds "$pdas")"
    bid_args "$1-rival-stable" "$3" 0 "$1-rival" "$1-rival-stable"
    tx "$1's rival bids $3" 0 "${args[@]}" "${message[@]}" ;;
  repay)
    FEE_PAYER="$(id_of "${1%%-*}-rival-pay")"
    tx "$1 repays $2" 0 --program stablecoin send --root "$1" --signer "$1" --signer "$1-stable" \
      --no-auto-actors --actor "$engine@stablecoin" --actor "$clock" --actor "$definition@token" \
      --actor "$surplus@token" --actor "$1-stable@token" -- \
      repay-debt --stablecoin-holding "$1-stable" --maximum-amount "$2" ;;
  freeze | unfreeze)
    FEE_PAYER="$(id_of lq-keeper)"
    tx "$action" 0 --program stablecoin send --root "$admin" --signer "$admin" --no-auto-actors \
      --actor "$engine@stablecoin" -- "$action" ;;
  price)
    FEE_PAYER="$(id_of lq-keeper)"
    tick="$(field current_tick_account "$(example twap_oracle_pdas "$twap_oracle" "$source" key "$WINDOW_MS")")"
    actors=(--no-auto-actors --actor "$clock" --actor "$observations@twap_oracle")
    tx "record the price" 0 --program twap_oracle send --root "$tick" "${actors[@]}" -- \
      record-tick --window-duration "$WINDOW_MS"
    tx "publish the price" 0 --program twap_oracle send --root "$tick" "${actors[@]}" \
      --actor "$feed@twap_oracle" -- publish-price --window-duration "$WINDOW_MS" ;;
  flood)
    # One transaction that names as many accounts that don't exist next to the stablecoin program.
    # It records the price, which needs none of them.
    FEE_PAYER="$(id_of lq-keeper)"
    tick="$(field current_tick_account "$(example twap_oracle_pdas "$twap_oracle" "$source" key "$WINDOW_MS")")"
    mapfile -t made_up < <(node -e '
      const letters = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
      for (let n = 0; n < Number(process.argv[1]); ++n) {
        let value = BigInt("0x55" + require("crypto").randomBytes(31).toString("hex")), id = "";
        for (; value > 0n; value /= 58n) id = letters[Number(value % 58n)] + id;
        console.log("--actor\n" + id + "@stablecoin");
      }' "$1")
    tx "name $1 accounts" 0 --program twap_oracle send --root "$tick" --no-auto-actors --actor "$clock" \
      --actor "$observations@twap_oracle" "${made_up[@]}" -- record-tick --window-duration "$WINDOW_MS" ;;
  far) echo "{\"behind\": $1, \"delay\": $2}" >"$WORK_DIR/far.json" ;;
  drain)
    keeper_id="$(id_of lq-keeper)" LEE_WALLET_HOME_DIR="$WORK_DIR/app-$1"
    # What stays, with the part of the fee that comes back, is less than any fee.
    run "drain $1's account" 0 wallet auth-transfer send --from pay-short --to "Public/$keeper_id" --amount 19200000 ;;
  fund) run "fund $1" 0 wallet auth-transfer send --from lq-keeper --to "Public/$1" --amount "$2" ;;
  *) echo "unknown action: $action" >&2; exit 2 ;;
esac
[ "$failed" = 0 ]
