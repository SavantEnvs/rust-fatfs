#!/usr/bin/env bash
#
# rust-fatfs/mayhem/test.sh — the PATCH-grade behavioral oracle. Combines:
#   1. mayhem/kat/kat_probe — the REQUIRED oracle (netnew-worker-prompt.md §4). It is a
#      dynamically-linked binary invoked directly from bash and asserts EXACT known-answer values
#      (file contents/lengths, volume label, volume serial number) parsed from the project's own
#      fixture image (resources/fat12.img). `cargo test` alone is explicitly FORBIDDEN as the sole
#      oracle here — invoking kat_probe from bash means the comparison happens where the sabotage
#      LD_PRELOAD shim cannot hide (bash/coreutils are whitelisted; the probe process itself is
#      not, and a neutered/`_exit(0)`'d probe simply produces none of the marker lines below).
#   2. `cargo test --lib` — the crate's own unit-test suite (already precompiled by build.sh with
#      matching flags, so this just RUNS — no recompile here), for extra regression signal on top
#      of the KAT assertions.
# exit 0 iff every KAT marker is present AND kat_probe exits 0 AND cargo test reports 0 failures.
# Emits a CTRF summary.
set -uo pipefail
[ -n "${SOURCE_DATE_EPOCH:-}" ] || unset SOURCE_DATE_EPOCH
: "${SRC:=/mayhem}"
: "${MAYHEM_JOBS:=$(nproc)}"
cd "$SRC"

# emit_ctrf <tool> <passed> <failed> [skipped] [pending] [other]
emit_ctrf() {
  local tool="$1" passed="$2" failed="$3" skipped="${4:-0}" pending="${5:-0}" other="${6:-0}"
  local tests=$(( passed + failed + skipped + pending + other ))
  cat > "${CTRF_REPORT:-$SRC/ctrf-report.json}" <<JSON
{
  "results": {
    "tool": { "name": "$tool" },
    "summary": {
      "tests": $tests,
      "passed": $passed,
      "failed": $failed,
      "pending": $pending,
      "skipped": $skipped,
      "other": $other
    }
  }
}
JSON
  printf 'CTRF {"results":{"tool":{"name":"%s"},"summary":{"tests":%d,"passed":%d,"failed":%d,"pending":%d,"skipped":%d,"other":%d}}}\n' \
    "$tool" "$tests" "$passed" "$failed" "$pending" "$skipped" "$other"
  [ "$failed" -eq 0 ]
}

kat_passed=0
kat_failed=0

# --- 1. KAT probe: exact-value oracle -----------------------------------------------------------
echo "=== running mayhem/kat/kat_probe (known-answer assertions against resources/fat12.img) ==="
if [ ! -x /mayhem/kat_probe ]; then
  echo "ERROR: /mayhem/kat_probe not found or not executable — build.sh should have produced it" >&2
  kat_out=""
  kat_rc=127
else
  kat_out="$(/mayhem/kat_probe 2>&1)"
  kat_rc=$?
fi
echo "$kat_out"

# Each expected marker is an EXACT, fixed string (grep -F) — literal file content lengths, the
# volume label baked in by scripts/create-test-img.sh (`mkfs.vfat -n "Test!"`), and the volume
# serial number (`mkfs.vfat -i 12345678`). A missing/altered marker is a real failure, not a skip.
declare -a EXPECTED_MARKERS=(
  "KAT1_SHORT_OK len=14"
  "KAT2_LONG_OK len=14000"
  "KAT3_VOLLABEL_OK label=Test!"
  "KAT4_VOLID_OK id=0x12345678"
  "KAT5_NESTED_OK len=14"
  "KAT6_LFN_OK len=14"
  "KAT_ALL_OK n=6"
)
for marker in "${EXPECTED_MARKERS[@]}"; do
  if printf '%s\n' "$kat_out" | grep -qF -- "$marker"; then
    kat_passed=$((kat_passed + 1))
  else
    kat_failed=$((kat_failed + 1))
    echo "MISSING KAT marker: $marker" >&2
  fi
done
if [ "$kat_rc" -ne 0 ]; then
  echo "kat_probe exited $kat_rc (expected 0)" >&2
  kat_failed=$((kat_failed + 1))
fi

# --- 2. cargo test --lib: supplementary regression signal ---------------------------------------
echo "=== running cargo test --lib (precompiled by build.sh) ==="
cargo_out="$(RUSTFLAGS="" cargo test --lib --no-fail-fast --jobs "$MAYHEM_JOBS" 2>&1)"
cargo_rc=$?
echo "$cargo_out"

cargo_passed=0; cargo_failed=0; cargo_skipped=0
while read -r p f s; do
  cargo_passed=$((cargo_passed + p)); cargo_failed=$((cargo_failed + f)); cargo_skipped=$((cargo_skipped + s))
done < <(printf '%s\n' "$cargo_out" | grep -oE '[0-9]+ passed; [0-9]+ failed;.*[0-9]+ ignored' \
            | sed -E 's/([0-9]+) passed; ([0-9]+) failed;.*?([0-9]+) ignored/\1 \2 \3/')
if [ "$cargo_passed" -eq 0 ] && [ "$cargo_failed" -eq 0 ]; then
  echo "could not parse any 'cargo test' result line — treating as a hard failure" >&2
  cargo_failed=1
elif [ "$cargo_rc" -ne 0 ] && [ "$cargo_failed" -eq 0 ]; then
  # non-zero exit but no failed-count parsed (e.g. panic before any test ran) — don't report success.
  cargo_failed=1
fi

# --- combine ---------------------------------------------------------------------------------
total_passed=$((kat_passed + cargo_passed))
total_failed=$((kat_failed + cargo_failed))
total_skipped=$cargo_skipped

emit_ctrf "kat_probe+cargo-test" "$total_passed" "$total_failed" "$total_skipped"
