use std::env;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use flate2::{read::ZlibDecoder, write::ZlibEncoder, Compression};
use sha1::{Sha1, Digest};

// ====================== MAIN FUNCTION ======================
fn main() {
    let args: Vec<String> = env::args().collect();

    if args.len() < 2 {
        eprintln!("Usage: git <command>");
        return;
    }

    match args[1].as_str() {
        // ================= GIT INIT (Stage 1) =================
        "init" => {
            if let Err(e) = fs::create_dir(".git") {
                eprintln!("Failed to create .git folder: {}", e);
                std::process::exit(1);
            }
            if let Err(e) = fs::create_dir(".git/objects") {
                eprintln!("Failed to create .git/objects folder: {}", e);
                std::process::exit(1);
            }
            if let Err(e) = fs::create_dir(".git/refs") {
                eprintln!("Failed to create .git/refs folder: {}", e);
                std::process::exit(1);
            }
            if let Err(e) = fs::write(".git/HEAD", "ref: refs/heads/main\n") {
                eprintln!("Failed to write .git/HEAD: {}", e);
                std::process::exit(1);
            }
            println!("Initialized git directory");
        }

        // ================= GIT CAT-FILE (Stage 2) =================
        "cat-file" => {
            if args.len() != 4 || args[2] != "-p" {
                eprintln!("Usage: git cat-file -p <hash>");
                return;
            }
            let hash = &args[3];
            let path = format!(".git/objects/{}/{}", &hash[0..2], &hash[2..]);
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

            // Find the null byte separating header and content
            let null_index = decompressed.iter().position(|&b| b == 0).unwrap_or_else(|| {
                eprintln!("Invalid object format: missing null byte");
                std::process::exit(1);
            });

            let content = &decompressed[null_index + 1..];
            print!("{}", String::from_utf8_lossy(content));
        }

        // ================= GIT HASH-OBJECT (Stage 3) =================
        "hash-object" => {
            if args.len() != 4 || args[2] != "-w" {
                eprintln!("Usage: git hash-object -w <file>");
                return;
            }

            let filename = &args[3];
            let content = fs::read(filename).unwrap_or_else(|e| {
                eprintln!("Failed to read file {}: {}", filename, e);
                std::process::exit(1);
            });

            // Build Git blob format: "blob <size>\0<content>"
            let header = format!("blob {}\0", content.len());
            let mut store = Vec::new();
            store.extend(header.as_bytes());
            store.extend(&content);

            // Compute SHA-1 hash
            let mut hasher = Sha1::new();
            hasher.update(&store);
            let hash = hasher.finalize();
            let hash_str = format!("{:x}", hash);
            println!("{}", hash_str);

            // Compress blob
            let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
            encoder.write_all(&store).unwrap();
            let compressed = encoder.finish().unwrap();

            // Save compressed blob to .git/objects
            let dir_path = format!(".git/objects/{}", &hash_str[0..2]);
            fs::create_dir_all(&dir_path).unwrap();
            let file_path = format!("{}/{}", &dir_path, &hash_str[2..]);
            fs::write(&file_path, compressed).unwrap();
        }

        // ================= GIT LS-TREE (Stage 4) =================
        "ls-tree" => {
            if args.len() != 4 || args[2] != "--name-only" {
                eprintln!("Usage: git ls-tree --name-only <tree_hash>");
                return;
            }

            let tree_hash = &args[3];
            let path = format!(".git/objects/{}/{}", &tree_hash[0..2], &tree_hash[2..]);
            let compressed = fs::read(&path).unwrap_or_else(|e| {
                eprintln!("Failed to read tree object {}: {}", path, e);
                std::process::exit(1);
            });

            let mut decoder = ZlibDecoder::new(&compressed[..]);
            let mut decompressed = Vec::new();
            decoder.read_to_end(&mut decompressed).unwrap();

            let null_index = decompressed.iter().position(|&b| b == 0).unwrap();
            let entries = &decompressed[null_index + 1..];

            let mut i = 0;
            while i < entries.len() {
                let mode_end = entries[i..].iter().position(|&b| b == b' ').unwrap();
                i += mode_end + 1;
                let name_end = entries[i..].iter().position(|&b| b == 0).unwrap();
                let name = &entries[i..i + name_end];
                i += name_end + 1;
                i += 20; // skip SHA-1
                println!("{}", String::from_utf8_lossy(name));
            }
        }

        // ================= GIT WRITE-TREE (Stage 5) =================
        "write-tree" => {
            let tree_hash = write_tree(Path::new("."));
            println!("{}", tree_hash);
        }

        // ================= GIT COMMIT-TREE (Stage 6) =================
        "commit-tree" => {
            // Parse arguments
            if args.len() < 4 {
                eprintln!("Usage: git commit-tree <tree_sha> [-p <parent_sha>]... -m <message>");
                return;
            }

            let tree_sha = &args[2];
            let mut parents = Vec::new();
            let mut message = String::new();
            
            let mut i = 3;
            while i < args.len() {
                match args[i].as_str() {
                    "-p" => {
                        if i + 1 < args.len() {
                            parents.push(args[i + 1].clone());
                            i += 2;
                        } else {
                            eprintln!("Error: -p requires a parent SHA");
                            return;
                        }
                    }
                    "-m" => {
                        if i + 1 < args.len() {
                            message = args[i + 1].clone();
                            i += 2;
                        } else {
                            eprintln!("Error: -m requires a message");
                            return;
                        }
                    }
                    _ => {
                        eprintln!("Unknown option: {}", args[i]);
                        return;
                    }
                }
            }

            if message.is_empty() {
                eprintln!("Error: commit message is required");
                return;
            }

            // Get current timestamp
            let timestamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs();
            
            // Get timezone (simplified - just use +0000)
            let timezone = "+0000";
            
            // Author and committer info (you can hardcode or read from environment)
            let author_name = "Your Name";
            let author_email = "you@example.com";
            
            // Build commit content
            let mut commit_content = String::new();
            commit_content.push_str(&format!("tree {}\n", tree_sha));
            
            // Add parent(s) if any
            for parent in &parents {
                commit_content.push_str(&format!("parent {}\n", parent));
            }
            
            commit_content.push_str(&format!("author {} <{}> {} {}\n", 
                author_name, author_email, timestamp, timezone));
            commit_content.push_str(&format!("committer {} <{}> {} {}\n", 
                author_name, author_email, timestamp, timezone));
            commit_content.push_str("\n"); // Blank line
            commit_content.push_str(&message);
            commit_content.push_str("\n");
            
            // Build Git commit object format: "commit <size>\0<content>"
            let header = format!("commit {}\0", commit_content.len());
            let mut store = Vec::new();
            store.extend(header.as_bytes());
            store.extend(commit_content.as_bytes());
            
            // Compute SHA-1 hash
            let mut hasher = Sha1::new();
            hasher.update(&store);
            let hash = hasher.finalize();
            let hash_str = format!("{:x}", hash);
            println!("{}", hash_str);
            
            // Compress and store
            let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
            encoder.write_all(&store).unwrap();
            let compressed = encoder.finish().unwrap();
            
            let dir_path = format!(".git/objects/{}", &hash_str[0..2]);
            fs::create_dir_all(&dir_path).unwrap();
            let file_path = format!("{}/{}", &dir_path, &hash_str[2..]);
            fs::write(&file_path, compressed).unwrap();
        }

        // ================= UNKNOWN COMMAND =================
        _ => {
            eprintln!("Unknown command: {}", args[1]);
        }
    }
}

