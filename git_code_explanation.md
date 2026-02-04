# Git Implementation - Stage by Stage Explanation

## Overview

This code implements a mini-Git in Rust covering 7 stages: repository initialization, object reading/writing, tree operations, commits, and remote cloning.

---

## Dependencies & Imports

```rust
use std::env;           // Command-line arguments
use std::fs;            // File system operations
use std::io::{Read, Write, Cursor};  // Read/write data + in-memory cursor
use std::path::{Path, PathBuf};      // File paths
use flate2::{read::ZlibDecoder, write::ZlibEncoder, Compression};  // Zlib compression
use sha1::{Sha1, Digest};           // SHA-1 hashing
use std::collections::HashMap;       // Key-value store for unpacked objects
use reqwest::blocking::Client;       // HTTP client for clone
```

**Why these?**
- Git compresses everything with **zlib**
- Git identifies objects by their **SHA-1 hash**
- `reqwest` is needed for HTTP-based `git clone`
- `HashMap` stores unpacked objects during clone

---

## STAGE 1: `git init`

```rust
"init" => {
    fs::create_dir(".git")?;
    fs::create_dir(".git/objects")?;
    fs::create_dir(".git/refs")?;
    fs::write(".git/HEAD", "ref: refs/heads/main\n")?;
    println!("Initialized git directory");
}
```

**What it does:**
1. Creates `.git/` folder (the repository)
2. Creates `.git/objects/` (where file content is stored as blobs/trees/commits)
3. Creates `.git/refs/` (where branch pointers live)
4. Creates `.git/HEAD` pointing to `refs/heads/main`

**Git structure created:**
```
.git/
├── objects/    <- All objects stored here (blobs, trees, commits)
├── refs/       <- Branch pointers
└── HEAD        <- Points to current branch
```

---

## STAGE 2: `git cat-file -p <hash>`

**What it does:**
1. Takes a SHA-1 hash (40 hex characters)
2. Finds the object file at `.git/objects/<first-2-chars>/<remaining-38-chars>`
3. Decompresses it with zlib
4. Skips the header (`blob <size>\0`) by finding the null byte
5. Prints the actual content

**Git object format:**
```
"blob 12\0Hello, Git!"
 ^^^^                    type (blob, tree, commit)
      ^^                 size in bytes
        ^                null byte separator
          ^^^^^^^^^^^    actual content
```

**Key code:**
```rust
let null_index = decompressed.iter().position(|&b| b == 0).unwrap();
let content = &decompressed[null_index + 1..];
print!("{}", String::from_utf8_lossy(content));
```

`print!` is used (not `println!`) to avoid adding an extra newline.

---

## STAGE 3: `git hash-object -w <file>`

**What it does:**
1. Reads a file
2. Creates the blob format: `blob <size>\0<content>`
3. Computes SHA-1 hash of the full blob (header + content)
4. Compresses it with zlib
5. Stores it in `.git/objects/<xx>/<rest>`
6. Prints the 40-char hex hash

**Why split the hash into directory + filename?**
- Performance: millions of files in one directory is slow
- Git uses first 2 chars as subdirectory: hash `abc123...` -> `.git/objects/ab/c123...`

**Key detail:** before writing, we check if the object already exists to avoid overwriting read-only files created by the real `git`:
```rust
if !Path::new(&file_path).exists() {
    fs::write(&file_path, compressed).unwrap();
}
```

---

## STAGE 4: `git ls-tree --name-only <tree_hash>`

**What it does:**
1. Reads and decompresses a tree object
2. Skips the header (`tree <size>\0`)
3. Parses binary entries in format: `<mode> <name>\0<20-byte-sha>`
4. Prints each filename

**Tree entry format (binary):**
```
<mode><space><name><null><20-byte-SHA-1>
```

**File modes:**
- `100644` = regular file
- `100755` = executable file
- `40000`  = directory (subdirectory/sub-tree)

**Parsing loop:**
```rust
while i < entries.len() {
    // Read mode until space
    let mode_end = entries[i..].iter().position(|&b| b == b' ').unwrap();
    i += mode_end + 1;
    // Read name until null byte
    let name_end = entries[i..].iter().position(|&b| b == 0).unwrap();
    let name = &entries[i..i + name_end];
    i += name_end + 1;
    // Skip 20-byte SHA-1
    i += 20;
    println!("{}", String::from_utf8_lossy(name));
}
```

---

## STAGE 5: `git write-tree`

The most complex stage. Recursively creates tree objects for the entire working directory.

**Algorithm:**
1. List all files/directories in current folder (skip `.git`)
2. Sort alphabetically (Git requirement)
3. For each **file**: create a blob, store it, add tree entry with mode `100644`
4. For each **directory**: recursively call `write_tree()`, add tree entry with mode `40000`
5. Combine all entries into a tree object: `tree <size>\0<entries>`
6. Hash, compress, store, return the hash

**Recursive structure:**
```
project/
├── file1.txt       -> Create blob, add entry
├── file2.txt       -> Create blob, add entry
└── subdir/         -> Recursively call write_tree("subdir")
    └── file3.txt   -> Create blob (inside recursive call)
```

