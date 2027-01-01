//! Keeps the bytes of files behind links in a folder, one file each, named by
//! its id.

use std::io::{ErrorKind, SeekFrom};
use std::path::PathBuf;

use mailgate_core::kernel::{Result, Uuid, async_trait, fault};
use mailgate_core::mail::{Files, Sink, Source};
use tokio::fs::{self, File, OpenOptions};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

/// Names are ids only, so none leads out of it.
#[derive(Debug)]
pub struct Folder(PathBuf);

/// Checks that the folder is there and can be written.
pub fn open(dir: impl Into<PathBuf>) -> Result<Folder> {
    let dir = dir.into();
    let probe = dir.join(format!(".mailgate-{}", Uuid::now_v7()));
    std::fs::File::create_new(&probe).map_err(|e| {
        let words = "the folder must be there and writable (the image runs as user 65532)";
        fault(format!("{words}: {e}"))
    })?;
    std::fs::remove_file(probe)?;
    Ok(Folder(dir))
}

impl Folder {
    fn path(&self, id: Uuid) -> PathBuf {
        self.0.join(id.to_string())
    }
}

#[async_trait]
impl Files for Folder {
    async fn create(&self, id: Uuid) -> Result<Box<dyn Sink>> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        options.mode(0o600);
        Ok(Box::new(Open(options.open(self.path(id)).await?)))
    }

    async fn open(&self, id: Uuid) -> Result<Box<dyn Source>> {
        Ok(Box::new(Open(File::open(self.path(id)).await?)))
    }

    // A download that runs keeps the file until it ends.
    async fn delete(&self, id: Uuid) -> Result<()> {
        match fs::remove_file(self.path(id)).await {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }

    // What has another kind of name is not ours.
    async fn list(&self) -> Result<Vec<Uuid>> {
        let mut entries = fs::read_dir(&self.0).await?;
        let mut list = Vec::new();
        while let Some(entry) = entries.next_entry().await? {
            let name = entry.file_name();
            if let Some(name) = name.to_str()
                && let Ok(id) = Uuid::parse_str(name)
                && id.to_string() == name
            {
                list.push(id);
            }
        }
        Ok(list)
    }
}

struct Open(File);

#[async_trait]
impl Sink for Open {
    async fn write(&mut self, data: &[u8]) -> Result<()> {
        self.0.write_all(data).await?;
        // Only now it is known whether it worked; `sync_all` does not tell.
        Ok(self.0.flush().await?)
    }

    // On the disk, not only in the system's memory.
    async fn close(self: Box<Self>) -> Result<()> {
        Ok(self.0.sync_all().await?)
    }
}

#[async_trait]
impl Source for Open {
    async fn read(&mut self, offset: u64, most: usize) -> Result<Vec<u8>> {
        self.0.seek(SeekFrom::Start(offset)).await?;
        let mut data = vec![0; most];
        let n = self.0.read(&mut data).await?;
        data.truncate(n);
        Ok(data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_folder() {
        let dir = tempfile::tempdir().unwrap();
        let folder = open(dir.path()).unwrap();
        let foreign = dir.path().join("notes.txt");
        std::fs::write(&foreign, "").unwrap();

        let id = Uuid::now_v7();
        let mut file = folder.create(id).await.unwrap();
        file.write(b"hel").await.unwrap();
        file.write(b"lo").await.unwrap();
        file.close().await.unwrap();
        assert!(folder.create(id).await.is_err(), "a file was overwritten");
        // Like a full disk: a write that fails says so itself.
        let mut closed = Open(File::open(folder.path(id)).await.unwrap());
        assert!(closed.write(b"more").await.is_err());

        let mut file = folder.open(id).await.unwrap();
        for (offset, most, want) in [(1, 9, "ello"), (0, 2, "he"), (5, 9, ""), (9, 9, "")] {
            let read = file.read(offset, most).await.unwrap();
            assert_eq!(read, want.as_bytes(), "{offset}");
        }
        drop(file);
        assert_eq!(folder.list().await.unwrap(), [id]);
        for _ in 0..2 {
            // The second time there is nothing to delete.
            folder.delete(id).await.unwrap();
        }
        assert!(folder.list().await.unwrap().is_empty());
        assert!(folder.open(id).await.is_err());
        assert!(foreign.exists(), "a foreign file is gone");
        let e = open(dir.path().join("missing")).unwrap_err().to_string();
        assert!(e.contains("must be there and writable"), "{e}");
    }
}
