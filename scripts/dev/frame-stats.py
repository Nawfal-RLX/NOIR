#!/usr/bin/env python3
"""What changed between the frames of a recording.

    frame-stats.py FILE.raw WIDTH HEIGHT FPS

FILE.raw holds 8-bit grey frames one after the other (ffmpeg `-f rawvideo -pix_fmt gray`). Prints one JSON
object:

  frames    how many frames there are
  changed   frames that differ from the one before them by any visible amount
  big       frames in which more than 2 % of the picture changed (a repaint of the page, not a caret or a spinner)
  flashes   frames whose overall brightness jumps by more than 3 grey levels and is back within two frames:
            the signature of a flicker (the page goes dark or light for a moment and returns)
  meanChange / maxChange  the mean and the largest mean absolute difference between neighbouring frames
  maxDip    the deepest dip in overall brightness that recovers within about a second and a half (grey levels, 0-255):
            a picture that goes dark and fades back in is a dip; a cross-fade between two pictures is not
"""
import json
import sys

import numpy as np


def main() -> None:
    path, width, height, fps = sys.argv[1], int(sys.argv[2]), int(sys.argv[3]), float(sys.argv[4])
    size = width * height
    data = np.fromfile(path, dtype=np.uint8)
    n = data.size // size
    if n < 2:
        print(json.dumps({"frames": int(n), "changed": 0, "big": 0, "flashes": 0, "meanChange": 0.0, "maxChange": 0.0, "maxDip": 0.0}))
        return
    frames = data[: n * size].reshape(n, size).astype(np.int16)
    diff = np.abs(frames[1:] - frames[:-1])
    mean_change = diff.mean(axis=1)
    share_changed = (diff > 8).mean(axis=1)
    changed = int((mean_change > 0.02).sum())
    big = int((share_changed > 0.02).sum())
    level = frames.mean(axis=1)
    flashes = 0
    for i in range(1, n - 2):
        jump = abs(level[i] - level[i - 1])
        if jump > 3.0 and (abs(level[i + 1] - level[i - 1]) < jump * 0.5 or abs(level[i + 2] - level[i - 1]) < jump * 0.5):
            flashes += 1
    # a dip: the level at frame i lies below both the level a little before and the level a little after
    reach = max(2, int(round(fps * 0.75)))
    max_dip = 0.0
    for i in range(1, n - 1):
        before = level[max(0, i - reach)]
        after = level[min(n - 1, i + reach)]
        max_dip = max(max_dip, min(before, after) - level[i])
    print(
        json.dumps(
            {
                "frames": int(n),
                "changed": changed,
                "big": big,
                "flashes": flashes,
                "meanChange": round(float(mean_change.mean()), 4),
                "maxChange": round(float(mean_change.max()), 3),
                "maxDip": round(float(max_dip), 2),
            }
        )
    )


if __name__ == "__main__":
    main()
