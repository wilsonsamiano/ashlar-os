"""Cascade 3D animation math — continuous card poses for 60 FPS flips.

Kept free of GTK so layout continuity can be unit-tested without a compositor.
"""

from __future__ import annotations

from dataclasses import dataclass

CARD_W = 430.0
CARD_H = 285.0
STAGE_W = 760.0
STAGE_H = 440.0
FRONT_X = 255.0
FRONT_Y = 128.0
DEPTH_DX = 56.0
DEPTH_DY = 28.0
DEPTH_DW = 34.0
DEPTH_DH = 22.0
MAX_BACK_DEPTH = 4.0
EXIT_DX = 145.0
EXIT_DY = 68.0
EXIT_DW = 48.0
EXIT_DH = 32.0
OPEN_MS = 240.0
FLIP_MS = 380.0
CLOSE_MS = 200.0
OPEN_SCALE = 0.88
OPEN_DX = 38.0
OPEN_DY = 20.0


def clamp(value: float, lo: float = 0.0, hi: float = 1.0) -> float:
    return lo if value < lo else hi if value > hi else value


def ease_out_cubic(t: float) -> float:
    u = 1.0 - clamp(t)
    return 1.0 - u * u * u


def ease_in_cubic(t: float) -> float:
    u = clamp(t)
    return u * u * u


def ease_in_out_cubic(t: float) -> float:
    u = clamp(t)
    if u < 0.5:
        return 4.0 * u * u * u
    return 1.0 - ((-2.0 * u + 2.0) ** 3) / 2.0


def wrap_delta(delta: float, n: int) -> float:
    """Shortest signed circular distance in (-n/2, n/2]."""
    if n <= 0:
        return 0.0
    half = n / 2.0
    wrapped = (delta + half) % n - half
    if wrapped == -half:
        return half
    return wrapped


def card_depth(idx: int, vpos: float, n: int) -> float:
    """Signed stack depth: 0 is front, positive is behind, negative is exiting.

    A card that has just passed the front stays on the negative (exit) side
    until it is fully faded, then reappears at the back of the stack.
    """
    if n <= 1:
        return 0.0
    depth = (idx - vpos) % n
    if depth > n - 1.0:
        depth -= n
    return depth


def front_index(vpos: float, n: int) -> int:
    if n <= 0:
        return 0
    return int(round(vpos)) % n


@dataclass(frozen=True)
class CardPose:
    x: float
    y: float
    scale_x: float
    scale_y: float
    opacity: float
    visible: bool
    front: bool
    depth: float


def card_pose(depth: float, open_ease: float = 1.0, close_ease: float = 1.0) -> CardPose:
    """Compute a continuous pose. `close_ease` is 1 while open and 0 when closed."""
    open_ease = clamp(open_ease)
    close_ease = clamp(close_ease)
    life = open_ease * close_ease

    if depth >= 0.0:
        width = (CARD_W - depth * DEPTH_DW) * (OPEN_SCALE + (1.0 - OPEN_SCALE) * open_ease)
        height = (CARD_H - depth * DEPTH_DH) * (OPEN_SCALE + (1.0 - OPEN_SCALE) * open_ease)
        x = FRONT_X - depth * DEPTH_DX - (1.0 - open_ease) * OPEN_DX
        y = FRONT_Y - depth * DEPTH_DY - (1.0 - open_ease) * OPEN_DY
        stack_opacity = clamp((MAX_BACK_DEPTH - max(0.0, depth)) / MAX_BACK_DEPTH)
        opacity = stack_opacity * life
        visible = depth < MAX_BACK_DEPTH and opacity > 0.004
    else:
        exit_t = -depth
        width = CARD_W + exit_t * EXIT_DW
        height = CARD_H + exit_t * EXIT_DH
        x = FRONT_X + exit_t * EXIT_DX
        y = FRONT_Y + exit_t * EXIT_DY
        opacity = clamp(1.0 - exit_t * 1.08) * life
        visible = exit_t < 1.02 and opacity > 0.004

    # Close/open also recede slightly so dismiss does not snap off-screen.
    if close_ease < 1.0:
        recede = 1.0 - close_ease
        x += recede * 28.0
        y += recede * 18.0
        width *= 0.92 + 0.08 * close_ease
        height *= 0.92 + 0.08 * close_ease

    scale_x = max(0.05, width / CARD_W)
    scale_y = max(0.05, height / CARD_H)
    is_front = visible and -0.18 <= depth <= 0.42
    return CardPose(
        x=x,
        y=y,
        scale_x=scale_x,
        scale_y=scale_y,
        opacity=opacity,
        visible=visible,
        front=is_front,
        depth=depth,
    )


def layout_stack(vpos: float, n: int, open_ease: float = 1.0, close_ease: float = 1.0) -> list[CardPose]:
    return [card_pose(card_depth(i, vpos, n), open_ease, close_ease) for i in range(n)]


def paint_order(poses: list[CardPose]) -> list[int]:
    """Back-to-front indices so the exiting/front card paints last."""
    return sorted(range(len(poses)), key=lambda i: -poses[i].depth)
