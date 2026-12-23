//! `journal.jsonl` in the plugin's data folder.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use physical_economy_core::journal;
use physical_economy_core::txn::{Journal, Op};

const REWRITE_AFTER_LINES: u32 = 1000;

pub struct Store {
    path: PathBuf,
    inner: Mutex<Inner>,
}

struct Inner {
    ops: BTreeMap<u64, Op>,
    last_id: u64,
    lines: u32,
    /// The file may lack changes or end in half a line, so appending is not safe.
    rewrite: bool,
}

impl Store {
    pub fn open(path: PathBuf, now_millis: u64) -> Result<Self, String> {
        let contents = match fs::read_to_string(&path) {
            Ok(contents) => contents,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(format!("cannot read {}: {error}", path.display())),
        };
        let loaded = journal::load(&contents);
        if !loaded.damaged.is_empty() {
            let copy = path.with_extension(format!("damaged-{now_millis}.jsonl"));
            tracing::error!(
                "the transaction journal has unreadable lines {:?}. Operations on them may be \
                 lost. The original is kept as {}",
                loaded.damaged,
                copy.display()
            );
            fs::write(&copy, &contents).map_err(|e| format!("cannot keep a copy: {e}"))?;
        }
        Ok(Self {
            path,
            inner: Mutex::new(Inner {
                ops: loaded.ops,
                last_id: loaded.last_id,
                lines: 0,
                rewrite: loaded.rewrite || !contents.is_empty(),
            }),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn last_id(&self) -> u64 {
        self.lock().last_id
    }

    pub fn ops(&self) -> Vec<Op> {
        self.lock().ops.values().cloned().collect()
    }

    pub fn of_player(&self, player: &str) -> Vec<Op> {
        self.lock()
            .ops
            .values()
            .filter(|op| op.player == player)
            .cloned()
            .collect()
    }

    fn write(&self, line: &str, change: impl FnOnce(&mut Inner)) -> Result<(), String> {
        let mut inner = self.lock();
        // Memory always has the newest state, also when the disk refuses it.
        change(&mut inner);
        let result = if inner.rewrite || inner.lines >= REWRITE_AFTER_LINES {
            replace(
                &self.path,
                &journal::snapshot(inner.ops.values(), inner.last_id),
            )
        } else {
            append(&self.path, line)
        };
        match result {
            Ok(()) => {
                inner.lines = if inner.rewrite || inner.lines >= REWRITE_AFTER_LINES {
                    0
                } else {
                    inner.lines + 1
                };
                inner.rewrite = false;
                Ok(())
            }
            Err(error) => {
                inner.rewrite = true;
                Err(format!("cannot write the transaction journal: {error}"))
            }
        }
    }
}

fn append(path: &Path, line: &str) -> std::io::Result<()> {
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    file.write_all(line.as_bytes())?;
    file.sync_data()
}

fn replace(path: &Path, contents: &str) -> std::io::Result<()> {
    let temporary = path.with_extension("jsonl.tmp");
    let mut file = fs::File::create(&temporary)?;
    file.write_all(contents.as_bytes())?;
    file.sync_data()?;
    drop(file);
    fs::rename(&temporary, path)
}

impl Journal for Store {
    async fn put(&self, op: &Op) -> Result<(), String> {
        self.write(&journal::encode_op(op), |inner| {
            inner.last_id = inner.last_id.max(op.id).max(op.item_id).max(op.escrow);
            inner.ops.insert(op.id, op.clone());
        })
    }

    async fn remove(&self, id: u64) -> Result<(), String> {
        self.write(&journal::encode_done(id), |inner| {
            inner.ops.remove(&id);
        })
    }
}
