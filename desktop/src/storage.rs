use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

// Sync the directory entry before using a backup to authorize a device write.
// Only the writer that created a temporary file may remove it.
pub(crate) fn atomic_write(path: &Path, data: &[u8], mode: u32) -> io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let dir = File::open(parent)?;
    for _ in 0..64 {
        let nonce = NEXT.fetch_add(1, Ordering::Relaxed);
        let tmp = parent.join(format!(".misty-tmp-{}-{nonce}", std::process::id()));
        if tmp == path {
            continue;
        }
        let mut file = match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&tmp)
        {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            other => other?,
        };
        let result = (|| {
            file.write_all(data)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&tmp, path)
        })();
        if let Err(e) = result {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        return dir.sync_all();
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "No unused temporary filename",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn stale_files_and_concurrent_writers() {
        let root = std::env::temp_dir().join(format!("misty-store-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let dest = root.join("bindings.json");
        let stale = dest.with_extension("misty-tmp");
        fs::write(&stale, b"keep").unwrap();
        let other = root.join(format!(".misty-tmp-{}-0", std::process::id()));
        fs::write(&other, b"other").unwrap();
        std::thread::scope(|scope| {
            for byte in 1..=8 {
                let path = &dest;
                scope.spawn(move || atomic_write(path, &[byte; 4096], 0o600).unwrap());
            }
        });
        let data = fs::read(&dest).unwrap();
        assert_eq!(data.len(), 4096);
        assert!(data.iter().all(|b| *b == data[0]));
        assert_eq!(
            fs::metadata(&dest).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(fs::read(stale).unwrap(), b"keep");
        assert_eq!(fs::read(other).unwrap(), b"other");
        let bad = root.join("dir");
        fs::create_dir(&bad).unwrap();
        assert!(atomic_write(&bad, b"fail", 0o600).is_err());
        assert_eq!(fs::read_dir(&root).unwrap().count(), 4);
        fs::remove_dir_all(&root).unwrap();
    }
}
