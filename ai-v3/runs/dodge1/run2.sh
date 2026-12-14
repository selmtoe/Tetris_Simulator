# dodge1 part 2: opponent-side dodge (hold attack while the opponent is mid-combo), val A 400
cd "C:/Users/hirom/Documents/tetris ai/ai-v3"
source runs/long1/env.sh
export V3_ABORT=models/abort_a1.txt V3_ABORT_THR=0.4
E=run/abortfork-b820b9b01b08.exe; O=runs/dodge1
run() { n=$1; s=$2; rm -f $O/vA-$n.csv $O/vA-$n-c.csv; echo "$(date) dodge1 $n" >> $O/progress.log; V3_CANCEL_CSV=$O/vA-$n-c.csv $E "$ME$s" "$OPP" 400 7000000 0 22 2 0 $O/r.csv $O/vA-$n.csv 2> $O/vA-$n.log; }
run od1g300 ";odren=1;odgap=300"
run od2g300 ";odren=2;odgap=300"
run od1g1000 ";odren=1;odgap=1000"
echo "$(date) dodge1 part2 done" >> $O/progress.log
