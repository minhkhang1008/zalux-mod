#!/usr/bin/env python3
"""Build supplemental Google Noto Color Emoji sprite sheet (Apache-2.0) for Zalux.

Collects all Unicode 9.0–15.1 fully-qualified base & expressive ZWJ emojis missing
from `ui/assets/emoji-map.json`, fetches static 64x64 RGBA PNGs from Google's
official Noto Emoji CDN (Apache-2.0), and packs them into:
  - ui/assets/emoji-noto-extra.webp (20 cols x N rows, 64x64 px/cell)
  - ui/assets/emoji-noto-extra.json (grid metadata + code, name, Zalo group, col, row)
"""

from concurrent.futures import ThreadPoolExecutor, as_completed
import io
import json
import math
import os
import re
import sys
import urllib.request
from PIL import Image

REPO_ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
ZALO_MAP_PATH = os.path.join(REPO_ROOT, "ui", "assets", "emoji-map.json")
OUT_WEBP = os.path.join(REPO_ROOT, "ui", "assets", "emoji-noto-extra.webp")
OUT_JSON = os.path.join(REPO_ROOT, "ui", "assets", "emoji-noto-extra.json")

UNICODE_EMOJI_TEST_URL = "https://unicode.org/Public/emoji/15.1/emoji-test.txt"
CELL_PX = 64
COLS = 20

GROUP_TO_ZALO = {
    "Smileys & Emotion": "Cảm xúc",
    "People & Body": "Con người",
    "Animals & Nature": "Tự nhiên",
    "Food & Drink": "Đồ ăn",
    "Activities": "Hoạt động",
    "Travel & Places": "Du lịch",
    "Objects": "Đồ vật",
    "Symbols": "Biểu tượng",
    "Flags": "Quốc gia",
}

SKIN_TONES = {0x1F3FB, 0x1F3FC, 0x1F3FD, 0x1F3FE, 0x1F3FF}
PERSON_ZWJ_SKIP = {
    0x2640, 0x2642, 0x1F468, 0x1F469, 0x1F9D1,
    0x1F46A, 0x1F46B, 0x1F46C, 0x1F46D, 0x1F91D,
}


def load_existing_unicode_keys():
    with open(ZALO_MAP_PATH, "r", encoding="utf-8") as f:
        emap = json.load(f)
    existing = set()
    for k in emap:
        if not k.isascii():
            existing.add(k)
            existing.add(k.replace("\ufe0f", ""))
    return existing


def collect_missing_emojis(existing):
    req = urllib.request.Request(
        UNICODE_EMOJI_TEST_URL, headers={"User-Agent": "zalux-emoji-builder/1.0"}
    )
    txt = urllib.request.urlopen(req, timeout=25).read().decode("utf-8")

    group = ""
    items = []
    for line in txt.splitlines():
        if line.startswith("# group:"):
            group = line.split(":", 1)[1].strip()
            continue
        if not line or line.startswith("#") or "; fully-qualified" not in line:
            continue
        if group not in GROUP_TO_ZALO:
            continue
        left, right = line.split(";", 1)
        cps = [int(h, 16) for h in left.strip().split()]
        if any(cp in SKIN_TONES for cp in cps):
            continue
        if 0x200D in cps and any(cp in PERSON_ZWJ_SKIP for cp in cps):
            continue
        seq = "".join(chr(c) for c in cps)
        stripped = seq.replace("\ufe0f", "")
        if seq in existing or stripped in existing:
            continue
        m = re.search(r"#\s+\S+\s+E[\d.]+\s+(.+)$", right)
        name = m.group(1).strip() if m else ""
        items.append((GROUP_TO_ZALO[group], cps, seq, name))
    return items


def noto_candidates(cps):
    no_fe0f = [c for c in cps if c != 0xFE0F]
    cands = ["_".join(f"{c:x}" for c in no_fe0f)]
    full = "_".join(f"{c:x}" for c in cps)
    if full != cands[0]:
        cands.append(full)
    return cands


def fetch_noto_png(idx, item):
    zalo_group, cps, seq, name = item
    for slug in noto_candidates(cps):
        # Try Google Fonts Noto Emoji static 512.png first (official Apache-2.0)
        urls = [
            f"https://fonts.gstatic.com/s/e/notoemoji/latest/{slug}/512.png",
            f"https://raw.githubusercontent.com/googlefonts/noto-emoji/main/png/128/emoji_u{slug}.png",
        ]
        for url in urls:
            try:
                req = urllib.request.Request(url, headers={"User-Agent": "zalux-emoji-builder/1.0"})
                with urllib.request.urlopen(req, timeout=15) as resp:
                    data = resp.read()
                im = Image.open(io.BytesIO(data)).convert("RGBA")
                im = im.resize((CELL_PX, CELL_PX), Image.LANCZOS)
                return (idx, im)
            except Exception:
                continue
    return (idx, None)


def main():
    existing = load_existing_unicode_keys()
    candidates = collect_missing_emojis(existing)
    print(f"Found {len(candidates)} missing Unicode 9.0-15.1 emojis; fetching Noto Color Emoji...")

    fetched = {}
    with ThreadPoolExecutor(max_workers=16) as pool:
        futs = [pool.submit(fetch_noto_png, i, it) for i, it in enumerate(candidates)]
        for fut in as_completed(futs):
            idx, im = fut.result()
            fetched[idx] = im

    valid = []
    skipped = []
    for i, it in enumerate(candidates):
        im = fetched.get(i)
        if im is not None:
            valid.append((it, im))
        else:
            skipped.append((it[2], it[3]))

    if skipped:
        print(f"Skipped {len(skipped)} unavailable icons: {skipped[:10]}")

    rows = math.ceil(len(valid) / COLS)
    sheet = Image.new("RGBA", (COLS * CELL_PX, rows * CELL_PX), (0, 0, 0, 0))
    meta_items = []

    for pos_idx, ((zalo_group, _cps, seq, name), im) in enumerate(valid):
        col = pos_idx % COLS
        row = pos_idx // COLS
        sheet.paste(im, (col * CELL_PX, row * CELL_PX))
        meta_items.append(
            {
                "code": seq,
                "name": name,
                "group": zalo_group,
                "col": col,
                "row": row,
            }
        )

    sheet.save(OUT_WEBP, "WEBP", quality=92, method=6)
    meta = {
        "cols": COLS,
        "rows": rows,
        "cell_px": CELL_PX,
        "source": "Google Noto Color Emoji (Apache-2.0)",
        "items": meta_items,
    }
    with open(OUT_JSON, "w", encoding="utf-8") as f:
        json.dump(meta, f, ensure_ascii=False, separators=(",", ":"))

    webp_kb = os.path.getsize(OUT_WEBP) / 1024.0
    json_kb = os.path.getsize(OUT_JSON) / 1024.0
    print(
        f"Built {len(valid)} emojis ({COLS}x{rows} @ {CELL_PX}px): "
        f"{OUT_WEBP} ({webp_kb:.1f} KiB), {OUT_JSON} ({json_kb:.1f} KiB)"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
