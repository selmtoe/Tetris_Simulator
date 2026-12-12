# phase 0b (full-match bench, 30k: new stacker vs old stop rule, 800 seeds) then phase 0c/1a (abort fork data)
cd "C:/Users/hirom/Documents/tetris ai/ai-v3"
source runs/long1/env.sh
E=run/abortfork-4774bf84a755.exe
O=runs/long1
echo "$(date) P0b plan" >> $O/progress.log
$E "$ME" "$OPP" 800 1000000 0 22 2 0 $O/p0-plan-rows.csv $O/p0-plan.csv 2> $O/p0-plan.log
echo "$(date) P0b old" >> $O/progress.log
V3_PLAN=0 $E "$ME" "$OPP" 800 1000000 0 22 2 0 $O/p0-old-rows.csv $O/p0-old.csv 2> $O/p0-old.log
echo "$(date) P1a abort data" >> $O/progress.log
V3_AF_DIV=1 $E "$ME" "$OPP" 1500 2000000 2 22 2 8 $O/a1-rows.csv $O/a1-games.csv 2> $O/a1.log
echo "$(date) P1a done" >> $O/progress.log
