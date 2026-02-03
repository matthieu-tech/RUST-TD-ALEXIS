# Git Implementation - Stage by Stage Explanation

## Overview
Your code implements a mini-Git in Rust that can create repositories, store files, and manage tree structures.

---

## 🔧 Dependencies & Imports

```rust
use std::env;           // To read command-line arguments
use std::fs;            // File system operations (read/write files)
use std::io::{Read, Write};  // Read and write data
use std::path::{Path, PathBuf};  // Work with file paths
use flate2::{read::ZlibDecoder, write::ZlibEncoder, Compression};  // Compression
use sha1::{Sha1, Digest};  // SHA-1 hashing (Git uses SHA-1)
```

**Why these?**
- Git compresses everything with **zlib**
- Git identifies objects by their **SHA-1 hash**
- Need file operations to read/write to `.git/objects/`

---

## 📋 STAGE 1: `git init`

```rust
"init" => {
    // Create .git directory
    if let Err(e) = fs::create_dir(".git") {
        eprintln!("Failed to create .git folder: {}", e);
        std::process::exit(1);
    }
    
    // Create .git/objects (stores all Git objects: blobs, trees, commits)
    if let Err(e) = fs::create_dir(".git/objects") {
        eprintln!("Failed to create .git/objects folder: {}", e);
        std::process::exit(1);
    }
    
    // Create .git/refs (stores branch references)
    if let Err(e) = fs::create_dir(".git/refs") {
        eprintln!("Failed to create .git/refs folder: {}", e);
        std::process::exit(1);
    }
    
    // Create .git/HEAD (points to current branch)
    if let Err(e) = fs::write(".git/HEAD", "ref: refs/heads/main\n") {
        eprintln!("Failed to write .git/HEAD: {}", e);
        std::process::exit(1);
    }
    
    println!("Initialized git directory");
}
```

**What it does:**
1. Creates `.git/` folder (the repository)
2. Creates `.git/objects/` (where file content is stored)
3. Creates `.git/refs/` (where branch pointers live)
4. Creates `.git/HEAD` file containing `ref: refs/heads/main`

**Real Git equivalent:** `git init`

**Git Structure Created:**
```
.git/
├── objects/    ← All files stored here as blobs/trees
├── refs/       ← Branch pointers
└── HEAD        ← Points to current branch
```

---

## 📖 STAGE 2: `git cat-file -p <hash>`

```rust
"cat-file" => {
    // Check correct usage
    if args.len() != 4 || args[2] != "-p" {
        eprintln!("Usage: git cat-file -p <hash>");
        return;
    }
    
    let hash = &args[3];  // e.g., "abc123def456..."
    
    // Git stores objects as: .git/objects/ab/c123def456...
    // First 2 chars = directory, rest = filename
    let path = format!(".git/objects/{}/{}", &hash[0..2], &hash[2..]);
    
    // Read the compressed file
    let compressed = fs::read(&path).unwrap_or_else(|e| {
        eprintln!("Failed to read object file {}: {}", path, e);
        std::process::exit(1);
    });

    // Decompress using zlib
    let mut decoder = ZlibDecoder::new(&compressed[..]);
    let mut decompressed = Vec::new();
    decoder.read_to_end(&mut decompressed).unwrap_or_else(|e| {
        eprintln!("Failed to decompress object {}: {}", path, e);
        std::process::exit(1);
    });

    // Git object format: "blob 12\0Hello, Git!"
    //                     ^^^^^^^^^ header
    //                            ^ null byte
    //                              ^^^^^^^^^^^ content
    
    // Find the null byte separating header and content
    let null_index = decompressed.iter().position(|&b| b == 0).unwrap_or_else(|| {
        eprintln!("Invalid object format: missing null byte");
        std::process::exit(1);
    });

    // Extract content (everything after null byte)
    let content = &decompressed[null_index + 1..];
    print!("{}", String::from_utf8_lossy(content));
}
```