// ====================== WRITE-TREE FUNCTION (Stage 5) ======================
fn write_tree(dir: &Path) -> String {
    let mut entries: Vec<Vec<u8>> = Vec::new();

    // Iterate over files and directories
    let mut items: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.file_name().unwrap() != ".git") // skip .git folder
        .collect();

    // Sort alphabetically (Git requirement)
    items.sort_by_key(|p| p.file_name().unwrap().to_owned());

    for path in items {
        if path.is_file() {
            // Stage 5: create blob and get SHA-1
            let content = fs::read(&path).unwrap();
            let header = format!("blob {}\0", content.len());
            let mut store = Vec::new();
            store.extend(header.as_bytes());
            store.extend(&content);

            // Compute SHA-1 hash
            let mut hasher = Sha1::new();
            hasher.update(&store);
            let hash = hasher.finalize();
            let hash_str = format!("{:x}", hash);

            // Compress and store in .git/objects
            let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
            encoder.write_all(&store).unwrap();
            let compressed = encoder.finish().unwrap();

            let dir_path = format!(".git/objects/{}", &hash_str[0..2]);
            fs::create_dir_all(&dir_path).unwrap();
            let file_path = format!("{}/{}", &dir_path, &hash_str[2..]);
            fs::write(&file_path, compressed).unwrap();

            // Format tree entry: "<mode> <name>\0<20_byte_sha>"
            let mut entry = Vec::new();
            entry.extend(format!("100644 {}", path.file_name().unwrap().to_str().unwrap()).as_bytes());
            entry.push(0);
            entry.extend(hex_to_bytes(&hash_str));
            entries.push(entry);
  
        } else if path.is_dir() {
            // Recursively create tree for subdirectory
            let sub_tree_hash = write_tree(&path);

            // Format tree entry for directory
            let mut entry = Vec::new();
            entry.extend(format!("40000 {}", path.file_name().unwrap().to_str().unwrap()).as_bytes());
            entry.push(0);
            entry.extend(hex_to_bytes(&sub_tree_hash));
            entries.push(entry);
        }
    }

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

    tree_hash_str
}

// ====================== HELPER FUNCTION ======================
// Converts a hex string (SHA-1) to raw bytes
fn hex_to_bytes(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i+2], 16).unwrap())
        .collect()
}