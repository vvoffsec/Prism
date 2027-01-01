//! A receipt identifies exactly one freshly created child of the profile.
//! Interrupted work is never reclaimed by scanning the profile.
use crate::{
    artifacts::cleanup::{
        key, pin,
        retention::{pin_directory, Handles},
    },
    err, Result,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

pub fn free_space(home: &Path) -> Option<u64> {
    let _home = pin(home).ok()?;
    prism_disposition::available_bytes(home).ok()
}

pub fn allowed(bytes: Option<u64>, low_space: bool) -> bool {
    bytes.is_some_and(|n| n >= 2 << 30 || low_space)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    id: [u8; 16],
    parent: (u64, u64),
    root: (u64, u64),
}

impl Receipt {
    pub fn id(&self) -> String {
        format!("verify-{}", uuid::Uuid::from_bytes(self.id).simple())
    }
    pub fn path(&self, home: &Path) -> PathBuf {
        home.join(self.id())
    }
    pub fn reserve(home: &Path) -> Result<Self> {
        let parent = pin(home)?;
        let mut receipt = Self {
            id: uuid::Uuid::new_v4().into_bytes(),
            parent: key(&parent)?,
            root: (0, 0),
        };
        let path = receipt.path(home);
        fs::create_dir(&path).map_err(err)?;
        receipt.root = key(&pin(&path)?)?;
        Ok(receipt)
    }
    pub fn verify(&self, home: &Path) -> Result<(File, File)> {
        let parent = pin(home)?;
        if key(&parent)? != self.parent {
            return Err("Profile moved.".into());
        }
        let dir = pin(&self.path(home))?;
        if key(&dir)? != self.root {
            return Err("Private directory replaced.".into());
        }
        Ok((parent, dir))
    }
    // Only the process completing a successful attempt may initiate deletion.
    pub(super) fn reclaim(&self, home: &Path) -> Result<()> {
        let parent = pin(home)?;
        if key(&parent)? != self.parent {
            return Err("Profile moved.".into());
        }
        let path = self.path(home);
        let root = pin_directory(&path)?;
        if key(&root)? != self.root {
            return Err("Private directory replaced.".into());
        }
        let mut held = Handles::default();
        collect(&mut held, &path, root, 0, &mut 100_000)?;
        held.remove()
    }
}

// Withhold delete sharing throughout descent. A new child after enumeration
// makes its parent nonempty and is never included by a recursive fallback.
fn collect(
    held: &mut Handles,
    dir: &Path,
    handle: File,
    depth: usize,
    left: &mut usize,
) -> Result<()> {
    if depth > 80 {
        return Err("Private folder too deep.".into());
    }
    for entry in fs::read_dir(dir).map_err(err)? {
        *left = left.checked_sub(1).ok_or("Too many private files.")?;
        let path = entry.map_err(err)?.path();
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("Unsupported file name.")?;
        if name.ends_with([' ', '.']) || name.contains(':') || name.eq_ignore_ascii_case(".git") {
            return Err("Ambiguous or protected private entry.".into());
        }
        let m = fs::symlink_metadata(&path).map_err(err)?;
        if m.file_attributes() & 0x400 != 0 {
            return Err("Redirected private file.".into());
        }
        if m.is_dir() {
            collect(held, &path, pin_directory(&path)?, depth + 1, left)?;
        } else {
            let f = File::options()
                .access_mode(0x80000000 | 0x10000)
                .share_mode(0)
                .custom_flags(0x00200000)
                .open(&path)
                .map_err(err)?;
            let m = f.metadata().map_err(err)?;
            if !m.is_file()
                || m.file_attributes() & 0x400 != 0
                || m.permissions().readonly()
                || winapi_util::file::information(&f)
                    .map_err(err)?
                    .number_of_links()
                    != 1
                || !prism_disposition::single_stream(&f).map_err(err)?
            {
                return Err("Protected or linked private file.".into());
            }
            held.files.push(f);
        }
    }
    held.dirs.push(handle);
    Ok(())
}
