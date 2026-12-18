"""Small timing benchmark for W1 (synthetic 4000-record v2 .azd, CPU, 1 epoch, batch 256).

Run: py -3.11 train/bench_az_w1.py [n_records] [batch_size]
Uses test_az_pipeline.run_throughput_benchmark so the benchmark lives next to the tests.
"""
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
if HERE not in sys.path:
    sys.path.insert(0, HERE)

import test_az_pipeline as T


def main(argv):
    n = int(argv[0]) if len(argv) > 0 else 4000
    batch = int(argv[1]) if len(argv) > 1 else 256
    T.run_throughput_benchmark(n_records=n, batch_size=batch)


if __name__ == "__main__":
    main(sys.argv[1:])
