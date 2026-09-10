#!/usr/bin/env python3
"""把 spike 的 report-*.json 汇总成一张判定表。

判定口径（全部相对化，不假设绝对色值——显示器 ICC 色彩管理会让 #ff0000 采到
(255,32,25) 这种值，绝对比较会误判）：
- 基准色：`baseonly`（或退而求其次 `disc`，它的覆盖层是幽灵窗口，屏幕上只有垫底层）。
- 覆盖层可见（renders）：屏幕采样点偏离基准色，且与覆盖层自拍(PrintWindow)一致。
- 鼠标穿透（click_through）：WindowFromPoint 的顶层祖先 == 垫底层窗口 且 SendInput
  的真实点击被垫底层页面收到（#clicked=N）。
"""
import glob
import json
import os
import sys

BASE_POINTS = ["OUT_TL", "OUT_TR", "OUT_BL", "OUT_BR", "IN_TL", "IN_BR"]


def load(out_dir, case):
    p = os.path.join(out_dir, f"report-{case}.json")
    if not os.path.exists(p):
        return None
    with open(p, encoding="utf-8") as f:
        return json.load(f)


def dist(a, b):
    return max(abs(x - y) for x, y in zip(a, b))


def main():
    out = sys.argv[1] if len(sys.argv) > 1 else "."
    cases = sorted(
        os.path.basename(p)[len("report-") : -len(".json")] for p in glob.glob(os.path.join(out, "report-*.json"))
    )
    reports = {c: load(out, c) for c in cases}

    gt_report = reports.get("baseonly") or reports.get("disc")
    if gt_report is None:
        print("no baseonly/disc report; cannot establish ground truth")
        return
    gt = {k: tuple(v["screen_a"]) for k, v in gt_report["pixels"].items()}
    print("== 基准色（垫底层，未被覆盖层影响）==")
    for k in BASE_POINTS:
        print(f"   {k:12s} {gt[k]}")

    print()
    hdr = f"{'case':16s} {'EX':>10s} {'L':>1s} {'T':>1s} {'render':>6s} {'ct_hit':>6s} {'ct_click':>8s} {'paint':>5s}  center/screen"
    print(hdr)
    print("-" * len(hdr))
    for c in cases:
        r = reports[c]
        if r is None:
            continue
        ex = r["overlay_exstyle"]
        px = r["pixels"]
        # 覆盖层是否真的画在屏幕上
        if c in ("disc", "disc_nolayered", "layer_lwa"):
            # 实心圆：圆内应等于自拍色，圆外应等于基准
            self_col = tuple(px["IN_TL"]["self"])
            in_ok = dist(tuple(px["IN_TL"]["screen_a"]), self_col) <= 8 and dist(
                tuple(px["IN_BR"]["screen_a"]), self_col
            ) <= 8
            out_ok = all(dist(tuple(px[k]["screen_a"]), gt[k]) <= 8 for k in ["OUT_TL", "OUT_TR", "OUT_BL", "OUT_BR"])
            render = "yes" if in_ok and out_ok else ("partial" if in_ok else "no")
        elif c in ("opaque", "opaque_ct"):
            base_visible = any(dist(tuple(px[k]["screen_a"]), gt[k]) <= 8 for k in BASE_POINTS)
            render = "no(base)" if base_visible else "yes"
        elif c == "ring_region":
            hole_ok = dist(tuple(px["IN_TL"]["screen_a"]), gt["IN_TL"]) <= 8
            ring_ok = all(sum(tuple(px[k]["screen_a"])) <= 40 for k in ["OUT_TL", "OUT_TR", "OUT_BL", "OUT_BR"])
            render = "hole+ring" if hole_ok and ring_ok else ("hole" if hole_ok else "no")
        else:
            # 半透明 veil：屏幕上必须既不是基准、也不是纯覆盖色
            changed = sum(1 for k in BASE_POINTS if dist(tuple(px[k]["screen_a"]), gt[k]) > 12)
            render = "yes" if changed >= 5 else "no"
        hit = r["hit_test"]["center"]
        ct_hit = "yes" if hit["root_is_base"] else ("overlay" if hit["root_is_overlay"] else "?")
        ct_click = "yes" if r["click"]["base_received_click"] else "no"
        paint = "moved" if r["screen_frame_changed"] else "same"
        center = tuple(px["IN_TL"]["screen_a"])
        selfc = tuple(px["IN_TL"]["self"])
        print(
            f"{c:16s} {ex['raw']:>10s} {int(ex['LAYERED'])} {int(ex['TRANSPARENT'])} "
            f"{render:>6s} {ct_hit:>6s} {ct_click:>8s} {paint:>5s}  screen={center} self={selfc}"
        )

    print()
    print("== 明细 ==")
    for c in cases:
        r = reports[c]
        if r is None:
            continue
        print(f"[{c}] layout={r['layout']} visible={r['visible']}")
        print(f"    rect={r['window_rect']} region={r.get('region_hole')}")
        print(
            f"    hit center: {r['hit_test']['center']['class']} root_is_base={r['hit_test']['center']['root_is_base']}"
            f" root_is_overlay={r['hit_test']['center']['root_is_overlay']}"
        )
        print(
            f"    click: sent={r['click']['sendinput_count']} received={r['click']['base_received_click']}"
            f" frag={r['click']['base_frag_after']!r} fg {r['foreground']['before']}->{r['foreground']['after']}"
        )
        for k in BASE_POINTS:
            v = r["pixels"][k]
            print(f"      {k:8s} screen={tuple(v['screen_a'])} b={tuple(v['screen_b'])} self={tuple(v['self'])} gt={gt[k]}")


if __name__ == "__main__":
    main()