**What it does:**
1. Takes a hash like `abc123def456...`
2. Finds the file at `.git/objects/ab/c123def456...`
3. Decompresses it (Git uses zlib compression)
4. Removes the header (e.g., `blob 12\0`)
5. Prints the actual content

**Git Object Format:**
```
"blob 12\0Hello, Git!"
 ^^^^                    type (blob, tree, commit)
      ^^                 size in bytes
        ^                null byte separator
          ^^^^^^^^^^^    actual content
```

**Real Git equivalent:** `git cat-file -p <hash>`

**Example:**
```bash
cargo run -- cat-file -p abc123
# Output: Hello, Git!
```

---

## 💾 STAGE 3: `git hash-object -w <file>`

```rust
"hash-object" => {
    if args.len() != 4 || args[2] != "-w" {
        eprintln!("Usage: git hash-object -w <file>");
        return;
    }

    let filename = &args[3];
    
    // Read the file content
    let content = fs::read(filename).unwrap_or_else(|e| {
        eprintln!("Failed to read file {}: {}", filename, e);
        std::process::exit(1);
    });

    // Build Git blob format: "blob <size>\0<content>"
    let header = format!("blob {}\0", content.len());
    let mut store = Vec::new();
    store.extend(header.as_bytes());  // Add "blob 12\0"
    store.extend(&content);            // Add actual content

    // Compute SHA-1 hash of the entire store (header + content)
    let mut hasher = Sha1::new();
    hasher.update(&store);
    let hash = hasher.finalize();
    let hash_str = format!("{:x}", hash);  // Convert to hex string
    println!("{}", hash_str);

    // Compress the blob using zlib
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&store).unwrap();
    let compressed = encoder.finish().unwrap();

    // Save compressed blob to .git/objects/ab/c123def...
    let dir_path = format!(".git/objects/{}", &hash_str[0..2]);
    fs::create_dir_all(&dir_path).unwrap();  // Create directory if needed
    let file_path = format!("{}/{}", &dir_path, &hash_str[2..]);
    fs::write(&file_path, compressed).unwrap();
}
```

**What it does:**
1. Reads a file (e.g., `test.txt`)
2. Creates Git blob format: `blob <size>\0<content>`
3. Computes SHA-1 hash of this blob
4. Compresses it with zlib
5. Saves it to `.git/objects/<first-2-chars>/<rest-of-hash>`
6. Prints the hash

**Why split the hash into directory + filename?**
- Performance: Millions of files in one directory is slow
- Git uses first 2 chars as subdirectory name
- Example: hash `abc123...` → `.git/objects/ab/c123...`

**Real Git equivalent:** `git hash-object -w <file>`

**Example:**
```bash
echo "Hello, Git!" > test.txt
cargo run -- hash-object -w test.txt
# Output: 8ab686eafeb1f44702738c8b0f24f2567c36da6d
```

---

## 🌳 STAGE 4: `git ls-tree --name-only <tree_hash>`

```rust
"ls-tree" => {
    if args.len() != 4 || args[2] != "--name-only" {
        eprintln!("Usage: git ls-tree --name-only <tree_hash>");
        return;
    }

    let tree_hash = &args[3];
    let path = format!(".git/objects/{}/{}", &tree_hash[0..2], &tree_hash[2..]);
    
    // Read and decompress the tree object
    let compressed = fs::read(&path).unwrap_or_else(|e| {
        eprintln!("Failed to read tree object {}: {}", path, e);
        std::process::exit(1);
    });

    let mut decoder = ZlibDecoder::new(&compressed[..]);
    let mut decompressed = Vec::new();
    decoder.read_to_end(&mut decompressed).unwrap();

    // Skip the header "tree 123\0"
    let null_index = decompressed.iter().position(|&b| b == 0).unwrap();
    let entries = &decompressed[null_index + 1..];

    // Parse tree entries
    let mut i = 0;
    while i < entries.len() {
        // Format: "100644 filename\0<20-byte-sha1>"
        
        // Read mode (e.g., "100644")
        let mode_end = entries[i..].iter().position(|&b| b == b' ').unwrap();
        i += mode_end + 1;
        
        // Read filename
        let name_end = entries[i..].iter().position(|&b| b == 0).unwrap();
        let name = &entries[i..i + name_end];
        i += name_end + 1;
        
        // Skip SHA-1 (20 bytes)
        i += 20;
        
        // Print the filename
        println!("{}", String::from_utf8_lossy(name));
    }
}
```

