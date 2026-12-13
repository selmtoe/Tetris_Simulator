# P6b loss-first: no re-stacking. val A 400 seeds, own30, a1 0.4. Runs after P6a.
cd "C:/Users/hirom/Documents/tetris ai/ai-v3"
O=runs/long1
until grep -q "P6a done" $O/progress.log; do sleep 60; done
source runs/long1/env.sh
export V3_ABORT=models/abort_a1.txt V3_ABORT_THR=0.4
E=run/abortfork-fbb5c47113ba.exe
echo "$(date) P6b valA restarts0" >> $O/progress.log
V3_RESTARTS=0 $E "$ME" "$OPP" 400 7000000 0 22 2 0 $O/v-rows.csv $O/vA-rst0.csv 2> $O/vA-rst0.log
echo "$(date) P6b valA one stack per game (no RETRIG), restarts0" >> $O/progress.log
( unset V3_RETRIG; V3_RESTARTS=0 $E "$ME" "$OPP" 400 7000000 0 22 2 0 $O/v-rows.csv $O/vA-noretrig.csv 2> $O/vA-noretrig.log )
echo "$(date) P6b done" >> $O/progress.log
