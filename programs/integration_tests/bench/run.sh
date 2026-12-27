# usage: run.sh <log> <dir> <cmd...>
here=$(cd "$(dirname "$0")" && pwd); . "$here/env.sh"; cd ~/work/rfp-014; gate || { echo GATE-FAIL; exit 1; }
log=~/work/rfp-014/$1; dir=$2; shift 2; cd $dir
(nohup nice -n 10 "$@" > $log 2>&1; echo "EXIT $?" >> $log) > /dev/null 2>&1 &
for i in $(seq 1 50); do sleep 1; grep -q '^EXIT' $log && break; done; tail -${LINES_:-12} $log
