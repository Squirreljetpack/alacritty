#!/usr/bin/env bash
# Release-mode performance report comparing alacritty_terminal (VTE + Term) and
# crossfont (glyph + fallback rasterization) across git revisions or WORKTREE.
#
# Usage:
#   ./scripts/bench-perf-report.sh [--out FILE] [LABEL=CMDSPACE_REF:CROSSFONT_REF ...]
#
# Example:
#   ./scripts/bench-perf-report.sh \
#     before=0f9b44d5:1c607c8 \
#     now=a86b1cb2:0b781f4 \
#     after=WORKTREE:WORKTREE

set -euo pipefail

SCRIPT_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
REPO_ROOT=$(cd "$SCRIPT_DIR/.." && pwd)
CROSSFONT_ROOT=$(cd "$REPO_ROOT/../crossfont" && pwd)

OUT_FILE=""
SPECS=()
while [ $# -gt 0 ]; do
    case "$1" in
        --out)
            if [ $# -lt 2 ]; then
                echo "error: --out requires a file path" >&2
                exit 2
            fi
            OUT_FILE="$2"
            shift 2
            ;;
        --help|-h)
            sed -n '2,12p' "$0"
            exit 0
            ;;
        *)
            SPECS+=("$1")
            shift
            ;;
    esac
done

