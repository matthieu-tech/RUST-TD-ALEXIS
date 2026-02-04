use std::env;
use std::fs;
use std::io::{Read, Write, Cursor};
use std::path::{Path, PathBuf};
use flate2::{read::ZlibDecoder, write::ZlibEncoder, Compression};
use sha1::{Sha1, Digest};
use std::collections::HashMap;
use reqwest::blocking::Client;

// ====================== PKT-LINE UTILITIES ======================

fn read_pkt_line(reader: &mut impl Read) -> Result<Vec<u8>, std::io::Error> {
    let mut len_buf = [0u8; 4];
    reader.read_exact(&mut len_buf)?;
    
    let len_str = std::str::from_utf8(&len_buf)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    
    let len = u16::from_str_radix(len_str, 16)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    
    if len == 0 {
        return Ok(vec![]); // Flush packet
    }
    
    if len < 4 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "Invalid pkt-line length"
        ));
    }
    
    let data_len = (len as usize) - 4;
    let mut data = vec![0u8; data_len];
    reader.read_exact(&mut data)?;
    
    Ok(data)
}

fn write_pkt_line(writer: &mut Vec<u8>, data: &[u8]) {
    let len = data.len() + 4;
    let len_hex = format!("{:04x}", len);
    writer.extend_from_slice(len_hex.as_bytes());
    writer.extend_from_slice(data);
}

fn write_flush(writer: &mut Vec<u8>) {
    writer.extend_from_slice(b"0000");
}

// ====================== HTTP UTILITIES ===========================
fn discover_refs(repo_url: &str) -> Result<(String, Vec<(String, String)>), String> {
    let url = format!("{}/info/refs?service=git-upload-pack", repo_url);
    
    let client = Client::new();
    // Don't advertise v2 - use v1 which is more compatible
    let response = client.get(&url)
        .send()
        .map_err(|e| format!("HTTP GET failed: {}", e))?;
    
    if !response.status().is_success() {
        return Err(format!("HTTP error: {}", response.status()));
    }
    
    let body = response.bytes()
        .map_err(|e| format!("Failed to read response: {}", e))?;
    
    let mut cursor = Cursor::new(body.as_ref());
    let mut refs = Vec::new();
    let mut head_ref = String::new();
    
    // Read service line
    let service_line = read_pkt_line(&mut cursor)
        .map_err(|e| format!("Failed to read service line: {}", e))?;
    
    eprintln!("Service line: {:?}", String::from_utf8_lossy(&service_line));
    
    // Read flush
    let flush = read_pkt_line(&mut cursor)
        .map_err(|e| format!("Failed to read flush: {}", e))?;
    
    if !flush.is_empty() {
        return Err("Expected flush after service line".to_string());
    }
    
    // Read ref advertisements (protocol v1 format)
    let mut first_line = true;
    loop {
        let line = read_pkt_line(&mut cursor)
            .map_err(|e| format!("Failed to read ref line: {}", e))?;
        
        if line.is_empty() {
            break;
        }
        
        let line_str = String::from_utf8_lossy(&line);
        eprintln!("Ref line: {:?}", line_str.trim());
        
        // Parse: "<hash> <refname>[\0<capabilities>]\n"
        let line_trimmed = line_str.trim_end();
        
        let parts: Vec<&str> = line_trimmed.splitn(2, ' ').collect();
        if parts.len() != 2 {
            continue;
        }
        
        let hash = parts[0];
        let rest = parts[1];
        
        if hash.len() != 40 || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
            continue;
        }
        
        let (ref_name, capabilities) = if let Some(null_pos) = rest.find('\0') {
            (&rest[..null_pos], Some(&rest[null_pos + 1..]))
        } else {
            (rest, None)
        };
        
        if first_line {
            if let Some(caps) = capabilities {
                for cap in caps.split_whitespace() {
                    if cap.starts_with("symref=HEAD:") {
                        head_ref = cap.trim_start_matches("symref=HEAD:").to_string();
                        eprintln!("Found HEAD symref: {}", head_ref);
                    }
                }
            }
            first_line = false;
        }
        
        eprintln!("Adding ref: {} -> {}", ref_name, hash);
        refs.push((ref_name.to_string(), hash.to_string()));
    }
    
    if refs.is_empty() {
        return Err("No refs found".to_string());
    }
    
    Ok((head_ref, refs))
}

