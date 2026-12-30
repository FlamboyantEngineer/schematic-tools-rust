//! Give each synthetic model or export its own job, including on a failed assertion.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

pub struct Dir(pub PathBuf, Option<File>);

impl Dir {
    pub fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let pid = std::process::id();
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        if let Some(root) = std::env::var_os("PCB_TEST_TMPDIR") {
            let root = PathBuf::from(root);
            let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
                .ancestors()
                .nth(2)
                .unwrap();
            let name = root.file_name().unwrap();
            assert_eq!(root.parent(), Some(workspace));
            assert_eq!(
                root.canonicalize().unwrap(),
                workspace.canonicalize().unwrap().join(name)
            );
            let token = name.to_str().unwrap().strip_prefix(".pcb-test-").unwrap();
            assert!(token.len() == 32 && token.bytes().all(|b| b.is_ascii_hexdigit()));
            for file in [".owner", ".lease"] {
                assert!(root.join(file).symlink_metadata().unwrap().is_file());
            }
            let lease = File::open(root.join(".lease")).unwrap();
            lease.try_lock_shared().unwrap();
            let stamp = fs::read_to_string(root.join(".owner")).unwrap();
            assert_eq!(stamp.lines().next(), Some("pcb-test-v1"));
            assert_eq!(stamp.lines().nth(3), root.to_str());
            let job = root.join(format!("job-{pid}-{id}"));
            fs::create_dir(&job).unwrap();
            return Self(job, Some(lease));
        }

        // Older standalone runners do not supply a scratch lease. Never reuse a PID's directory.
        let nonce = std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos();
        let job = std::env::temp_dir().join(format!("schtool-{pid}-{id}-{nonce}"));
        fs::create_dir(&job).unwrap();
        Self(job, None)
    }

    pub fn write(&self, name: &str, bytes: impl AsRef<[u8]>) {
        fs::write(self.0.join(name), bytes).unwrap();
    }

    pub fn command(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_schtool"));
        cmd.current_dir(&self.0);
        cmd
    }

    #[track_caller]
    pub fn run(&self, expected: i32, args: &[&str]) -> (String, String) {
        let result = self.command().args(args).output().unwrap();
        let out = String::from_utf8(result.stdout).unwrap();
        let err = String::from_utf8(result.stderr).unwrap();
        assert_eq!(
            result.status.code(),
            Some(expected),
            "{args:?}\n{out}\n{err}"
        );
        (out, err)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        if self.1.is_none()
            && let Err(error) = fs::remove_dir_all(&self.0)
        {
            eprintln!("Keeping {}: {error}", self.0.display());
        }
    }
}
