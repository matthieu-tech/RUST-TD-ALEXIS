# How to Run the Test Scripts

## Prerequisites

- **Rust** (version 1.85 or later, for edition 2024 support)
- **Git** (the official git CLI, used by the scripts as a reference)
- **Bash** (Linux/macOS shell)
- Standard Unix tools: `hexdump`, `mktemp`, `/dev/urandom`

## Project Structure

```
build-your-own-git/
├── Cargo.toml
├── Cargo.lock
├── your_program.sh          <- Wrapper script that runs the compiled binary
├── src/
│   └── main.rs              <- Main implementation
├── scripts/
│   ├── test_cat_file.sh     <- Test for Stage 2: cat-file -p
│   ├── test_hash_object.sh  <- Test for Stage 3: hash-object -w
│   ├── test_ls_tree.sh      <- Test for Stage 4: ls-tree --name-only
│   ├── test_write_tree.sh   <- Test for Stage 5: write-tree
│   └── test_commit_tree.sh  <- Test for Stage 6: commit-tree
└── git_code_explanation.md
```

## Step 1: Build the project

```bash
cd build-your-own-git
cargo build --release
```

This compiles the binary to `target/release/build-your-own-git`.

## Step 2: Make scripts executable

```bash
chmod +x your_program.sh
chmod +x scripts/*.sh
```

## Step 3: Run the tests

Each script can be run independently. They each create a temporary directory, run the tests, and clean up after themselves.

```bash
./scripts/test_cat_file.sh
./scripts/test_hash_object.sh
./scripts/test_ls_tree.sh
./scripts/test_write_tree.sh
./scripts/test_commit_tree.sh
```

Each script outputs `PASS: ...` on success or `FAIL: ...` with details on failure.

## How the wrapper script works

`your_program.sh` is a simple shell script that calls the compiled Rust binary:

```bash
#!/usr/bin/env bash
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
exec "$SCRIPT_DIR/target/release/build-your-own-git" "$@"
```

The test scripts call `your_program.sh` with the same arguments as git commands:
- `./your_program.sh init`
- `./your_program.sh cat-file -p <hash>`
- `./your_program.sh hash-object -w <file>`
- `./your_program.sh ls-tree --name-only <tree_hash>`
- `./your_program.sh write-tree`
- `./your_program.sh commit-tree <tree_sha> -p <parent_sha> -m <message>`

## What each test validates

| Script                   | Command tested   | Checks                                                  |
|--------------------------|------------------|---------------------------------------------------------|
| `test_cat_file.sh`      | `cat-file -p`    | Output matches blob content created by official git     |
| `test_hash_object.sh`   | `hash-object -w` | Hash is 40 hex chars, blob readable by official git     |
| `test_ls_tree.sh`       | `ls-tree`        | Output matches `git ls-tree --name-only`                |
| `test_write_tree.sh`    | `write-tree`     | Tree hash matches `git write-tree` on same directory    |
| `test_commit_tree.sh`   | `commit-tree`    | Commit message and parent match when read by `git show` |

## Troubleshooting

- **"cargo: command not found"**: Install Rust from https://rustup.rs
- **"Permission denied"**: Run `chmod +x` on the scripts (see Step 2)
- **"hexdump: command not found"**: The tests require a Linux/macOS environment
- **Compilation error about edition**: Make sure Rust is version 1.85+. Alternatively, change `edition = "2024"` to `edition = "2021"` in `Cargo.toml`