fn fetch_packfile(repo_url: &str, want_hash: &str) -> Result<Vec<u8>, String> {
    let url = format!("{}/git-upload-pack", repo_url);
    
    let mut request_body = Vec::new();
    
    // Protocol v1 style request
    let want_line = format!("want {} multi_ack_detailed side-band-64k thin-pack ofs-delta agent=git/my-git\n", want_hash);
    write_pkt_line(&mut request_body, want_line.as_bytes());
    write_flush(&mut request_body);
    
    write_pkt_line(&mut request_body, b"done\n");
    
    eprintln!("Request size: {} bytes", request_body.len());
    eprintln!("Fetching commit: {}", want_hash);
    
    let client = Client::new();
    let response = client.post(&url)
        .header("Content-Type", "application/x-git-upload-pack-request")
        .body(request_body)
        .send()
        .map_err(|e| format!("POST failed: {}", e))?;
    
    eprintln!("Response status: {}", response.status());
    
    if !response.status().is_success() {
        return Err(format!("HTTP error: {}", response.status()));
    }
    
    let body = response.bytes()
        .map_err(|e| format!("Failed to read response: {}", e))?;
    
    eprintln!("Response size: {} bytes", body.len());
    
    if body.len() > 0 {
        let preview_len = std::cmp::min(100, body.len());
        eprintln!("First bytes: {:?}", &body[..preview_len]);
    }
    
    Ok(body.to_vec())
}

// ====================== PACKFILE PARSING =========================

fn extract_packfile_from_response(response: &[u8]) -> Result<Vec<u8>, String> {
    let mut cursor = Cursor::new(response);
    let mut packfile_data = Vec::new();
    
    eprintln!("Response size: {} bytes", response.len());
    
    // Read all pkt-lines and extract sideband data
    loop {
        let line = match read_pkt_line(&mut cursor) {
            Ok(line) => line,
            Err(_) => {
                eprintln!("End of pkt-lines");
                break;
            }
        };
        
        if line.is_empty() {
            eprintln!("Flush packet");
            continue; // Skip flush packets, keep reading
        }
        
        // Check if this is sideband-encoded data
        if line.len() > 1 {
            let sideband = line[0];
            match sideband {
                1 => {
                    // Packfile data
                    packfile_data.extend_from_slice(&line[1..]);
                },
                2 => {
                    // Progress message (already printed by "Ack:" lines)
                    let msg = String::from_utf8_lossy(&line[1..]);
                    if !msg.trim().is_empty() {
                        eprintln!("Progress: {}", msg.trim());
                    }
                },
                3 => {
                    // Error message
                    let msg = String::from_utf8_lossy(&line[1..]);
                    return Err(format!("Server error: {}", msg));
                },
                _ => {
                    // Not sideband data, might be text response
                    let line_str = String::from_utf8_lossy(&line);
                    if line_str.contains("NAK") || line_str.contains("ACK") {
                        eprintln!("Ack: {}", line_str.trim());
                    }
                }
            }
        }
    }
    
    eprintln!("Extracted packfile: {} bytes", packfile_data.len());
    
    // Verify we got a valid packfile
    if packfile_data.len() < 12 {
        return Err(format!("Packfile too small: {} bytes", packfile_data.len()));
    }
    
    if &packfile_data[0..4] != b"PACK" {
        return Err("Invalid packfile signature".to_string());
    }
    
    eprintln!("Valid PACK signature found");
    
    Ok(packfile_data)
}

fn read_packfile_header(cursor: &mut Cursor<&[u8]>) -> Result<u32, String> {
    let mut header = [0u8; 12];
    cursor.read_exact(&mut header)
        .map_err(|e| format!("Failed to read header: {}", e))?;
    
    // Check signature
    if &header[0..4] != b"PACK" {
        return Err("Invalid packfile signature".to_string());
    }
    
    // Check version
    let version = u32::from_be_bytes([header[4], header[5], header[6], header[7]]);
    if version != 2 {
        return Err(format!("Unsupported version: {}", version));
    }
    
    // Get object count
    let count = u32::from_be_bytes([header[8], header[9], header[10], header[11]]);
    
    Ok(count)
}

