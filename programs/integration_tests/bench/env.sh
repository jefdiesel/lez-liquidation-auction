# Source before building here. Dev-mode proofs, no debug info, and a gate on memory and disk.
export CARGO_TARGET_DIR=~/work/rfp-014/target CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 RISC0_DEV_MODE=1
export PATH=$HOME/.cargo/bin:$PATH
gate() { free -g | awk '/Mem/{print $7" of "$2" GB memory available"; exit ($7*2<$2)}' && df -BG ~ | awk 'NR==2{print $4" free"; sub("G","",$4); exit ($4+0<12)}'; }
