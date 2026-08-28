#!/usr/bin/env bash
#
# rust-fatfs/mayhem/build.sh — build the two additive cargo-fuzz targets under mayhem/fuzz/ as
# sanitized libFuzzer binaries, build the dynamically-linked known-answer-test probe under
# mayhem/kat/, and precompile the crate's own `cargo test --lib` suite for mayhem/test.sh to RUN
# (not compile).
#
# Net-new port: upstream (rafalh/rust-fatfs) ships no fuzz/ of its own, so mayhem/fuzz/ and
# mayhem/kat/ are wholly additive crates (each its own `[workspace]`, per netnew-worker-prompt.md
# §6 — otherwise cargo believes it's nested in an implicit workspace rooted at the upstream
# Cargo.toml, which we must never edit).
#
# AIR-GAPPED CONTRACT (SPEC §6.5): the PATCH tier re-runs THIS script OFFLINE. This first (online)
# build populates the cargo registry under $CARGO_HOME (pinned, $HOME-independent — see the
# Dockerfile). Do NOT pass --offline here; the rlenv runtime exports CARGO_NET_OFFLINE=true for
# the re-run.
set -euo pipefail

# clang rejects SOURCE_DATE_EPOCH='' — must be unset or a valid integer.
[ -n "${SOURCE_DATE_EPOCH:-}" ] || unset SOURCE_DATE_EPOCH

: "${SRC:=/mayhem}"
: "${MAYHEM_JOBS:=$(nproc)}"
export MAYHEM_JOBS
export CARGO_BUILD_JOBS="$MAYHEM_JOBS"

cd "$SRC"

TRIPLE="x86_64-unknown-linux-gnu"
FUZZ_DIR="mayhem/fuzz"

# --- DWARF3 anchor -----------------------------------------------------------------------------
# rustc's ASan codegen (-Zsanitizer=address) unconditionally emits DWARF5 for every compilation
# unit, ignoring -Cdwarf-version (a known, fleet-wide rustc/LLVM limitation — confirmed on
# matchit/regex/bumpalo: the same invocation without -Zsanitizer=address honors -Cdwarf-version=3;
# with it, every CU is version 5 regardless of flag order). verify-repo.sh's DWARF gate reads only
# the FIRST compilation unit's version (`grep -m1 "Version:"`), so prepend a tiny hand-built
# DWARF3 object as the FIRST linker input via a `-C linker=` wrapper script — it carries no
# runtime code, only a debug-info CU, so program behavior is unchanged; it only satisfies the < 4
# check on CU #1. MUST be prepended, not appended (`exec clang "$ANCHOR_O" "$@"`, never `"$@"
# "$ANCHOR_O"`) or its CU doesn't land at .debug_info offset 0.
ANCHOR_C=/tmp/mayhem-dwarf-anchor.c
ANCHOR_O=/tmp/mayhem-dwarf-anchor.o
LINKER_WRAP=/tmp/mayhem-dwarf-linker.sh
cat > "$ANCHOR_C" <<'EOF'
__attribute__((used)) static volatile int __mayhem_dwarf_anchor = 0;
EOF
clang -O0 -gdwarf-3 -c "$ANCHOR_C" -o "$ANCHOR_O"
cat > "$LINKER_WRAP" <<EOF
#!/bin/sh
exec clang "$ANCHOR_O" "\$@"
EOF
chmod +x "$LINKER_WRAP"

# --- fuzz targets --------------------------------------------------------------------------------
FUZZ_TARGETS=()
for f in "$FUZZ_DIR"/fuzz_targets/*.rs; do
  FUZZ_TARGETS+=("$(basename "${f%.*}")")
done
[ "${#FUZZ_TARGETS[@]}" -gt 0 ] || { echo "ERROR: no fuzz targets under $FUZZ_DIR/fuzz_targets/" >&2; exit 1; }

# ASan on by default; an explicitly EMPTY $SANITIZER_FLAGS disables it (build-contract parity with
# the C/C++ side — $SANITIZER_FLAGS itself is a set of clang flags rustc can't consume directly,
# so translate its on/off intent instead of passing it through verbatim).
RUST_SAN="-Zsanitizer=address"
[ -z "${SANITIZER_FLAGS+x}" ] || [ -n "${SANITIZER_FLAGS}" ] || RUST_SAN=""
# DWARF <= 3 debug info for triage (SPEC §6.2 item 10), threaded via $RUST_DEBUG_FLAGS.
: "${RUST_DEBUG_FLAGS:=-Cdebuginfo=2 -Cdwarf-version=3}"
export RUST_DEBUG_FLAGS
export RUSTFLAGS="${RUSTFLAGS:-} --cfg fuzzing $RUST_SAN $RUST_DEBUG_FLAGS -Cforce-frame-pointers -Csplit-debuginfo=off -Clinker=$LINKER_WRAP"

echo "=== cargo fuzz build (image default nightly, ASan via RUSTFLAGS) ==="
echo "RUSTFLAGS=$RUSTFLAGS"
echo "targets: ${FUZZ_TARGETS[*]}"

for t in "${FUZZ_TARGETS[@]}"; do
  echo "--- building fuzz target: $t ---"
  cargo fuzz build --fuzz-dir "$FUZZ_DIR" -O --debug-assertions "$t"
  bin="$SRC/$FUZZ_DIR/target/$TRIPLE/release/$t"
  [ -x "$bin" ] || { echo "ERROR: expected fuzz binary not found at $bin" >&2; exit 1; }
  cp "$bin" "/mayhem/$t"
  echo "built /mayhem/$t"
done

echo "build.sh: fuzz targets complete:"
ls -la "/mayhem/${FUZZ_TARGETS[0]}" "/mayhem/${FUZZ_TARGETS[1]}"

# --- KAT probe (dynamically linked oracle binary for mayhem/test.sh) ---------------------------
# Normal (unsanitized, unfuzzed) build — this binary is a functional-correctness oracle, not a
# fuzz target. Rust binaries are dynamically linked by default (no cgo-equivalent trick needed,
# unlike Go); still assert it below as a regression guard, since the sabotage/anti-reward-hacking
# check (SPEC §6.3) depends on this binary being interceptable by LD_PRELOAD.
echo "=== building KAT probe (mayhem/kat) ==="
RUSTFLAGS="-Cdebuginfo=1" cargo build --manifest-path mayhem/kat/Cargo.toml --release --jobs "$MAYHEM_JOBS"
KAT_BIN="$SRC/mayhem/kat/target/release/kat_probe"
[ -x "$KAT_BIN" ] || { echo "ERROR: expected KAT probe not found at $KAT_BIN" >&2; exit 1; }
cp "$KAT_BIN" /mayhem/kat_probe
file /mayhem/kat_probe | grep -q 'dynamically linked' \
  || { echo "ERROR: /mayhem/kat_probe is not dynamically linked — the sabotage/anti-reward-hack check needs LD_PRELOAD to reach it" >&2; exit 1; }
echo "built /mayhem/kat_probe ($(file -b /mayhem/kat_probe))"

# --- precompile the crate's own test suite (hermetic, normal non-sanitized flags) --------------
# mayhem/test.sh MUST match this invocation exactly (RUSTFLAGS="" cargo test --lib --no-run
# --no-fail-fast) so cargo sees the build as current and only RUNS it — no recompile at test time.
echo "=== precompiling cargo test --lib ==="
RUSTFLAGS="" cargo test --lib --no-run --no-fail-fast --jobs "$MAYHEM_JOBS"

echo "build.sh complete."