fn read_size_encoding(cursor: &mut Cursor<&[u8]>) -> Result<usize, String> {
    let mut size = 0usize;
    let mut shift = 0;
    
    loop {
        let mut byte = [0u8; 1];
        cursor.read_exact(&mut byte)
            .map_err(|e| format!("Failed to read size byte: {}", e))?;
        let b = byte[0];
        
        size |= ((b & 0x7F) as usize) << shift;
        
        if b & 0x80 == 0 {
            break;
        }
        
        shift += 7;
    }
    
    Ok(size)
}

fn read_object_header(cursor: &mut Cursor<&[u8]>) -> Result<(u8, usize), String> {
    let mut byte = [0u8; 1];
    cursor.read_exact(&mut byte)
        .map_err(|e| format!("Failed to read object header: {}", e))?;
    let b = byte[0];
    
    // Extract type (3 bits: bits 4-6)
    let obj_type = (b >> 4) & 0x07;
    
    // Extract size (4 bits from first byte)
    let mut size = (b & 0x0F) as usize;
    let mut shift = 4;
    let mut continue_bit = b & 0x80;
    
    while continue_bit != 0 {
        cursor.read_exact(&mut byte)
            .map_err(|e| format!("Failed to read size continuation: {}", e))?;
        let b = byte[0];
        
        size |= ((b & 0x7F) as usize) << shift;
        shift += 7;
        continue_bit = b & 0x80;
    }
    
    Ok((obj_type, size))
}

// ====================== OBJECT UNPACKING =========================

fn unpack_object(
    cursor: &mut Cursor<&[u8]>,
    objects: &mut HashMap<String, Vec<u8>>,
) -> Result<String, String> {
    let (obj_type, size) = read_object_header(cursor)?;
    
    match obj_type {
        1 => unpack_commit(cursor, size, objects),
        2 => unpack_tree(cursor, size, objects),
        3 => unpack_blob(cursor, size, objects),
        7 => unpack_ref_delta(cursor, size, objects),
        _ => Err(format!("Unsupported object type: {}", obj_type)),
    }
}

fn unpack_commit(
    cursor: &mut Cursor<&[u8]>,
    _size: usize,
    objects: &mut HashMap<String, Vec<u8>>,
) -> Result<String, String> {
    let mut decoder = ZlibDecoder::new(cursor);
    let mut decompressed = Vec::new();
    decoder.read_to_end(&mut decompressed)
        .map_err(|e| format!("Decompression failed: {}", e))?;
    
    let header = format!("commit {}\0", decompressed.len());
    let mut store = Vec::new();
    store.extend(header.as_bytes());
    store.extend(&decompressed);
    
    let hash_str = save_object(&store)?;
    objects.insert(hash_str.clone(), decompressed);
    
    Ok(hash_str)
}

fn unpack_tree(
    cursor: &mut Cursor<&[u8]>,
    _size: usize,
    objects: &mut HashMap<String, Vec<u8>>,
) -> Result<String, String> {
    let mut decoder = ZlibDecoder::new(cursor);
    let mut decompressed = Vec::new();
    decoder.read_to_end(&mut decompressed)
        .map_err(|e| format!("Decompression failed: {}", e))?;
    
    let header = format!("tree {}\0", decompressed.len());
    let mut store = Vec::new();
    store.extend(header.as_bytes());
    store.extend(&decompressed);
    
    let hash_str = save_object(&store)?;
    objects.insert(hash_str.clone(), decompressed);
    
    Ok(hash_str)
}

fn unpack_blob(
    cursor: &mut Cursor<&[u8]>,
    _size: usize,
    objects: &mut HashMap<String, Vec<u8>>,
) -> Result<String, String> {
    let mut decoder = ZlibDecoder::new(cursor);
    let mut decompressed = Vec::new();
    decoder.read_to_end(&mut decompressed)
        .map_err(|e| format!("Decompression failed: {}", e))?;
    
    let header = format!("blob {}\0", decompressed.len());
    let mut store = Vec::new();
    store.extend(header.as_bytes());
    store.extend(&decompressed);
    
    let hash_str = save_object(&store)?;
    objects.insert(hash_str.clone(), decompressed);
    
    Ok(hash_str)
}

