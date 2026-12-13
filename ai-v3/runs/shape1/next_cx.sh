# after shape1 overnight: tune cancel-dodge weights (cx1), 60 iters x 44 paired seeds from 11,000,000
cd "C:/Users/hirom/Documents/tetris ai/ai-v3"
until grep -q "overnight done" runs/shape1/spsa.log; do sleep 120; done
python runs/shape1/spsa_cx.py 60 44
echo "$(date) cx done" >> runs/shape1/cx_spsa.log
