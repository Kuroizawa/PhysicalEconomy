//! The transaction state machine.
//!
//! Three things have to agree: the player's inventory (saved by Pumpkin now and then), PVault's
//! ledger (durable at once) and our journal (durable at once). Two tricks make every step safe to
//! repeat after a crash:
//!
//! * **Escrow.** Money never moves with a bare deposit or withdraw. Each operation has its own
//!   PVault account, `PhysicalEconomy:tx-<id>`, and PVault's atomic transfer moves the amount
//!   between it and the player. Its balance tells whether the transfer happened, which PVault
//!   cannot answer otherwise because it has no idempotency keys.
//! * **Marker.** Two numbers in the player's own data, saved in the same file as the inventory,
//!   say which operation last started and last finished changing the items. After a crash they tell
//!   whether the saved inventory includes an operation or was rolled back.
//!
//! Every state is written to the journal *before* its action runs. An action that finds itself
//! already done moves on, so replaying any state is harmless.

use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use crate::nbt::Stack;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BankError {
    /// No usable answer. The request may or may not have been carried out.
    Unavailable(String),
    /// The player cannot cover the amount. Carries the balance.
    Insufficient(i64),
    /// The player's balance would pass the maximum.
    Overflow,
}

/// PVault, as far as transactions need it.
#[allow(async_fn_in_trait)]
pub trait Bank {
    async fn balance(&self, player: &str) -> Result<i64, BankError>;
    /// `None` when the account does not exist.
    async fn escrow(&self, id: u64) -> Result<Option<i64>, BankError>;
    /// Succeeds when it already exists.
    async fn open_escrow(&self, id: u64, amount: i64) -> Result<(), BankError>;
    /// Succeeds when it is already gone.
    async fn close_escrow(&self, id: u64) -> Result<(), BankError>;
    async fn pay_player(&self, id: u64, player: &str, amount: i64) -> Result<(), BankError>;
    async fn charge_player(&self, player: &str, id: u64, amount: i64) -> Result<(), BankError>;
}

/// Durable storage of operations. `Err` means the write may be missing after a crash.
#[allow(async_fn_in_trait)]
pub trait Journal {
    async fn put(&self, op: &Op) -> Result<(), String>;
    async fn remove(&self, id: u64) -> Result<(), String>;
}

/// Which operation last touched the inventory. Stored with the player.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Marker {
    pub begun: u64,
    pub ended: u64,
    /// Worth of the items the last withdrawal could not hand over.
    pub leftover: i64,
}