**What it does:**
1. Takes a tree hash (trees store directory contents)
2. Decompresses the tree object
3. Parses entries in format: `<mode> <name>\0<20-byte-sha>`
4. Prints each filename

**Tree Object Format:**
```
"tree 85\0100644 file1.txt\0<20-bytes>40000 subdir\0<20-bytes>"
 ^^^^^^^^ header
          ^^^^^^ mode (file type)
                 ^^^^^^^^^ filename
                          ^ null byte
                           ^^^^^^^^^ SHA-1 hash (binary, 20 bytes)
```

**File Modes:**
- `100644` = regular file
- `100755` = executable file
- `40000` = directory (subdirectory)

**Real Git equivalent:** `git ls-tree --name-only <hash>`

---

## 🌲 STAGE 5: `git write-tree`

This is the most complex! It recursively creates tree objects for the entire directory.

### Main Function

```rust
"write-tree" => {
    let tree_hash = write_tree(Path::new("."));
    println!("{}", tree_hash);
}
```

### The `write_tree` Function

```rust
fn write_tree(dir: &Path) -> String {
    let mut entries: Vec<Vec<u8>> = Vec::new();

    // Get all files and directories in this folder
    let mut items: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.file_name().unwrap() != ".git") // Skip .git folder!
        .collect();

    // Sort alphabetically (Git requires this)
    items.sort_by_key(|p| p.file_name().unwrap().to_owned());
```

