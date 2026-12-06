use fs_index::{EntryFlags as F, Metadata, Volume, VolumeId};
use std::{
    ffi::CString,
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};
pub(crate) struct Policy {
    system: u64,
    data: u64,
    root: bool,
    aliases: Vec<(PathBuf, PathBuf)>,
}
impl Policy {
    pub fn new(root: &Path) -> io::Result<Self> {
        let system = fs::metadata(root)?.dev();
        let boot = root == Path::new("/");
        let data = if boot {
            fs::metadata("/System/Volumes/Data")?.dev()
        } else {
            system
        };
        let mut aliases = Vec::new();
        if boot {
            for line in fs::read_to_string("/usr/share/firmlinks")?
                .lines()
                .filter(|s| !s.is_empty() && !s.starts_with('#'))
            {
                let (visible, real) = line
                    .split_once('\t')
                    .ok_or_else(|| io::Error::other("malformed firmlink"))?;
                aliases.push((
                    Path::new("/System/Volumes/Data").join(real),
                    PathBuf::from(visible),
                ));
            }
            aliases.sort_by_key(|x| std::cmp::Reverse(x.0.as_os_str().len()));
        }
        Ok(Self {
            system,
            data,
            root: boot,
            aliases,
        })
    }
    pub fn visible(&self, path: &Path) -> PathBuf {
        for (real, alias) in &self.aliases {
            if let Ok(tail) = path.strip_prefix(real) {
                return alias.join(tail);
            }
        }
        path.to_owned()
    }
    pub fn accepts(&self, dev: u64) -> bool {
        dev == self.system || dev == self.data
    }
    pub fn excluded(&self, p: &Path) -> bool {
        self.root
            && [
                "/dev",
                "/Volumes/.timemachine",
                "/System/Volumes/Data",
                "/System/Volumes/VM",
                "/System/Volumes/Preboot",
                "/System/Volumes/Update",
                "/System/Volumes/Recovery",
                "/System/Volumes/FieldService",
                "/System/Volumes/Hardware",
                "/System/Volumes/xarts",
                "/System/Volumes/iSCPreboot",
            ]
            .iter()
            .any(|x| p.starts_with(x))
    }
    pub fn device(&self, dev: u64) -> F {
        if dev == self.system {
            F::empty()
        } else {
            F::DATA_DEVICE
        }
    }
}
pub(crate) fn flags(raw: u32, dir: bool, link: bool, multi: bool) -> F {
    let mut f = F::empty();
    f.set(F::IS_DIR, dir);
    f.set(F::IS_SYMLINK, link);
    f.set(F::MULTILINK, multi);
    f.set(F::IS_HIDDEN, raw & libc::UF_HIDDEN != 0);
    f.set(F::IS_DATALESS, raw & 0x4000_0000 != 0);
    f
}
pub(crate) fn metadata(m: &fs::Metadata, policy: &Policy) -> Metadata {
    use std::os::macos::fs::MetadataExt as Mac;
    Metadata {
        inode: m.ino(),
        logical: m.len(),
        allocated: m.blocks() * 512,
        modified: m.mtime(),
        created: m.st_birthtime(),
        flags: flags(
            m.st_flags(),
            m.is_dir(),
            m.is_symlink(),
            m.is_file() && m.nlink() > 1,
        ) | policy.device(m.dev()),
    }
}
/// # Errors
/// Propagates canonicalization and Darwin volume UUID lookup errors.
pub fn volume(id: VolumeId, root: &Path) -> io::Result<Volume> {
    use std::fmt::Write;
    let mount = root.canonicalize()?;
    let path = CString::new(mount.as_os_str().as_encoded_bytes())?;
    let mut attrs = libc::attrlist {
        bitmapcount: 5,
        reserved: 0,
        commonattr: 0,
        volattr: libc::ATTR_VOL_INFO | libc::ATTR_VOL_UUID,
        dirattr: 0,
        fileattr: 0,
        forkattr: 0,
    };
    let mut bytes = [0u8; 20];
    // SAFETY: The terminated path and Darwin attrlist live through the call. The
    // output holds the length word and the requested 16-byte UUID.
    if unsafe {
        libc::getattrlist(
            path.as_ptr(),
            std::ptr::from_mut(&mut attrs).cast(),
            bytes.as_mut_ptr().cast(),
            bytes.len(),
            0,
        )
    } < 0
    {
        return Err(io::Error::last_os_error());
    }
    if bytes[..4] != 20u32.to_ne_bytes() {
        return Err(io::Error::other("missing volume UUID"));
    }
    let mut uuid = String::new();
    for (i, b) in bytes[4..].iter().enumerate() {
        if [4, 6, 8, 10].contains(&i) {
            uuid.push('-');
        }
        write!(uuid, "{b:02x}").map_err(io::Error::other)?;
    }
    let name = mount
        .file_name()
        .map_or_else(|| "/".into(), |x| x.to_string_lossy().into_owned());
    Ok(Volume {
        id,
        mount,
        uuid,
        name,
    })
}

#[cfg(test)]
mod tests {
    use super::{F, Path, Policy, flags};
    #[test]
    fn boot_policy_uses_both_devices_and_visible_aliases() -> std::io::Result<()> {
        let policy = Policy::new(Path::new("/"))?;
        assert!(policy.accepts(policy.system) && policy.accepts(policy.data));
        assert!(policy.excluded(Path::new("/System/Volumes/Data/Users")));
        assert_eq!(
            policy.visible(Path::new("/System/Volumes/Data/Users/test")),
            Path::new("/Users/test")
        );
        assert!(!policy.excluded(Path::new("/Users/test")));
        assert!(flags(0x4000_0000, false, false, false).contains(F::IS_DATALESS));
        Ok(())
    }
}
