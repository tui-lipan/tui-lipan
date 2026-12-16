import io
import itertools
import random
import sys
import unittest
from collections import Counter

import terminal_latency as gate


def sessions(rounds=gate.ROUNDS):
    return {
        (load, mode, i, engine): 100
        for load, n in rounds.items()
        for mode in gate.MODES
        for i in range(1, n + 1)
        for engine in gate.ENGINES
    }


class LatencyTests(unittest.TestCase):
    def test_selecting_the_fastest_per_round_can_invent_a_loss(self):
        data = sessions()
        # Each reference is occasionally fast, but on different rounds.
        # Taking the lower p99 each time would report a 25% slowdown.
        for i in range(1, 31):
            data["loaded", "paced", i, "alacritty" if i % 2 else "ghostty"] = 80
        self.assertEqual(gate.evaluate(data)[2], "pass")

    def test_one_faster_reference_or_one_idle_miss_blocks_promotion(self):
        data = sessions()
        for i in range(1, 49):
            data["loaded", "burst", i, "ghostty"] = 75
        self.assertEqual(gate.evaluate(data)[2], "regression")
        data = sessions()
        data["idle", "paced", 1, "native"] = 1000
        self.assertEqual(gate.evaluate(data)[2], "idle limit exceeded")

    def test_noisy_and_divergent_controls(self):
        self.assertEqual(gate.compare([1] * 24 + [1.25] * 24)[-1], "inconclusive")
        data = sessions()
        for i in range(1, 49):
            data["loaded", "rapid", i, "control"] = 70
        self.assertIn("inconclusive", gate.evaluate(data)[2])

    def test_extended_gate_checks_late_rounds_and_rejects_partial_series(self):
        rounds = gate.EXTENDED_ROUNDS
        data = sessions(rounds)
        with self.assertRaises(ValueError):
            gate.evaluate(data)
        # 107 of 192 within the margin is one short of the required bound.
        for i in range(108, 193):
            data["loaded", "burst", i, "native"] = 111
        self.assertEqual(gate.evaluate(data, rounds)[2], "inconclusive")
        data["loaded", "burst", 108, "native"] = 110
        self.assertEqual(gate.evaluate(data, rounds)[2], "pass")
        rows = io.StringIO()
        rows.write("load\tmode\tround\tengine\tsamples\tp99_us\n")
        for (load, mode, trial, engine), p99 in data.items():
            n = 1000 if mode == "burst" else 2000
            rows.write(f"{load}\t{mode}\t{trial}\t{engine}\t{n}\t{p99}\n")
        rows.seek(0)
        self.assertEqual(gate.read_sessions(rows, rounds), data)
        rows.seek(0)
        with self.assertRaises(ValueError):
            gate.read_sessions(rows)

    @unittest.skipUnless(sys.platform == "linux", "collector uses Linux PTYs")
    def test_extended_schedule_balances_each_group(self):
        from measure_terminal_latency import launch_orders

        orders = list(launch_orders(random.Random(369377), 192))
        self.assertEqual(len(orders), 192)
        expected = Counter(list(itertools.permutations("NCAG")) * 2)
        for offset in range(0, 192, 48):
            self.assertEqual(Counter(orders[offset:offset + 48]), expected)

    def test_missing_duplicate_or_invalid_observations(self):
        header = "load\tmode\tround\tengine\tsamples\tp99_us\n"
        row = "loaded\trapid\t1\tnative\t2000\t123\n"
        for rows, reason in [(row, "expected"), (row * 2, "duplicate"),
                             (row.replace("123", "nan"), "invalid"),
                             (row.replace("2000", "100"), "invalid")]:
            with self.assertRaisesRegex(ValueError, reason):
                gate.read_sessions(io.StringIO(header + rows))


if __name__ == "__main__":
    unittest.main()