fn unpack_ref_delta(
    cursor: &mut Cursor<&[u8]>,
    _size: usize,
    objects: &mut HashMap<String, Vec<u8>>,
) -> Result<String, String> {
    // Read base object SHA-1 (20 bytes)
    let mut base_sha = [0u8; 20];
    cursor.read_exact(&mut base_sha)
        .map_err(|e| format!("Failed to read base SHA: {}", e))?;
    let base_hash = hex::encode(base_sha);
    
    // Read and decompress delta data
    let mut decoder = ZlibDecoder::new(cursor);
    let mut delta_data = Vec::new();
    decoder.read_to_end(&mut delta_data)
        .map_err(|e| format!("Decompression failed: {}", e))?;
    
    // Get base object
    let base_content = if let Some(content) = objects.get(&base_hash) {
        content.clone()
    } else {
        // Try to load from disk
        load_object_content(&base_hash)?
    };
    
    // Apply delta
    let result = apply_delta(&base_content, &delta_data)?;
    
    // Determine object type from base
    let obj_type = determine_object_type(&base_hash)?;
    
    // Create new object
    let header = format!("{} {}\0", obj_type, result.len());
    let mut store = Vec::new();
    store.extend(header.as_bytes());
    store.extend(&result);
    
    let hash_str = save_object(&store)?;
    objects.insert(hash_str.clone(), result);
    
    Ok(hash_str)
}

fn apply_delta(base: &[u8], delta: &[u8]) -> Result<Vec<u8>, String> {
    let mut cursor = 0;
    
    // Read base size
    let (base_size, bytes_read) = read_delta_size(&delta[cursor..])?;
    cursor += bytes_read;
    
    if base_size != base.len() {
        return Err(format!("Base size mismatch: expected {}, got {}", base_size, base.len()));
    }
    
    // Read result size
    let (result_size, bytes_read) = read_delta_size(&delta[cursor..])?;
    cursor += bytes_read;
    
    let mut result = Vec::with_capacity(result_size);
    
    // Process delta instructions
    while cursor < delta.len() {
        let cmd = delta[cursor];
        cursor += 1;
        
        if cmd == 0 {
            return Err("Invalid delta command: 0".to_string());
        }
        
        if cmd & 0x80 != 0 {
            // Copy from base
            let mut offset = 0usize;
            let mut size = 0usize;
            
            // Read offset (up to 4 bytes)
            for i in 0..4 {
                if cmd & (1 << i) != 0 {
                    offset |= (delta[cursor] as usize) << (i * 8);
                    cursor += 1;
                }
            }
            
            // Read size (up to 3 bytes)
            for i in 0..3 {
                if cmd & (1 << (i + 4)) != 0 {
                    size |= (delta[cursor] as usize) << (i * 8);
                    cursor += 1;
                }
            }
            
            if size == 0 {
                size = 0x10000;
            }
            
            // Copy from base
            if offset + size > base.len() {
                return Err(format!("Copy beyond base: offset={}, size={}, base_len={}", 
                    offset, size, base.len()));
            }
            result.extend_from_slice(&base[offset..offset + size]);
            
        } else {
            // Insert new data
            let size = cmd as usize;
            if cursor + size > delta.len() {
                return Err("Insert beyond delta data".to_string());
            }
            result.extend_from_slice(&delta[cursor..cursor + size]);
            cursor += size;
        }
    }
    
    if result.len() != result_size {
        return Err(format!("Result size mismatch: expected {}, got {}", 
            result_size, result.len()));
    }
    
    Ok(result)
}

fn read_delta_size(data: &[u8]) -> Result<(usize, usize), String> {
    let mut size = 0usize;
    let mut shift = 0;
    let mut bytes_read = 0;
    
    loop {
        if bytes_read >= data.len() {
            return Err("Unexpected end of delta data".to_string());
        }
        
        let byte = data[bytes_read];
        bytes_read += 1;
        
        size |= ((byte & 0x7F) as usize) << shift;
        
        if byte & 0x80 == 0 {
            break;
        }
        
        shift += 7;
    }
    
    Ok((size, bytes_read))
}

