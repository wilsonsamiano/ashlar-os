#!/usr/bin/env python3
"""Continuity and wrap tests for Cascade 3D card animation math."""

from __future__ import annotations

import math
import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "archiso-profile/airootfs/usr/local/lib/ashlar"))

import cascade_anim as ca  # noqa: E402


def _pose_delta(a: ca.CardPose, b: ca.CardPose) -> float:
    return max(
        abs(a.x - b.x),
        abs(a.y - b.y),
        abs(a.scale_x - b.scale_x) * ca.CARD_W,
        abs(a.scale_y - b.scale_y) * ca.CARD_H,
        abs(a.opacity - b.opacity) * 80.0,
    )


class CascadeAnimTests(unittest.TestCase):
    def test_rest_layout_matches_classic_cascade(self):
        poses = ca.layout_stack(0.0, 5, open_ease=1.0)
        front = poses[0]
        self.assertAlmostEqual(front.x, ca.FRONT_X, places=5)
        self.assertAlmostEqual(front.y, ca.FRONT_Y, places=5)
        self.assertAlmostEqual(front.scale_x, 1.0, places=5)
        self.assertAlmostEqual(front.opacity, 1.0, places=5)
        self.assertTrue(front.front)
        self.assertGreater(poses[1].depth, 0.9)
        self.assertLess(poses[1].x, front.x)
        self.assertLess(poses[1].y, front.y)

    def test_depth_wraps_exiting_card_only_after_front(self):
        self.assertAlmostEqual(ca.card_depth(0, 0.0, 5), 0.0)
        self.assertAlmostEqual(ca.card_depth(4, 0.0, 5), 4.0)
        self.assertAlmostEqual(ca.card_depth(0, 0.25, 5), -0.25)
        self.assertAlmostEqual(ca.card_depth(1, 0.25, 5), 0.75)
        self.assertAlmostEqual(ca.card_depth(0, 1.0, 5), 4.0)

    def test_flip_is_continuous_at_60fps(self):
        n = 5
        frames = 24  # ~380 ms at 60 FPS
        prev = ca.layout_stack(0.0, n)
        max_jump = 0.0
        for i in range(1, frames + 1):
            t = i / frames
            vpos = ca.ease_out_cubic(t) * 1.0
            poses = ca.layout_stack(vpos, n)
            for idx in range(n):
                a, b = prev[idx], poses[idx]
                # A wrap from fully-exited to back-of-stack is allowed only while invisible.
                wrapped = a.depth < -0.9 and b.depth > 3.0
                if wrapped:
                    self.assertLess(a.opacity, 0.02)
                    self.assertLess(b.opacity, 0.02)
                    continue
                if not a.visible and not b.visible:
                    continue
                jump = _pose_delta(a, b)
                max_jump = max(max_jump, jump)
                self.assertLess(
                    jump,
                    18.0,
                    msg=f"card {idx} jumped {jump:.2f} at vpos={vpos:.3f} depths {a.depth:.3f}->{b.depth:.3f}",
                )
            prev = poses
        self.assertLess(max_jump, 18.0)

    def test_settle_does_not_teleport_visible_card(self):
        n = 5
        before = ca.layout_stack(0.999, n)
        after = ca.layout_stack(1.0, n)
        for idx in range(n):
            a, b = before[idx], after[idx]
            if a.opacity < 0.02 and b.opacity < 0.02:
                continue
            self.assertLess(_pose_delta(a, b), 2.5, msg=f"settle snap on card {idx}")

    def test_back_card_fades_in_instead_of_popping(self):
        n = 5
        rest_back = ca.card_pose(ca.card_depth(4, 0.0, n))
        self.assertLess(rest_back.opacity, 0.05)
        mid = ca.card_pose(ca.card_depth(4, 0.5, n))
        self.assertGreater(mid.opacity, rest_back.opacity)

    def test_open_and_close_are_continuous(self):
        n = 4
        prev = ca.layout_stack(0.0, n, open_ease=0.0)
        for i in range(1, 61):
            ease = ca.ease_out_cubic(i / 60)
            poses = ca.layout_stack(0.0, n, open_ease=ease)
            for idx in range(n):
                if prev[idx].visible or poses[idx].visible:
                    self.assertLess(_pose_delta(prev[idx], poses[idx]), 16.0)
            prev = poses
        prev = ca.layout_stack(0.0, n, close_ease=1.0)
        for i in range(1, 61):
            close_ease = 1.0 - ca.ease_in_cubic(i / 60)
            poses = ca.layout_stack(0.0, n, close_ease=close_ease)
            for idx in range(n):
                if prev[idx].visible or poses[idx].visible:
                    self.assertLess(_pose_delta(prev[idx], poses[idx]), 16.0)
            prev = poses
        closed = ca.layout_stack(0.0, n, close_ease=0.0)
        self.assertTrue(all(p.opacity < 0.01 for p in closed))

    def test_front_index_and_shortest_jump(self):
        self.assertEqual(ca.front_index(0.0, 5), 0)
        self.assertEqual(ca.front_index(1.2, 5), 1)
        self.assertEqual(ca.front_index(4.6, 5), 0)
        self.assertEqual(ca.wrap_delta(4, 5), -1)
        self.assertEqual(ca.wrap_delta(-4, 5), 1)

    def test_single_window_stack_stays_put(self):
        poses = ca.layout_stack(0.0, 1)
        self.assertEqual(len(poses), 1)
        self.assertTrue(poses[0].visible)
        self.assertAlmostEqual(ca.card_depth(0, 3.7, 1), 0.0)

    def test_ease_endpoints(self):
        self.assertEqual(ca.ease_out_cubic(0.0), 0.0)
        self.assertEqual(ca.ease_out_cubic(1.0), 1.0)
        self.assertTrue(math.isclose(ca.ease_in_cubic(1.0), 1.0))
        self.assertGreater(ca.ease_out_cubic(0.2), 0.2)


if __name__ == "__main__":
    unittest.main()
