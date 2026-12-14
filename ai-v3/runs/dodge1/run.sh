# dodge1: rule-based cancel dodge vs off, val A 400 (re6 production env), landed attack via V3_CANCEL_CSV
cd "C:/Users/hirom/Documents/tetris ai/ai-v3"
source runs/long1/env.sh
export V3_ABORT=models/abort_a1.txt V3_ABORT_THR=0.4
E=run/abortfork-e4638cf52be4.exe; O=runs/dodge1
run() { n=$1; s=$2; echo "$(date) dodge1 $n" >> $O/progress.log; V3_CANCEL_CSV=$O/vA-$n-c.csv $E "$ME$s" "$OPP" 400 7000000 0 22 2 0 $O/r.csv $O/vA-$n.csv 2> $O/vA-$n.log; }
run off ""
run d14g300 ";dodge=14;dodgegap=300"
run d16g1000 ";dodge=16;dodgegap=1000"
echo "$(date) dodge1 done" >> $O/progress.log