fn save_object(store: &[u8]) -> Result<String, String> {
    let mut hasher = Sha1::new();
    hasher.update(store);
    let hash = hasher.finalize();
    let hash_str = format!("{:x}", hash);
    
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(store)
        .map_err(|e| format!("Compression failed: {}", e))?;
    let compressed = encoder.finish()
        .map_err(|e| format!("Compression finish failed: {}", e))?;
    
    let dir_path = format!(".git/objects/{}", &hash_str[0..2]);
    fs::create_dir_all(&dir_path)
        .map_err(|e| format!("Failed to create directory: {}", e))?;
    let file_path = format!("{}/{}", &dir_path, &hash_str[2..]);
    if !Path::new(&file_path).exists() {
        fs::write(&file_path, compressed)
            .map_err(|e| format!("Failed to write object: {}", e))?;
    }

    Ok(hash_str)
}

fn load_object_content(hash: &str) -> Result<Vec<u8>, String> {
    let path = format!(".git/objects/{}/{}", &hash[0..2], &hash[2..]);
    let compressed = fs::read(&path)
        .map_err(|e| format!("Failed to read object {}: {}", hash, e))?;
    
    let mut decoder = ZlibDecoder::new(&compressed[..]);
    let mut decompressed = Vec::new();
    decoder.read_to_end(&mut decompressed)
        .map_err(|e| format!("Decompression failed: {}", e))?;
    
    // Skip header
    let null_index = decompressed.iter().position(|&b| b == 0)
        .ok_or("Invalid object format")?;
    
    Ok(decompressed[null_index + 1..].to_vec())
}

fn determine_object_type(hash: &str) -> Result<String, String> {
    let path = format!(".git/objects/{}/{}", &hash[0..2], &hash[2..]);
    let compressed = fs::read(&path)
        .map_err(|e| format!("Failed to read object: {}", e))?;
    
    let mut decoder = ZlibDecoder::new(&compressed[..]);
    let mut decompressed = Vec::new();
    decoder.read_to_end(&mut decompressed)
        .map_err(|e| format!("Decompression failed: {}", e))?;
    
    // Parse header
    let null_index = decompressed.iter().position(|&b| b == 0)
        .ok_or("Invalid object format")?;
    let header = String::from_utf8_lossy(&decompressed[..null_index]);
    let obj_type = header.split_whitespace().next()
        .ok_or("Invalid object header")?;
    
    Ok(obj_type.to_string())
}

// ====================== CHECKOUT ==================================

fn checkout_commit(commit_hash: &str) -> Result<(), String> {
    // Read commit object
    let commit_data = load_object_content(commit_hash)?;
    let commit_str = String::from_utf8_lossy(&commit_data);
    
    // Extract tree hash (first line: "tree <hash>")
    let tree_hash = commit_str.lines()
        .find(|line| line.starts_with("tree "))
        .ok_or("No tree in commit")?
        .trim_start_matches("tree ")
        .trim();
    
    // Checkout tree
    checkout_tree(tree_hash, Path::new("."))?;
    
    Ok(())
}

fn checkout_tree(tree_hash: &str, dir: &Path) -> Result<(), String> {
    let tree_data = load_object_content(tree_hash)?;
    
    let mut i = 0;
    while i < tree_data.len() {
        // Read mode
        let mode_end = tree_data[i..].iter().position(|&b| b == b' ')
            .ok_or("Invalid tree entry")?;
        let mode = String::from_utf8_lossy(&tree_data[i..i + mode_end]);
        i += mode_end + 1;
        
        // Read name
        let name_end = tree_data[i..].iter().position(|&b| b == 0)
            .ok_or("Invalid tree entry")?;
        let name = String::from_utf8_lossy(&tree_data[i..i + name_end]);
        i += name_end + 1;
        
        // Read SHA (20 bytes)
        if i + 20 > tree_data.len() {
            return Err("Invalid tree entry: not enough data for SHA".to_string());
        }
        let sha_bytes = &tree_data[i..i + 20];
        let sha = hex::encode(sha_bytes);
        i += 20;
        
        let path = dir.join(name.as_ref());
        
        if mode.starts_with("100") {
            // File
            let content = load_object_content(&sha)?;
            fs::write(&path, content)
                .map_err(|e| format!("Failed to write file: {}", e))?;
            
            // Set executable permission if needed
            #[cfg(unix)]
            if mode.as_ref() == "100755" {
                use std::os::unix::fs::PermissionsExt;
                let perms = fs::Permissions::from_mode(0o755);
                fs::set_permissions(&path, perms)
                    .map_err(|e| format!("Failed to set permissions: {}", e))?;
            }
        } else if mode.as_ref() == "40000" {
            // Directory
            fs::create_dir_all(&path)
                .map_err(|e| format!("Failed to create directory: {}", e))?;
            checkout_tree(&sha, &path)?;
        }
    }
    
    Ok(())
}

