# P6c: REN-related deaths. Cooldown (pieces) after a REN end before a new stack may start. val A 400, own30, a1 0.4.
cd "C:/Users/hirom/Documents/tetris ai/ai-v3"
source runs/long1/env.sh
export V3_ABORT=models/abort_a1.txt V3_ABORT_THR=0.4
E=run/abortfork-fbb5c47113ba.exe; O=runs/long1
for g in 30 60 15; do
echo "$(date) P6c valA trig_gap $g" >> $O/progress.log
V3_TRIG_GAP=$g $E "$ME" "$OPP" 400 7000000 0 22 2 0 $O/v-rows.csv $O/vA-gap$g.csv 2> $O/vA-gap$g.log
done
echo "$(date) P6c done" >> $O/progress.log
