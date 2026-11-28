#!/usr/bin/env python3
"""Renders .github/assets/demo.gif, a replay of two worktrees being set up.

    pip install pillow
    python3 scripts/demo-gif.py

The transcript below is real output from a repo with one Postgres and one Redis
database, run from the main worktree in ~/code/shop, with the waits shortened.
Colors follow the Style calls in src/commands.rs. The GIF is drawn at twice the
760px it is shown at; DEMO_SCALE=1 writes it at 760px. Set DEMO_FONT and
DEMO_FONT_BOLD to use another monospace font; it needs the ● glyph.
"""

import os
import sys
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

WIDTH = 760
SCALE = int(os.environ.get("DEMO_SCALE", "2"))
ROWS = 25
FONT_SIZE = 13
LINE = 20
PAD_X = 22
PAD_Y = 16
BAR = 36

BG = "#0c0c10"
BAR_BG = "#141418"
BORDER = "#27272a"
FG = "#e4e4e7"
DIM = "#71717a"
GREEN = "#4ade80"
CYAN = "#67d4f5"
TEAL = "#2dd4bf"
DOT = "#3f3f46"

FONT_DIRS = [
    "/usr/share/fonts/truetype/jetbrains-mono",
    "/Library/Fonts",
    str(Path.home() / "Library/Fonts"),
    str(Path.home() / ".local/share/fonts"),
]


def load_font(env, filename):
    candidates = [os.environ.get(env)] + [f"{d}/{filename}" for d in FONT_DIRS]
    for path in candidates:
        if path and os.path.exists(path):
            return ImageFont.truetype(path, FONT_SIZE * SCALE)
    sys.exit(f"{filename} not found. Install JetBrains Mono or set {env}.")


REGULAR = load_font("DEMO_FONT", "JetBrainsMono-Regular.ttf")
BOLD = load_font("DEMO_FONT_BOLD", "JetBrainsMono-Bold.ttf")
CHAR_W = REGULAR.getlength("M")


def span(text, color=FG, bold=False):
    return (text, color, bold)


def head(slug, slot):
    return [span("spurline", bold=True), span(f" {slug}", CYAN), span(f"  slot {slot}")]


def row(label, value, note="", bold_value=False):
    line = [span(f"  {label:<8}", DIM), span("  ")]
    if bold_value:
        name, number = value.rsplit(" ", 1)
        line += [span(f"{name} "), span(number, bold=True)]
    else:
        line.append(span(value))
    if note:
        line.append(span(f"  {note}", DIM))
    return line


def worktree(slug, slot, port, database):
    return [
        head(slug, slot),
        [],
        row("ports", f"PORT {port}", bold_value=True),
        row("copied", ".env from the main worktree"),
        row("redis", f"redis/{slot}", f"database {slot}"),
        row("postgres", database, "copy of shop_dev"),
        row("env", "3 vars in .env.local"),
        [],
    ]


STEPS = [
    (
        "git worktree add ../shop-checkout -b feat/checkout",
        worktree("feat-checkout", 1, 3100, "shop_dev_feat_checkout"),
    ),
    (
        "git worktree add ../shop-cart -b fix/cart-total",
        worktree("fix-cart-total", 2, 3200, "shop_dev_fix_cart_total"),
    ),
]

LS = [
    [span("   SLOT  BRANCH          PORT  DATA                              PATH", DIM)],
    [span("●", GREEN), span("  0     main            3000  -                                 ~/code/shop")],
    [span("   1     feat/checkout   3100  shop_dev_feat_checkout, redis/1   ~/code/shop-checkout")],
    [span("   2     fix/cart-total  3200  shop_dev_fix_cart_total, redis/2  ~/code/shop-cart")],
]


def prompt(typed, cursor=True):
    line = [span("$ ", TEAL, True), span(typed)]
    if cursor:
        line.append(span("█", DIM))
    return line


def render(lines):
    s = SCALE
    height = BAR + PAD_Y * 2 + ROWS * LINE
    img = Image.new("RGB", (WIDTH * s, height * s), BG)
    d = ImageDraw.Draw(img)
    d.rectangle([0, 0, WIDTH * s, BAR * s], fill=BAR_BG)
    d.line([0, BAR * s, WIDTH * s, BAR * s], fill=BORDER, width=s)
    for i in range(3):
        cx, cy, r = (22 + i * 20) * s, BAR * s // 2, 6 * s
        d.ellipse([cx - r, cy - r, cx + r, cy + r], fill=DOT)
    title = "~/code/shop"
    d.text(((WIDTH * s - REGULAR.getlength(title)) / 2, BAR * s / 2), title, font=REGULAR, fill=DIM, anchor="lm")
    d.rectangle([0, 0, WIDTH * s - 1, height * s - 1], outline=BORDER, width=s)

    for n, line in enumerate(lines[-ROWS:]):
        x = PAD_X * s
        y = (BAR + PAD_Y + n * LINE + LINE / 2) * s
        for text, color, bold in line:
            d.text((x, y), text, font=BOLD if bold else REGULAR, fill=color, anchor="lm")
            x += CHAR_W * len(text)
    return img


def shared_palette():
    """Every text color faded into both backgrounds, so antialiased edges keep their hue."""

    def rgb(value):
        return tuple(int(value[i : i + 2], 16) for i in (1, 3, 5))

    steps = 10
    colors = []
    for back in (BG, BAR_BG):
        for front in (FG, DIM, GREEN, CYAN, TEAL, BORDER, DOT):
            for i in range(steps + 1):
                t = i / steps
                colors.append(tuple(round(b + (f - b) * t) for f, b in zip(rgb(front), rgb(back))))
    colors = list(dict.fromkeys(colors))[:256]
    img = Image.new("P", (1, 1))
    img.putpalette([channel for color in colors for channel in color])
    return img


def type_command(frames, screen, command, pause):
    frames.append((screen + [prompt("")], pause))
    for end in range(2, len(command) + 2, 2):
        frames.append((screen + [prompt(command[:end])], 55))
    frames.append((screen + [prompt(command)], 450))
    screen.append(prompt(command, cursor=False))


def build():
    """Returns (lines, milliseconds) for every frame."""
    frames = []
    screen = []
    pause = 900
    for command, output in STEPS:
        type_command(frames, screen, command, pause)
        # spurline prints its summary in one go, once the databases are cloned.
        frames.append((list(screen), 1100))
        screen += output
        pause = 2200

    type_command(frames, screen, "spurline ls", pause)
    frames.append((list(screen), 300))
    screen += LS + [[]]
    frames.append((screen + [prompt("")], 7000))
    return frames


def main():
    out = Path(__file__).resolve().parent.parent / ".github/assets/demo.gif"
    frames = build()
    palette_src = shared_palette()
    images = [render(lines).quantize(palette=palette_src, dither=Image.Dither.NONE) for lines, _ in frames]
    out.parent.mkdir(parents=True, exist_ok=True)
    images[0].save(
        out,
        save_all=True,
        append_images=images[1:],
        duration=[ms for _, ms in frames],
        loop=0,
        optimize=True,
    )
    print(f"{out}  {images[0].width}x{images[0].height}  {len(images)} frames  {out.stat().st_size // 1024} KB")


if __name__ == "__main__":
    main()