// ====================== UNPACK PACKFILE ===========================

fn unpack_packfile(packfile_data: &[u8]) -> Result<(), String> {
    let mut cursor = Cursor::new(packfile_data);
    
    // Read header
    let obj_count = read_packfile_header(&mut cursor)?;
    
    eprintln!("Packfile contains {} objects", obj_count);
    
    let mut objects = HashMap::new();
    let mut all_objects = Vec::new();
    
    // First pass: read all objects and store their positions
    for i in 0..obj_count {
        let pos = cursor.position();
        let (obj_type, _size) = read_object_header(&mut cursor)?;
        
        eprintln!("Object {}: type={} at position={}", i, obj_type, pos);
        
        all_objects.push((pos, obj_type));
        
        // Skip the object data for now
        if obj_type == 7 {
            // REF_DELTA: skip base SHA + compressed data
            let mut base_sha = [0u8; 20];
            cursor.read_exact(&mut base_sha).map_err(|e| e.to_string())?;
            
            // Skip compressed delta data
            let mut decoder = ZlibDecoder::new(&mut cursor);
            let mut temp = Vec::new();
            decoder.read_to_end(&mut temp).map_err(|e| e.to_string())?;
        } else {
            // Regular object: skip compressed data
            let mut decoder = ZlibDecoder::new(&mut cursor);
            let mut temp = Vec::new();
            decoder.read_to_end(&mut temp).map_err(|e| e.to_string())?;
        }
    }
    
    eprintln!("First pass complete, now unpacking objects...");
    
    // Second pass: unpack all objects
    for (i, (pos, obj_type)) in all_objects.iter().enumerate() {
        eprintln!("Unpacking object {} (type {})", i, obj_type);
        cursor.set_position(*pos);
        
        match unpack_object(&mut cursor, &mut objects) {
            Ok(hash) => {
                eprintln!("  -> Unpacked: {}", hash);
            }
            Err(e) => {
                eprintln!("  -> Error: {}", e);
                // Continue with other objects
            }
        }
    }
    
    eprintln!("Unpacked {} objects total", objects.len());
    
    Ok(())
}