if [ ${#SPECS[@]} -eq 0 ]; then
    SPECS=("before=0f9b44d5:1c607c8" "now=WORKTREE:WORKTREE")
fi

WORK_ROOT=$(mktemp -d /tmp/cs-perf-bench.XXXXXX)
TARGET_DIR="${CARGO_TARGET_DIR:-${CARGO_BUILD_BUILD_DIR:-/tmp/cs-perf-target}}"
CLEANUP_WORKTREES=()

cleanup() {
    for entry in "${CLEANUP_WORKTREES[@]+"${CLEANUP_WORKTREES[@]}"}"; do
        local repo="${entry%%|*}"
        local wt="${entry#*|}"
        git -C "$repo" worktree remove --force "$wt" 2>/dev/null || rm -rf "$wt"
    done
    rm -rf "$WORK_ROOT"
}
trap cleanup EXIT

write_harness() {
    local dir="$1"
    local cmd_dir="$2"
    local cf_dir="$3"

    mkdir -p "$dir/src"
    cp "$cmd_dir/Cargo.lock" "$dir/Cargo.lock"

    cat >"$dir/Cargo.toml" <<EOF
[package]
name = "cs-perf-bench"
version = "0.1.0"
edition = "2024"

[dependencies]
alacritty_terminal = { path = "$cmd_dir/alacritty_terminal" }
crossfont = { path = "$cf_dir" }

[patch.crates-io]
crossfont = { path = "$cf_dir" }
EOF

    cat >"$dir/src/main.rs" <<'EOF'
use std::hint::black_box;
use std::time::Instant;

use alacritty_terminal::event::VoidListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};
use crossfont::{FontDesc, GlyphKey, Rasterize, Rasterizer, Size, Slant, Style, Weight};

struct BenchSize;

impl Dimensions for BenchSize {
    fn total_lines(&self) -> usize {
        10_000
    }

    fn screen_lines(&self) -> usize {
        48
    }

    fn columns(&self) -> usize {
        120
    }
}

fn repeat_to_bytes(pattern: &str, target_bytes: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(target_bytes + pattern.len());
    while out.len() < target_bytes {
        out.extend_from_slice(pattern.as_bytes());
    }
    out
}

fn bench_vte<F>(name: &str, payload: &[u8], iters: usize, mut after_feed: F)
where
    F: FnMut(&Term<VoidListener>),
{
    let mut samples_ns = Vec::with_capacity(iters);

    // Warmup.
    {
        let mut term = Term::new(Config::default(), &BenchSize, VoidListener);
        let mut processor: Processor<StdSyncHandler> = Processor::new();
        processor.advance(&mut term, payload);
        after_feed(&term);
    }

    for _ in 0..iters {
        let mut term = Term::new(Config::default(), &BenchSize, VoidListener);
        let mut processor: Processor<StdSyncHandler> = Processor::new();
        let start = Instant::now();
        processor.advance(&mut term, black_box(payload));
        after_feed(black_box(&term));
        samples_ns.push(start.elapsed().as_nanos() as f64);
    }

    samples_ns.sort_by(|a, b| a.total_cmp(b));
    let median_ns = samples_ns[samples_ns.len() / 2];
    let mb_per_sec = (payload.len() as f64 / (1024.0 * 1024.0)) / (median_ns / 1e9);
    let median_ms = median_ns / 1e6;
    println!("{name}\t{mb_per_sec:.2}\tMB/s\t{median_ms:.2} ms");
}

fn bench_crossfont(name: &str, chars: &[char], repeats: usize, iters: usize) {
    let desc = FontDesc::new(
        "monospace",
        Style::Description { slant: Slant::Normal, weight: Weight::Normal },
    );
    let size = Size::new(12.0);
    let mut samples_ns = Vec::with_capacity(iters);

    // Warmup.
    {
        let mut rast = Rasterizer::new().expect("rasterizer");
        let font_key = rast.load_font(&desc, size).expect("load monospace");
        for &c in chars {
            let _ = black_box(rast.get_glyph(GlyphKey { character: c, font_key, size }));
        }
    }

    for _ in 0..iters {
        let start = Instant::now();
        for _ in 0..repeats {
            let mut rast = Rasterizer::new().expect("rasterizer");
            let font_key = rast.load_font(&desc, size).expect("load monospace");
            for &c in chars {
                let _ = black_box(rast.get_glyph(GlyphKey { character: c, font_key, size }));
            }
        }
        samples_ns.push(start.elapsed().as_nanos() as f64);
    }

    report_glyphs(name, chars, repeats, samples_ns);
}

/// Glyph rasterization alone: the rasterizer and font are loaded outside of the timed loop.
fn bench_crossfont_glyphs(name: &str, chars: &[char], repeats: usize, iters: usize) {
    let desc = FontDesc::new(
        "monospace",
        Style::Description { slant: Slant::Normal, weight: Weight::Normal },
    );
    let size = Size::new(12.0);
    let mut rast = Rasterizer::new().expect("rasterizer");
    let font_key = rast.load_font(&desc, size).expect("load monospace");
    let mut samples_ns = Vec::with_capacity(iters);

    // Warmup.
    for &c in chars {
        let _ = black_box(rast.get_glyph(GlyphKey { character: c, font_key, size }));
    }

    for _ in 0..iters {
        let start = Instant::now();
        for _ in 0..repeats {
            for &c in chars {
                let _ = black_box(rast.get_glyph(GlyphKey { character: c, font_key, size }));
            }
        }
        samples_ns.push(start.elapsed().as_nanos() as f64);
    }

    report_glyphs(name, chars, repeats, samples_ns);
}

fn report_glyphs(name: &str, chars: &[char], repeats: usize, mut samples_ns: Vec<f64>) {
    samples_ns.sort_by(|a, b| a.total_cmp(b));
    let median_ns = samples_ns[samples_ns.len() / 2];
    let total_glyphs = (chars.len() * repeats) as f64;
    let glyphs_per_sec = total_glyphs / (median_ns / 1e9);
    let median_ms = median_ns / 1e6;
    println!("{name}\t{glyphs_per_sec:.1}\tglyphs/s\t{median_ms:.2} ms");
}

fn main() {
    let ascii_line =
        "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ_+-=[]{}()<>:;.,/ \r\n";
    let ascii_payload = repeat_to_bytes(ascii_line, 8 * 1024 * 1024);

    let sgr_line =
        "\x1b[38;2;120;200;255mINFO\x1b[0m \x1b[1;32mmodule::worker\x1b[0m processed 128 items in 1.24ms [ok]\r\n";
    let sgr_payload = repeat_to_bytes(sgr_line, 4 * 1024 * 1024);

    let cjk_line = "日本語テスト文字列：漢字とひらがなとカタカナMixed1234567890\r\n";
    let cjk_payload = repeat_to_bytes(cjk_line, 4 * 1024 * 1024);

    let emoji_line = "👨‍👩‍👧‍👦 🇨🇦 ❤️ 👍🏻 1️⃣ ｶﾞ 👩‍💻 🇺🇸 ⚠︎ 🏳️‍🌈\r\n";
    let emoji_payload = repeat_to_bytes(emoji_line, 2 * 1024 * 1024);

    let combining_line = "re\u{0301}sume\u{0301} nai\u{0308}ve co\u{0308}operate a\u{0302}\u{0323}bcde\u{0301}\r\n";
    let combining_payload = repeat_to_bytes(combining_line, 2 * 1024 * 1024);

    bench_vte("vte_ascii_8mb", &ascii_payload, 7, |term| {
        black_box(term.grid().cursor.point);
    });
    bench_vte("vte_sgr_4mb", &sgr_payload, 7, |term| {
        black_box(term.grid().cursor.point);
    });
    bench_vte("vte_cjk_4mb", &cjk_payload, 7, |term| {
        black_box(term.grid().cursor.point);
    });
    bench_vte("vte_emoji_zwj_2mb", &emoji_payload, 7, |term| {
        black_box(term.grid().cursor.point);
    });
    bench_vte("vte_combining_2mb", &combining_payload, 7, |term| {
        black_box(term.grid().cursor.point);
    });

    let ascii_chars: Vec<char> = (' '..='~').collect();
    let fallback_chars: Vec<char> = vec![
        '\u{e0a0}', '\u{e0b0}', '\u{f015}', '\u{f121}', '\u{e7a8}', '\u{f07b}', '\u{f489}',
        '\u{f002}', '\u{f013}', '\u{f0e7}', '\u{2600}', '\u{2605}', '\u{2713}', '\u{2717}',
        '\u{2318}', '\u{28ff}', '\u{2680}', '\u{1f701}', '\u{2192}', '\u{21d2}',
    ];

    bench_crossfont("cf_ascii_95_x10", &ascii_chars, 10, 5);
    bench_crossfont("cf_fallback_20_x10", &fallback_chars, 10, 5);
    bench_crossfont_glyphs("cf_get_glyph_ascii_95", &ascii_chars, 200, 5);
    bench_crossfont_glyphs("cf_get_glyph_fallback_20", &fallback_chars, 200, 5);
}
EOF
}

checkout_pair() {
    local idx="$1"
    local cmd_ref="$2"
    local cf_ref="$3"
    local pair_dir="$WORK_ROOT/pair_$idx"
    mkdir -p "$pair_dir"

    if [ "$cmd_ref" = "WORKTREE" ]; then
        CMD_DIR="$REPO_ROOT"
    else
        CMD_DIR="$pair_dir/commandspace"
        git -C "$REPO_ROOT" worktree add --detach "$CMD_DIR" "$cmd_ref" >/dev/null
        CLEANUP_WORKTREES+=("$REPO_ROOT|$CMD_DIR")
    fi

    if [ "$cf_ref" = "WORKTREE" ]; then
        CF_DIR="$CROSSFONT_ROOT"
    else
        CF_DIR="$pair_dir/crossfont"
        git -C "$CROSSFONT_ROOT" worktree add --detach "$CF_DIR" "$cf_ref" >/dev/null
        CLEANUP_WORKTREES+=("$CROSSFONT_ROOT|$CF_DIR")
    fi
}

LABELS=()
RESULTS_FILES=()

idx=0
for spec in "${SPECS[@]}"; do
    label="${spec%%=*}"
    refs="${spec#*=}"
    cmd_ref="${refs%%:*}"
    cf_ref="${refs#*:}"

    checkout_pair "$idx" "$cmd_ref" "$cf_ref"

    harness_dir="$WORK_ROOT/harness_$idx"
    write_harness "$harness_dir" "$CMD_DIR" "$CF_DIR"

    echo "Building release benchmark for '$label' ($cmd_ref / $cf_ref)..." >&2
    CARGO_TARGET_DIR="$TARGET_DIR" cargo build --release --manifest-path "$harness_dir/Cargo.toml" --quiet

    out_txt="$WORK_ROOT/res_$idx.tsv"
    echo "Running benchmark for '$label'..." >&2
    "$TARGET_DIR/release/cs-perf-bench" >"$out_txt"

    LABELS+=("$label")
    RESULTS_FILES+=("$out_txt")
    idx=$((idx + 1))
done

REPORT=$(python3 - "$WORK_ROOT" "${LABELS[@]}" <<'PYEOF'
import os, sys

work_root = sys.argv[1]
labels = sys.argv[2:]
data = []
benchmarks = []
units = {}

for i, label in enumerate(labels):
    path = os.path.join(work_root, f"res_{i}.tsv")
    rows = {}
    with open(path) as f:
        for line in f:
            name, val, unit, raw = line.rstrip("\n").split("\t")
            rows[name] = (float(val), unit, raw)
            if name not in units:
                benchmarks.append(name)
                units[name] = unit
    data.append(rows)

lines = []
lines.append("# CommandSpace + Crossfont Performance Report\n")
lines.append("Release-mode median throughput (`vte::ansi::Processor::advance` into `Term`, and `crossfont::Rasterizer::get_glyph`).\n")
header = "| Benchmark | Unit | " + " | ".join(labels)
if len(labels) > 1:
    header += " | " + " | ".join(f"{l} vs {labels[0]}" for l in labels[1:])
header += " |"
sep = "|---|---:|" + "|".join(["---:"] * len(labels))
if len(labels) > 1:
    sep += "|" + "|".join(["---:"] * (len(labels) - 1))
sep += "|"
lines.append(header)
lines.append(sep)

for b in benchmarks:
    base_val = data[0][b][0]
    row = f"| `{b}` | {units[b]} | " + " | ".join(f"{d[b][0]:.2f} ({d[b][2]})" for d in data)
    if len(labels) > 1:
        deltas = []
        for d in data[1:]:
            pct = ((d[b][0] - base_val) / base_val) * 100.0 if base_val else 0.0
            deltas.append(f"{pct:+.1f}%")
        row += " | " + " | ".join(deltas)
    row += " |"
    lines.append(row)

print("\n".join(lines))
PYEOF
)

echo "$REPORT"
if [ -n "$OUT_FILE" ]; then
    printf '%s\n' "$REPORT" >"$OUT_FILE"
    echo "Report written to $OUT_FILE" >&2
fi