**Key code for tree creation:**
```rust
let header = format!("tree {}\0", entries.iter().map(|e| e.len()).sum::<usize>());
```

The tree size is the total byte length of all entries combined.

---

## STAGE 6: `git commit-tree <tree_sha> -p <parent_sha> -m <message>`

**What it does:**
1. Parses arguments: tree SHA, parent(s) with `-p`, message with `-m`
2. Builds a commit object with:
   - `tree <sha>` line
   - `parent <sha>` line(s) (optional, can have multiple parents)
   - `author` and `committer` lines with timestamp
   - Blank line
   - Commit message
3. Wraps in git object format: `commit <size>\0<content>`
4. Hashes, compresses, stores, prints the commit hash

**Commit object format:**
```
tree 4fd19324531b7ce6f6cfdc6dc791b2ec69b71e17
parent 92124d7...
author Your Name <you@example.com> 1706000000 +0000
committer Your Name <you@example.com> 1706000000 +0000

My commit message
```

**Argument parsing:**
```rust
let mut i = 3;
while i < args.len() {
    match args[i].as_str() {
        "-p" => { parents.push(args[i + 1].clone()); i += 2; }
        "-m" => { message = args[i + 1].clone(); i += 2; }
        _ => { eprintln!("Unknown option: {}", args[i]); return; }
    }
}
```

---

## STAGE 7: `git clone <url> <directory>`

The most advanced stage. Clones a remote repository over HTTP using the Git smart protocol v1.

### Step-by-step process:

1. **Create target directory** and initialize `.git` structure
2. **Discover refs**: `GET <url>/info/refs?service=git-upload-pack`
   - Parse pkt-line encoded response
   - Extract ref names and their commit hashes
   - Find HEAD symref from capabilities
3. **Fetch packfile**: `POST <url>/git-upload-pack`
   - Send `want <hash>` for the HEAD commit
   - Receive sideband-encoded packfile
4. **Extract packfile** from sideband response (channel 1 = data, 2 = progress, 3 = error)
5. **Unpack objects** from the packfile:
   - Parse packfile header (signature `PACK`, version 2, object count)
   - For each object, read type and decompress:
     - Type 1 = commit, Type 2 = tree, Type 3 = blob
     - Type 7 = ref-delta (delta-compressed against another object)
   - Delta objects are reconstructed using copy/insert instructions
6. **Checkout** the HEAD commit:
   - Read commit to find root tree hash
   - Recursively create files and directories from tree objects

### Pkt-line protocol:
```
<4-hex-length><payload>
0000                     <- flush packet (separator)
```
Example: `001e# service=git-upload-pack\n` (length `001e` = 30 bytes total)

### Delta encoding:
Ref-delta objects reference a base object by SHA-1 and contain instructions:
- **Copy** (bit 7 set): copy bytes from base object at given offset and size
- **Insert** (bit 7 clear): insert new literal bytes

---

## Helper Functions

### `hex_to_bytes`
Converts a 40-char hex string to 20 raw bytes:
```rust
fn hex_to_bytes(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i+2], 16).unwrap())
        .collect()
}
```

Tree entries store SHA-1 as raw 20 bytes, not as the 40-char hex representation.

### `save_object`
Shared function for storing git objects: computes SHA-1, compresses with zlib, writes to `.git/objects/`. Skips writing if the object already exists.

### `load_object_content`
Reads a git object from disk, decompresses it, skips the header, returns raw content.

---

## Summary

### Object flow:

```
FILE       -> hash-object -> BLOB object   -> stored in .git/objects/
DIRECTORY  -> write-tree  -> TREE object   -> references BLOBs and sub-TREEs
SNAPSHOT   -> commit-tree -> COMMIT object -> references a TREE + parent commits
REMOTE     -> clone       -> fetch + unpack all objects + checkout files
```

### Object types:

| Type       | Contains            | Stored as                     |
|------------|---------------------|-------------------------------|
| **Blob**   | File content        | `blob <size>\0<content>`      |
| **Tree**   | Directory listing   | `tree <size>\0<entries>`      |
| **Commit** | Snapshot + metadata | `commit <size>\0<content>`    |

### Key concepts:

1. **Content-addressable storage**: objects identified by their SHA-1 hash
2. **Compression**: everything stored compressed with zlib
3. **Object format**: `<type> <size>\0<content>`
4. **Tree recursion**: directories stored as trees referencing other trees
5. **Immutability**: once stored, objects never change (the hash would change)
6. **Pkt-line protocol**: length-prefixed lines used for Git smart HTTP communication

### What each stage tests:

- **Stage 1 (init)**: Can you create the basic Git directory structure?
- **Stage 2 (cat-file)**: Can you read and decompress objects?
- **Stage 3 (hash-object)**: Can you create and store blob objects?
- **Stage 4 (ls-tree)**: Can you parse tree objects?
- **Stage 5 (write-tree)**: Can you recursively build trees for directories?
- **Stage 6 (commit-tree)**: Can you create commit objects with parents and messages?
- **Stage 7 (clone)**: Can you fetch and unpack a remote repository over HTTP?