// ====================== MAIN FUNCTION =============================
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
            if !Path::new(&file_path).exists() {
                fs::write(&file_path, compressed).unwrap();
            }
        }

        // ================= GIT LS-TREE (Stage 4) =====================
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
            if !Path::new(&file_path).exists() {
                fs::write(&file_path, compressed).unwrap();
            }
        }

        //==================== GIT CLONE (Stage 7) =================
        "clone" => {
            if args.len() != 4 {
                eprintln!("Usage: git clone <repository> <directory>");
                std::process::exit(1);
            }
            
            let repo_url = &args[2];
            let target_dir = &args[3];
            
            // Create target directory
            if let Err(e) = fs::create_dir_all(target_dir) {
                eprintln!("Failed to create directory {}: {}", target_dir, e);
                std::process::exit(1);
            }
            
            // Change to target directory
            if let Err(e) = env::set_current_dir(target_dir) {
                eprintln!("Failed to change to directory {}: {}", target_dir, e);
                std::process::exit(1);
            }
            
            // Initialize .git structure
            fs::create_dir(".git").unwrap();
            fs::create_dir(".git/objects").unwrap();
            fs::create_dir(".git/refs").unwrap();
            fs::create_dir(".git/refs/heads").unwrap();
            fs::write(".git/HEAD", "ref: refs/heads/main\n").unwrap();
            
            println!("Cloning into '{}'...", target_dir);
            
            // Discover refs
            let (head_ref, refs) = match discover_refs(repo_url) {
                Ok(result) => result,
                Err(e) => {
                    eprintln!("Failed to discover refs: {}", e);
                    std::process::exit(1);
                }
            };
            
            // Debug: print what we found
            eprintln!("Found {} refs", refs.len());
            eprintln!("HEAD symref: {:?}", head_ref);
            
            // Find HEAD commit hash - try multiple strategies
            let head_hash = {
                // Strategy 1: If we have a symbolic ref, use it
                if !head_ref.is_empty() {
                    if let Some((_, hash)) = refs.iter().find(|(name, _)| name == &head_ref) {
                        hash.clone()
                    } else {
                        // Strategy 2: Look for direct HEAD ref
                        if let Some((_, hash)) = refs.iter().find(|(name, _)| name == "HEAD") {
                            hash.clone()
                        } else {
                            // Strategy 3: Use refs/heads/master
                            if let Some((_, hash)) = refs.iter().find(|(name, _)| name == "refs/heads/master") {
                                hash.clone()
                            } else {
                                // Strategy 4: Use refs/heads/main
                                if let Some((_, hash)) = refs.iter().find(|(name, _)| name == "refs/heads/main") {
                                    hash.clone()
                                } else {
                                    // Strategy 5: Use first ref
                                    if let Some((name, hash)) = refs.first() {
                                        eprintln!("Using first available ref: {}", name);
                                        hash.clone()
                                    } else {
                                        eprintln!("No refs found");
                                        std::process::exit(1);
                                    }
                                }
                            }
                        }
                    }
                } else {
                    // No symbolic ref, try to find HEAD or master/main
                    if let Some((_, hash)) = refs.iter().find(|(name, _)| name == "HEAD") {
                        hash.clone()
                    } else if let Some((_, hash)) = refs.iter().find(|(name, _)| name == "refs/heads/master") {
                        hash.clone()
                    } else if let Some((_, hash)) = refs.iter().find(|(name, _)| name == "refs/heads/main") {
                        hash.clone()
                    } else if let Some((_, hash)) = refs.first() {
                        eprintln!("Using first available ref");
                        hash.clone()
                    } else {
                        eprintln!("No HEAD ref found");
                        std::process::exit(1);
                    }
                }
            };
            
            eprintln!("Using commit: {}", head_hash);
            println!("Fetching objects...");
            
            // Fetch packfile
            let response = match fetch_packfile(repo_url, &head_hash) {
                Ok(data) => data,
                Err(e) => {
                    eprintln!("Failed to fetch packfile: {}", e);
                    std::process::exit(1);
                }
            };
            
            // Extract packfile from response
            let packfile = match extract_packfile_from_response(&response) {
                Ok(data) => data,
                Err(e) => {
                    eprintln!("Failed to extract packfile: {}", e);
                    std::process::exit(1);
                }
            };
            
            if packfile.is_empty() {
                eprintln!("Received empty packfile");
                std::process::exit(1);
            }
            
            eprintln!("Packfile size: {} bytes", packfile.len());
            
            // Unpack objects
            if let Err(e) = unpack_packfile(&packfile) {
                eprintln!("Failed to unpack objects: {}", e);
                std::process::exit(1);
            }
            
            println!("Checking out files...");
            
            // Checkout HEAD commit
            if let Err(e) = checkout_commit(&head_hash) {
                eprintln!("Failed to checkout: {}", e);
                std::process::exit(1);
            }
            
            // Update HEAD to point to the correct branch
            let branch_name = if !head_ref.is_empty() {
                head_ref.clone()
            } else {
                // Try to find which branch this commit is on
                if refs.iter().any(|(name, hash)| name == "refs/heads/master" && hash == &head_hash) {
                    "refs/heads/master".to_string()
                } else if refs.iter().any(|(name, hash)| name == "refs/heads/main" && hash == &head_hash) {
                    "refs/heads/main".to_string()
                } else {
                    "".to_string()
                }
            };
            
            if !branch_name.is_empty() {
                let head_content = format!("ref: {}\n", branch_name);
                fs::write(".git/HEAD", head_content).unwrap();
                
                let ref_path = format!(".git/{}", branch_name);
                if let Some(parent) = Path::new(&ref_path).parent() {
                    fs::create_dir_all(parent).unwrap();
                }
                fs::write(&ref_path, format!("{}\n", head_hash)).unwrap();
            } else {
                // Detached HEAD
                fs::write(".git/HEAD", format!("{}\n", head_hash)).unwrap();
            }
            
            println!("Done.");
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
            if !Path::new(&file_path).exists() {
                fs::write(&file_path, compressed).unwrap();
            }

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
    if !Path::new(&file_path).exists() {
        fs::write(&file_path, compressed).unwrap();
    }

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