/// One online player's inventory. Locked against the player's own actions by the caller.
#[allow(async_fn_in_trait)]
pub trait Items {
    /// False once the player started to leave: the inventory may already have been saved.
    async fn available(&self) -> bool;
    async fn marker(&self) -> Marker;
    async fn set_marker(&self, marker: Marker);
    async fn slots(&self) -> Vec<Option<Stack>>;
    async fn take(&self, slot: u32) -> Option<Stack>;
    /// Puts a stack back into an empty slot, or anywhere else if it is not empty any more.
    async fn put_back(&self, slot: u32, stack: Stack);
    /// Adds a stack and returns how many did not fit.
    async fn give(&self, stack: Stack) -> u32;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Deposit,
    Withdraw,
    /// Money returned for a withdrawal whose items were lost in a crash.
    Refund,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum State {
    /// Deposit: about to take the items. Withdrawal: about to charge the player.
    Prepared,
    /// Items are ours, the player is being credited.
    Crediting,
    /// Player credited, escrow about to be closed.
    Credited,
    /// Player charged, items not handed over yet.
    Charged,
    /// About to hand over items.
    Giving,
    /// Paying back whatever could not be handed over.
    Refunding,
    /// Closing the escrow, which removes the withdrawn money from the bank.
    Closing,
    /// Finished. Kept until the player's saved data is known to include the items.
    Settling,
    /// Taking deposited items again after a crash brought them back.
    Retaking,
    /// Needs an admin. Nothing is done automatically any more.
    Review,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Planned {
    pub slot: u32,
    pub stack: Stack,
    /// Worth of a single item.
    pub unit: i64,
    pub currency: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Give {
    pub currency: String,
    /// A single item.
    pub template: Stack,
    pub count: u32,
    pub unit: i64,
    pub stack_size: u32,
    /// How many similar items the player had before.
    #[serde(default)]
    pub before: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Op {
    pub id: u64,
    pub player: String,
    pub kind: Kind,
    pub state: State,
    pub amount: i64,
    /// Number of the escrow account.
    pub escrow: u64,
    /// Number this operation writes into the player's marker.
    pub item_id: u64,
    #[serde(default)]
    pub planned: Vec<Planned>,
    #[serde(default)]
    pub gives: Vec<Give>,
    #[serde(default)]
    pub refund: i64,
    /// The player left normally after this finished, so their data was saved.
    #[serde(default)]
    pub left: bool,
    /// Worth of deposited items that were neither in the inventory nor taken.
    #[serde(default)]
    pub missing: i64,
    #[serde(default)]
    pub note: String,
}

impl Op {
    /// `None` when there is nothing to deposit or the sum overflows.
    #[must_use]
    pub fn deposit(id: u64, player: String, planned: Vec<Planned>) -> Option<Self> {
        let amount = sum(planned.iter().map(|p| (p.unit, p.stack.count)))?;
        Some(Self::new(
            id,
            player,
            Kind::Deposit,
            amount,
            planned,
            Vec::new(),
        ))
    }

    /// `None` when there is nothing to withdraw or the sum overflows.
    #[must_use]
    pub fn withdraw(id: u64, player: String, gives: Vec<Give>) -> Option<Self> {
        let amount = sum(gives.iter().map(|g| (g.unit, g.count)))?;
        Some(Self::new(
            id,
            player,
            Kind::Withdraw,
            amount,
            Vec::new(),
            gives,
        ))
    }

    const fn new(
        id: u64,
        player: String,
        kind: Kind,
        amount: i64,
        planned: Vec<Planned>,
        gives: Vec<Give>,
    ) -> Self {
        Self {
            id,
            player,
            kind,
            state: State::Prepared,
            amount,
            escrow: id,
            item_id: id,
            planned,
            gives,
            refund: 0,
            left: false,
            missing: 0,
            note: String::new(),
        }
    }

    /// Whether the money side is finished, so the player may start something new.
    #[must_use]
    pub const fn is_settled(&self) -> bool {
        matches!(self.state, State::Settling | State::Review)
    }

    /// Whether this can only continue once the player is online.
    #[must_use]
    pub const fn needs_player(&self) -> bool {
        matches!(
            (self.kind, self.state),
            (Kind::Deposit, State::Prepared) | (_, State::Giving | State::Retaking)
        )
    }
}

fn sum(parts: impl Iterator<Item = (i64, u32)>) -> Option<i64> {
    let mut total = 0i64;
    for (unit, count) in parts {
        total = total.checked_add(unit.checked_mul(i64::from(count))?)?;
    }
    (total > 0).then_some(total)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Finished. `refunded` is what did not fit and went back to the account.
    Done { refunded: i64 },
    /// Nothing changed hands.
    Cancelled(Cancel),
    /// Safely recorded, will continue by itself.
    Pending(String),
    /// Safely recorded, continues when the player is back.
    AwaitingPlayer,
    /// Stopped for an admin.
    Review(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cancel {
    /// The inventory no longer held the planned items.
    InventoryChanged,
    Insufficient(i64),
    Overflow,
    PlayerLeft,
    /// An interrupted operation that had not moved anything.
    NothingDone,
    /// The bank or the journal could not be used before anything moved.
    Unavailable(String),
}

/// Strictly increasing ids. Based on time, so they keep increasing even if the journal is deleted,
/// which matters because markers in player data outlive it.
#[derive(Debug, Default)]
pub struct Ids(AtomicU64);

impl Ids {
    #[must_use]
    pub const fn new(last: u64) -> Self {
        Self(AtomicU64::new(last))
    }

    pub fn next(&self, now_millis: u64, at_least: u64) -> u64 {
        let floor = now_millis.saturating_mul(1000).max(at_least);
        let previous = self
            .0
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |last| {
                Some(last.max(floor) + 1)
            })
            .unwrap_or_else(|last| last);
        previous.max(floor) + 1
    }

    #[must_use]
    pub fn last(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

enum Step {
    Next(State),
    Stop(Outcome),
}

/// Runs operations. `fresh` operations were just created; others are being resumed, and then
/// anything not yet started is undone rather than carried out behind the player's back.
pub struct Engine<'a, B, J> {
    pub bank: &'a B,
    pub journal: &'a J,
}

impl<B: Bank, J: Journal> Engine<'_, B, J> {
    /// Runs `op` until it finishes or has to wait. Leaves the reached state in `op`.
    pub async fn run<I: Items>(&self, op: &mut Op, items: Option<&I>, fresh: bool) -> Outcome {
        loop {
            // Write-ahead: nothing below runs unless its state is on disk.
            if let Err(error) = self.journal.put(op).await {
                if fresh && op.state == State::Prepared {
                    // The line may still have reached the disk. Resuming it finds nothing done.
                    let _ = self.journal.remove(op.id).await;
                    return Outcome::Cancelled(Cancel::Unavailable(error));
                }
                return Outcome::Pending(error);
            }
            let step = match op.state {
                State::Prepared if op.kind == Kind::Deposit => self.take(op, items, fresh).await,
                State::Prepared => self.charge(op, fresh).await,
                State::Crediting => self.credit(op).await,
                State::Credited => self.close(op, 0).await,
                State::Charged => Self::prepare_give(op, items).await,
                State::Giving => self.give(op, items, fresh).await,
                State::Refunding => self.refund(op).await,
                State::Closing => self.close(op, op.amount - op.refund).await,
                State::Retaking => self.retake(op, items).await,
                State::Settling => Step::Stop(Outcome::Done {
                    refunded: op.refund,
                }),
                State::Review => Step::Stop(Outcome::Review(op.note.clone())),
            };
            match step {
                Step::Next(state) => op.state = state,
                Step::Stop(outcome) => return outcome,
            }
        }
    }

    async fn drop_op(&self, op: &Op, outcome: Outcome) -> Step {
        // If this write is lost, the operation is resumed later and cancels itself again.
        let _ = self.journal.remove(op.id).await;
        Step::Stop(outcome)
    }

    async fn take<I: Items>(&self, op: &mut Op, items: Option<&I>, fresh: bool) -> Step {
        let Some(items) = items else {
            return Step::Stop(Outcome::AwaitingPlayer);
        };
        let marker = items.marker().await;
        if marker.ended == op.item_id {
            return Step::Next(State::Crediting);
        }
        if marker.ended > op.item_id {
            return review(op, "a later operation finished before this deposit");
        }
        if marker.begun == op.item_id {
            // Saved halfway through taking. Whatever still sits in its slot was not taken.
            let slots = items.slots().await;
            op.planned
                .retain(|p| slots.get(p.slot as usize).and_then(Option::as_ref) != Some(&p.stack));
            let Some(amount) = sum(op.planned.iter().map(|p| (p.unit, p.stack.count))) else {
                return self
                    .drop_op(op, Outcome::Cancelled(Cancel::NothingDone))
                    .await;
            };
            op.amount = amount;
            // The reduced plan must be on disk before the marker says it is complete.
            if let Err(error) = self.journal.put(op).await {
                return Step::Stop(Outcome::Pending(error));
            }
            items.set_marker(done(op, 0)).await;
            return Step::Next(State::Crediting);
        }
        if !fresh {
            return self
                .drop_op(op, Outcome::Cancelled(Cancel::NothingDone))
                .await;
        }
        if !items.available().await {
            return self
                .drop_op(op, Outcome::Cancelled(Cancel::PlayerLeft))
                .await;
        }

        items
            .set_marker(Marker {
                begun: op.item_id,
                ..marker
            })
            .await;
        for (index, planned) in op.planned.iter().enumerate() {
            let taken = items.take(planned.slot).await;
            if taken.as_ref() == Some(&planned.stack) {
                continue;
            }
            // What was removed is what counts, never what was seen earlier.
            if let Some(stack) = taken {
                items.put_back(planned.slot, stack).await;
            }
            for earlier in &op.planned[..index] {
                items.put_back(earlier.slot, earlier.stack.clone()).await;
            }
            items.set_marker(marker).await;
            return self
                .drop_op(op, Outcome::Cancelled(Cancel::InventoryChanged))
                .await;
        }
        items.set_marker(done(op, 0)).await;
        if items.available().await {
            Step::Next(State::Crediting)
        } else {
            // The save may or may not include the removal. The marker decides on the next join.
            Step::Stop(Outcome::AwaitingPlayer)
        }
    }

    async fn credit(&self, op: &mut Op) -> Step {
        let held = match self.bank.escrow(op.escrow).await {
            Ok(held) => held,
            Err(error) => return pending(&error),
        };
        match held {
            Some(0) => return Step::Next(State::Credited),
            Some(held) if held == op.amount => {}
            Some(held) => return review(op, &format!("escrow holds {held}")),
            None => {
                if let Err(error) = self.bank.open_escrow(op.escrow, op.amount).await {
                    return pending(&error);
                }
            }
        }
        match self.bank.pay_player(op.escrow, &op.player, op.amount).await {
            Ok(()) => Step::Next(State::Credited),
            Err(error) => pending(&error),
        }
    }

    async fn close(&self, op: &mut Op, expected: i64) -> Step {
        match self.bank.escrow(op.escrow).await {
            Ok(None) => {}
            Ok(Some(held)) if held == expected => {
                if let Err(error) = self.bank.close_escrow(op.escrow).await {
                    return pending(&error);
                }
            }
            Ok(Some(held)) => return review(op, &format!("escrow holds {held}")),
            Err(error) => return pending(&error),
        }
        let refunded = if op.kind == Kind::Withdraw {
            op.refund
        } else {
            0
        };
        if op.kind == Kind::Refund || refunded == op.amount {
            return self.drop_op(op, Outcome::Done { refunded }).await;
        }
        Step::Next(State::Settling)
    }

    async fn charge(&self, op: &mut Op, fresh: bool) -> Step {
        if fresh {
            if let Err(error) = self.bank.open_escrow(op.escrow, 0).await {
                return pending(&error);
            }
            let refused = match self
                .bank
                .charge_player(&op.player, op.escrow, op.amount)
                .await
            {
                Ok(()) => return Step::Next(State::Charged),
                Err(BankError::Insufficient(balance)) => Cancel::Insufficient(balance),
                Err(BankError::Overflow) => Cancel::Overflow,
                Err(error) => return pending(&error),
            };
            // If closing fails, the resumed operation finds the empty escrow and closes it.
            if self.bank.close_escrow(op.escrow).await.is_err() {
                return Step::Stop(Outcome::Cancelled(refused));
            }
            return self.drop_op(op, Outcome::Cancelled(refused)).await;
        }
        match self.bank.escrow(op.escrow).await {
            Ok(Some(held)) if held == op.amount => {
                op.refund = op.amount;
                Step::Next(State::Refunding)
            }
            Ok(Some(0)) => {
                if let Err(error) = self.bank.close_escrow(op.escrow).await {
                    return pending(&error);
                }
                self.drop_op(op, Outcome::Cancelled(Cancel::NothingDone))
                    .await
            }
            Ok(None) => {
                self.drop_op(op, Outcome::Cancelled(Cancel::NothingDone))
                    .await
            }
            Ok(Some(held)) => review(op, &format!("escrow holds {held}")),
            Err(error) => pending(&error),
        }
    }

    async fn prepare_give<I: Items>(op: &mut Op, items: Option<&I>) -> Step {
        let Some(items) = items else {
            op.refund = op.amount;
            return Step::Next(State::Refunding);
        };
        if !items.available().await {
            op.refund = op.amount;
            return Step::Next(State::Refunding);
        }
        let slots = items.slots().await;
        for give in &mut op.gives {
            give.before = count(&slots, &give.template);
        }
        Step::Next(State::Giving)
    }

    async fn give<I: Items>(&self, op: &mut Op, items: Option<&I>, fresh: bool) -> Step {
        let Some(items) = items else {
            return Step::Stop(Outcome::AwaitingPlayer);
        };
        let marker = items.marker().await;
        if marker.ended == op.item_id {
            op.refund = marker.leftover;
            return Step::Next(State::Refunding);
        }
        if marker.ended > op.item_id {
            return review(op, "a later operation finished before this withdrawal");
        }
        if marker.begun == op.item_id {
            // Saved halfway through giving. The counts tell how much arrived.
            op.refund = op.amount - delivered(op, &items.slots().await);
            items.set_marker(done(op, op.refund)).await;
            return Step::Next(State::Refunding);
        }
        if !fresh || !items.available().await {
            op.refund = op.amount;
            return Step::Next(State::Refunding);
        }

        items
            .set_marker(Marker {
                begun: op.item_id,
                ..marker
            })
            .await;
        let mut leftover = 0;
        for give in &op.gives {
            let mut rest = give.count;
            while rest > 0 {
                let size = rest.min(give.stack_size.max(1));
                let refused = items.give(give.template.with_count(size)).await.min(size);
                rest -= size - refused;
                if refused > 0 {
                    break;
                }
            }
            leftover += i64::from(rest) * give.unit;
        }
        items.set_marker(done(op, leftover)).await;
        if items.available().await {
            op.refund = leftover;
            Step::Next(State::Refunding)
        } else {
            Step::Stop(Outcome::AwaitingPlayer)
        }
    }

    async fn refund(&self, op: &mut Op) -> Step {
        if op.refund == 0 {
            return Step::Next(State::Closing);
        }
        match self.bank.escrow(op.escrow).await {
            Ok(Some(held)) if held == op.amount => {
                match self.bank.pay_player(op.escrow, &op.player, op.refund).await {
                    Ok(()) => Step::Next(State::Closing),
                    Err(error) => pending(&error),
                }
            }
            Ok(Some(held)) if held == op.amount - op.refund => Step::Next(State::Closing),
            Ok(held) => review(op, &format!("escrow holds {held:?}")),
            Err(error) => pending(&error),
        }
    }

    /// Takes deposited items again after the player's data was rolled back to before the deposit.
    /// `op.gives` lists what to take. Counting before and after makes this resumable.
    async fn retake<I: Items>(&self, op: &mut Op, items: Option<&I>) -> Step {
        let Some(items) = items else {
            return Step::Stop(Outcome::AwaitingPlayer);
        };
        let marker = items.marker().await;
        if marker.ended < op.item_id {
            if !items.available().await {
                return Step::Stop(Outcome::AwaitingPlayer);
            }
            if marker.begun != op.item_id {
                let slots = items.slots().await;
                for wanted in &mut op.gives {
                    wanted.before = count(&slots, &wanted.template);
                }
                if let Err(error) = self.journal.put(op).await {
                    return Step::Stop(Outcome::Pending(error));
                }
                items
                    .set_marker(Marker {
                        begun: op.item_id,
                        ..marker
                    })
                    .await;
            }
            for wanted in &op.gives {
                op.missing += i64::from(take_similar(items, wanted).await) * wanted.unit;
            }
            items.set_marker(done(op, op.missing)).await;
        } else if marker.ended == op.item_id {
            op.missing = marker.leftover;
        }
        if op.missing > 0 {
            return review(op, "deposited items were not in the restored inventory");
        }
        Step::Next(State::Settling)
    }

    /// Brings finished operations in line with the player data that was just loaded.
    ///
    /// Call on join, before the player can do anything, with their operations in id order and
    /// after unfinished ones were resumed. Returns a log line per repaired operation.
    pub async fn reconcile<I: Items>(
        &self,
        ops: &mut [Op],
        items: &I,
        mut next_id: impl FnMut(u64) -> u64,
    ) -> Vec<String> {
        let marker = items.marker().await;
        let mut log = Vec::new();
        let mut lost = Vec::new();
        let slots = items.slots().await;
        for (index, op) in ops.iter_mut().enumerate() {
            if op.state != State::Settling {
                continue;
            }
            if marker.ended >= op.item_id {
                let _ = self.journal.remove(op.id).await;
            } else if op.left {
                // They left normally, so their data should have been saved. Repairing would hand
                // out money whenever saving is broken or a backup is restored.
                op.note = "the player left normally, but their saved data is older".into();
                op.state = State::Review;
                let _ = self.journal.put(op).await;
                log.push(format!("operation {} needs review: {}", op.id, op.note));
            } else {
                lost.push(index);
            }
        }

        // Deposits first: what they cannot take back is set off against lost withdrawals, which
        // is where those items came from if both happened since the last save.
        let (deposits, withdrawals): (Vec<usize>, Vec<usize>) = lost
            .into_iter()
            .partition(|index| ops[*index].kind == Kind::Deposit);
        let mut missing = 0i64;
        for index in deposits {
            let op = &mut ops[index];
            if marker.begun == op.item_id {
                op.planned.retain(|p| {
                    slots.get(p.slot as usize).and_then(Option::as_ref) == Some(&p.stack)
                });
            }
            op.gives = wanted(&op.planned);
            op.item_id = next_id(items.marker().await.ended.max(op.item_id));
            op.state = State::Retaking;
            let outcome = self.run(op, Some(items), false).await;
            missing += op.missing;
            log.push(format!(
                "deposit {} was rolled back by a crash, took the items again: {outcome:?}",
                op.id
            ));
        }
        for index in withdrawals {
            let op = &mut ops[index];
            let mut owed = op.amount - op.refund;
            if marker.begun == op.item_id {
                owed -= delivered(op, &slots);
            }
            let offset = owed.min(missing).max(0);
            missing -= offset;
            owed -= offset;
            if owed <= 0 {
                let _ = self.journal.remove(op.id).await;
                op.state = State::Settling;
                log.push(format!(
                    "withdrawal {} was rolled back, set off against a deposit",
                    op.id
                ));
                continue;
            }
            op.kind = Kind::Refund;
            op.amount = owed;
            op.refund = 0;
            op.escrow = next_id(op.item_id);
            op.state = State::Crediting;
            let outcome = self.run(op, Some(items), false).await;
            log.push(format!(
                "withdrawal {} was rolled back by a crash, money returned: {outcome:?}",
                op.id
            ));
        }
        // Reviews fully explained by set-off withdrawals need nobody's attention.
        let mut open = missing;
        for op in ops.iter_mut().filter(|op| op.missing > 0) {
            let rest = op.missing.min(open);
            open -= rest;
            op.missing = rest;
            if rest == 0 {
                let _ = self.journal.remove(op.id).await;
            } else {
                let _ = self.journal.put(op).await;
            }
        }
        log
    }
}

const fn done(op: &Op, leftover: i64) -> Marker {
    Marker {
        begun: op.item_id,
        ended: op.item_id,
        leftover,
    }
}

fn count(slots: &[Option<Stack>], template: &Stack) -> u32 {
    slots
        .iter()
        .flatten()
        .filter(|stack| stack.similar(template))
        .map(|stack| stack.count)
        .sum()
}

/// Groups planned stacks by item.
fn wanted(planned: &[Planned]) -> Vec<Give> {
    let mut out: Vec<Give> = Vec::new();
    for planned in planned {
        if let Some(group) = out
            .iter_mut()
            .find(|group| group.template.similar(&planned.stack))
        {
            group.count += planned.stack.count;
        } else {
            out.push(Give {
                currency: planned.currency.clone(),
                template: planned.stack.with_count(1),
                count: planned.stack.count,
                unit: planned.unit,
                stack_size: planned.stack.count,
                before: 0,
            });
        }
    }
    out
}

/// Takes until `wanted.count` items are gone compared to `wanted.before`. Returns the shortfall.
async fn take_similar<I: Items>(items: &I, wanted: &Give) -> u32 {
    let slots = items.slots().await;
    let taken = wanted
        .before
        .saturating_sub(count(&slots, &wanted.template));
    if taken > wanted.count {
        items
            .put_back(0, wanted.template.with_count(taken - wanted.count))
            .await;
        return 0;
    }
    let mut rest = wanted.count - taken;
    for (slot, stack) in (0u32..).zip(&slots) {
        if rest == 0 {
            break;
        }
        if !stack
            .as_ref()
            .is_some_and(|stack| stack.similar(&wanted.template))
        {
            continue;
        }
        let Some(taken) = items.take(slot).await else {
            continue;
        };
        if !taken.similar(&wanted.template) {
            items.put_back(slot, taken).await;
        } else if taken.count > rest {
            items
                .put_back(slot, taken.with_count(taken.count - rest))
                .await;
            rest = 0;
        } else {
            rest -= taken.count;
        }
    }
    rest
}

fn delivered(op: &Op, slots: &[Option<Stack>]) -> i64 {
    let mut total = 0;
    for give in &op.gives {
        let arrived = count(slots, &give.template)
            .saturating_sub(give.before)
            .min(give.count);
        total += i64::from(arrived) * give.unit;
    }
    total
}

fn pending(error: &BankError) -> Step {
    Step::Stop(Outcome::Pending(match error {
        BankError::Unavailable(text) => text.clone(),
        BankError::Insufficient(balance) => format!("unexpected balance {balance}"),
        BankError::Overflow => "the balance would pass the maximum".into(),
    }))
}

fn review(op: &mut Op, note: &str) -> Step {
    note.clone_into(&mut op.note);
    Step::Next(State::Review)
}