**Step 1: Get all items in directory**
- Read all files/folders
- Skip `.git` (don't include the Git repository itself!)
- Sort alphabetically (Git specification)

```rust
    for path in items {
        if path.is_file() {
            // === HANDLE FILES ===
            
            // Read file content
            let content = fs::read(&path).unwrap();
            
            // Create blob format
            let header = format!("blob {}\0", content.len());
            let mut store = Vec::new();
            store.extend(header.as_bytes());
            store.extend(&content);

            // Compute SHA-1 hash
            let mut hasher = Sha1::new();
            hasher.update(&store);
            let hash = hasher.finalize();
            let hash_str = format!("{:x}", hash);

            // Compress and store blob
            let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
            encoder.write_all(&store).unwrap();
            let compressed = encoder.finish().unwrap();

            let dir_path = format!(".git/objects/{}", &hash_str[0..2]);
            fs::create_dir_all(&dir_path).unwrap();
            let file_path = format!("{}/{}", &dir_path, &hash_str[2..]);
            fs::write(&file_path, compressed).unwrap();

            // Create tree entry: "100644 filename\0<20-byte-sha>"
            let mut entry = Vec::new();
            entry.extend(format!("100644 {}", path.file_name().unwrap().to_str().unwrap()).as_bytes());
            entry.push(0);  // Null byte
            entry.extend(hex_to_bytes(&hash_str));  // SHA-1 as raw bytes
            entries.push(entry);
```

**Step 2a: For each FILE**
1. Read the file content
2. Create a blob object (same as `hash-object`)
3. Store it in `.git/objects/`
4. Create a tree entry for this file

```rust
        } else if path.is_dir() {
            // === HANDLE DIRECTORIES ===
            
            // Recursively create tree for subdirectory
            let sub_tree_hash = write_tree(&path);  // RECURSIVE CALL!

            // Create tree entry for directory
            let mut entry = Vec::new();
            entry.extend(format!("40000 {}", path.file_name().unwrap().to_str().unwrap()).as_bytes());
            entry.push(0);
            entry.extend(hex_to_bytes(&sub_tree_hash));
            entries.push(entry);
        }
    }
```

**Step 2b: For each DIRECTORY**
1. Recursively call `write_tree()` on the subdirectory
2. Get the tree hash for that subdirectory
3. Create a tree entry pointing to that sub-tree

**This is why it's recursive:**
```
project/
├── file1.txt       → Create blob
├── file2.txt       → Create blob
└── subdir/         → Recursively call write_tree("subdir")
    └── file3.txt   → Create blob (inside recursive call)
```

```rust
    // Combine all entries into a tree object
    let mut tree_store = Vec::new();
    let header = format!("tree {}\0", entries.iter().map(|e| e.len()).sum::<usize>());
    tree_store.extend(header.as_bytes());
    for e in entries {
        tree_store.extend(e);
    }

    // Compute SHA-1 for tree
    let mut hasher = Sha1::new();
    hasher.update(&tree_store);
    let tree_hash = hasher.finalize();
    let tree_hash_str = format!("{:x}", tree_hash);

    // Compress and store tree
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&tree_store).unwrap();
    let compressed = encoder.finish().unwrap();

    let dir_path = format!(".git/objects/{}", &tree_hash_str[0..2]);
    fs::create_dir_all(&dir_path).unwrap();
    let file_path = format!("{}/{}", &dir_path, &tree_hash_str[2..]);
    fs::write(&file_path, compressed).unwrap();

    tree_hash_str  // Return the tree hash
}
```

**Step 3: Create the tree object**
1. Combine all entries
2. Add header: `tree <total-size>\0`
3. Hash it
4. Compress it
5. Store it in `.git/objects/`
6. Return the hash

**Real Git equivalent:** `git write-tree`

---

## 🔧 Helper Function: `hex_to_bytes`

```rust
fn hex_to_bytes(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i+2], 16).unwrap())
        .collect()
}
```

**What it does:**
Converts a hex string to raw bytes.

**Example:**
- Input: `"a1b2c3"`
- Output: `[161, 178, 195]` (bytes)

**Why needed?**
Tree entries store SHA-1 hashes as **raw 20 bytes**, not as a 40-character hex string.

```
Hash as hex string: "abc123..." (40 chars)
Hash as bytes: [0xab, 0xc1, 0x23, ...] (20 bytes)
```

---

## 🎯 Summary

### Flow of Objects:

```
1. FILE → hash-object → BLOB object → stored in .git/objects/
2. DIRECTORY → write-tree → TREE object → references BLOBs/sub-TREEs
3. Multiple files/dirs → write-tree → ROOT TREE → represents entire project
```

### Object Types:

| Type | Contains | Example |
|------|----------|---------|
| **Blob** | File content | `"Hello, Git!"` |
| **Tree** | Directory listing | `"100644 file1.txt\0<sha>"` |
| **Commit** | Snapshot + metadata | Not implemented yet (Stage 6+) |

### Key Concepts:

1. **Content-Addressable Storage**: Files identified by their SHA-1 hash
2. **Compression**: Everything stored compressed with zlib
3. **Object Format**: `<type> <size>\0<content>`
4. **Tree Recursion**: Directories stored as trees, which reference other trees
5. **Immutability**: Once stored, objects never change (hash would change)

---

## 📚 What Each Stage Tests:

- **Stage 1**: Can you create the basic Git structure?
- **Stage 2**: Can you read and decompress objects?
- **Stage 3**: Can you create and store blob objects?
- **Stage 4**: Can you parse tree objects?
- **Stage 5**: Can you recursively build trees for directories?

---

## Next Steps (Stage 6+):

After Stage 5, you'd implement:
- **commit-tree**: Create commit objects
- **clone**: Download repositories from remote
- **More advanced features**: branches, merging, etc.

Your implementation is a simplified but functional Git! 🎉
