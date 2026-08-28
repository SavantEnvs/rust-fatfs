//! mayhem/kat/kat_probe — a dynamically-linked known-answer-test binary that is the REAL oracle
//! for mayhem/test.sh (see netnew-worker-prompt.md §4: `cargo test` alone is FORBIDDEN as the sole
//! oracle because its binary is exercised in-process by cargo and the sabotage LD_PRELOAD shim
//! cannot distinguish "ran and passed" from "the harness under it was neutered" the way it can for
//! a plain externally-invoked binary).
//!
//! It reads the project's OWN pristine fixture image (resources/fat12.img, built by
//! scripts/create-test-img.sh: `mkfs.vfat -n "Test!" -i 12345678` + a handful of known files) with
//! the `fatfs` crate's real, public read API and asserts exact values pulled straight from that
//! script + tests/write.rs's own `TEST_STR2 = "Rust is cool!\n"` constant. Every assertion prints
//! its own `KATn_..._OK` marker line ONLY after it passes; a final `KAT_ALL_OK n=<N>` line is
//! printed only if every assertion passed. mayhem/test.sh greps stdout for these exact lines, so a
//! neutered/`_exit(0)`'d probe (no output at all) or a genuinely broken library (a panic partway
//! through, some markers missing) both show up as a missing line -> FAIL. This is real behavioral
//! output, not an exit-code check.

use std::io::{Cursor, Read};

use fatfs::{FileSystem, FsOptions, StdIoWrapper};

const IMG_PATH: &str = "resources/fat12.img";
const REPEATED_LINE: &str = "Rust is cool!\n";

// `FileSystem::new` auto-wraps a bare `std::io` type (here `Cursor<Vec<u8>>`) via `StdIoWrapper`
// (only `StdIoWrapper<T>` implements the crate's own Read+Write+Seek traits that `FileSystem`
// actually requires) -- so the resulting type is `FileSystem<StdIoWrapper<Cursor<Vec<u8>>>>`, not
// `FileSystem<Cursor<Vec<u8>>>`.
type Io = StdIoWrapper<Cursor<Vec<u8>>>;

fn read_file(fs: &FileSystem<Io>, path: &str) -> Vec<u8> {
    let root = fs.root_dir();
    let mut file = root
        .open_file(path)
        .unwrap_or_else(|e| panic!("open_file({path}) failed: {e:?}"));
    let mut buf = Vec::new();
    file.read_to_end(&mut buf)
        .unwrap_or_else(|e| panic!("read_to_end({path}) failed: {e}"));
    buf
}

fn main() {
    let raw = std::fs::read(IMG_PATH)
        .unwrap_or_else(|e| panic!("could not read fixture image {IMG_PATH}: {e}"));
    let fs: FileSystem<Io> = FileSystem::new(Cursor::new(raw), FsOptions::new())
        .unwrap_or_else(|e| panic!("FileSystem::new({IMG_PATH}) failed: {e:?}"));

    let mut n_ok = 0usize;

    // KAT 1: short.txt is exactly one line, known content + length.
    let short = read_file(&fs, "short.txt");
    assert_eq!(short, REPEATED_LINE.as_bytes(), "short.txt content mismatch");
    println!("KAT1_SHORT_OK len={}", short.len());
    n_ok += 1;

    // KAT 2: long.txt is the same line repeated exactly 1000 times (create-test-img.sh's `seq 1 1000`
    // loop) -- exact length AND exact content, not just a size check.
    let long = read_file(&fs, "long.txt");
    let expected_long = REPEATED_LINE.repeat(1000);
    assert_eq!(long.len(), expected_long.len(), "long.txt length mismatch");
    assert_eq!(long, expected_long.as_bytes(), "long.txt content mismatch");
    println!("KAT2_LONG_OK len={}", long.len());
    n_ok += 1;

    // KAT 3: volume label, set via `mkfs.vfat -n "Test!"`, round-trips through FAT12 BPB parsing.
    let label = fs.volume_label();
    assert_eq!(label, "Test!", "volume label mismatch");
    println!("KAT3_VOLLABEL_OK label={label}");
    n_ok += 1;

    // KAT 4: volume serial number, set via `mkfs.vfat -i 12345678`.
    let vid = fs.volume_id();
    assert_eq!(vid, 0x1234_5678, "volume id mismatch");
    println!("KAT4_VOLID_OK id={vid:#010x}");
    n_ok += 1;

    // KAT 5: a 3-level-deep short-name path (exercises subdirectory traversal + cluster-chain
    // reads for a nested dir, not just the root directory region).
    let nested = read_file(&fs, "very/long/path/test.txt");
    assert_eq!(nested, REPEATED_LINE.as_bytes(), "very/long/path/test.txt content mismatch");
    println!("KAT5_NESTED_OK len={}", nested.len());
    n_ok += 1;

    // KAT 6: a long (>8.3) directory AND file name -- exercises LFN (VFAT long-file-name) entry
    // parsing, which short-name-only paths never touch.
    let lfn = read_file(&fs, "very-long-dir-name/very-long-file-name.txt");
    assert_eq!(lfn, REPEATED_LINE.as_bytes(), "LFN path content mismatch");
    println!("KAT6_LFN_OK len={}", lfn.len());
    n_ok += 1;

    println!("KAT_ALL_OK n={n_ok}");
}
