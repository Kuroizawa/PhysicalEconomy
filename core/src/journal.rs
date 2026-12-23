//! The transaction journal: one JSON line per change, the last line of an id wins.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::txn::Op;

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Line {
    Op(Box<Op>),
    Done(u64),
}

#[must_use]
pub fn encode_op(op: &Op) -> String {
    encode(&Line::Op(Box::new(op.clone())))
}

#[must_use]
pub fn encode_done(id: u64) -> String {
    encode(&Line::Done(id))
}

fn encode(line: &Line) -> String {
    // Only maps with string keys and bit-encoded floats are stored, so this cannot fail.
    let mut text = serde_json::to_string(line).unwrap_or_default();
    text.push('\n');
    text
}

#[derive(Debug, Default)]
pub struct Loaded {
    pub ops: BTreeMap<u64, Op>,
    /// Unreadable lines before the last one. A torn last line is expected after a crash and is
    /// safe to drop: the step it announced had not started.
    pub damaged: Vec<usize>,
    /// The file must be rewritten before anything is appended.
    pub rewrite: bool,
    pub last_id: u64,
}

#[must_use]
pub fn load(contents: &str) -> Loaded {
    let mut out = Loaded::default();
    let lines: Vec<&str> = contents.split('\n').collect();
    for (index, line) in lines.iter().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        match serde_json::from_str(line) {
            Ok(Line::Op(op)) => {
                out.last_id = out.last_id.max(op.id).max(op.item_id).max(op.escrow);
                out.ops.insert(op.id, *op);
            }
            Ok(Line::Done(id)) => {
                out.last_id = out.last_id.max(id);
                out.ops.remove(&id);
            }
            Err(_) => {
                out.rewrite = true;
                if index + 1 != lines.len() {
                    out.damaged.push(index + 1);
                }
            }
        }
    }
    out.rewrite |= !contents.is_empty() && !contents.ends_with('\n');
    out
}

#[must_use]
pub fn snapshot<'a>(ops: impl Iterator<Item = &'a Op>, last_id: u64) -> String {
    // Keeps the id counter moving forward even when no operation is left.
    let mut out = encode_done(last_id);
    out.extend(ops.map(encode_op));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nbt::{Nbt, Stack};
    use crate::txn::Planned;

    fn op(id: u64) -> Op {
        let mut stack = Stack::plain("paper", 3);
        stack.components.insert(
            "minecraft:custom_model_data".into(),
            Nbt::List(vec![
                Nbt::Float(f32::NAN),
                Nbt::Double(0.1),
                Nbt::Long(i64::MIN),
            ]),
        );
        Op::deposit(
            id,
            "p".into(),
            vec![Planned {
                slot: 1,
                stack,
                unit: 5,
                currency: "a".into(),
            }],
        )
        .expect("op")
    }

    #[test]
    fn survives_a_torn_last_line() {
        let whole = format!(
            "{}{}{}",
            encode_op(&op(1)),
            encode_op(&op(2)),
            encode_done(1)
        );
        let loaded = load(&whole);
        assert_eq!(loaded.ops.keys().copied().collect::<Vec<_>>(), [2]);
        assert!(!loaded.rewrite && loaded.damaged.is_empty());

        let next = encode_op(&op(3));
        for cut in 1..next.len() - 1 {
            if !next.is_char_boundary(cut) {
                continue;
            }
            let loaded = load(&format!("{whole}{}", &next[..cut]));
            assert_eq!(loaded.ops.len(), 1, "cut at {cut}");
            assert!(loaded.rewrite && loaded.damaged.is_empty());
        }
    }

    #[test]
    fn reports_damage_in_the_middle() {
        let loaded = load(&format!(
            "{}garbage\n{}",
            encode_op(&op(1)),
            encode_op(&op(2))
        ));
        assert_eq!(loaded.damaged, [2]);
        assert_eq!(loaded.ops.len(), 2);
    }

    #[test]
    fn a_snapshot_keeps_operations_and_the_id_counter() {
        let ops = [op(4), op(9)];
        let loaded = load(&snapshot(ops.iter(), 20));
        assert_eq!(loaded.ops.len(), 2);
        assert_eq!(loaded.last_id, 20);
        assert!(!loaded.rewrite);
    }
}
