use std::path::{Path, PathBuf};

pub(crate) struct SetupScratch(PathBuf);

impl SetupScratch {
    pub(crate) fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("feeder-setup-{:016x}", fastrand::u64(..)));
        std::fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for SetupScratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
