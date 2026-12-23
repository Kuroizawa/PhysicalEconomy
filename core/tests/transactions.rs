//! Runs the state machine against a simulated bank, inventory and journal, and stops it at every
//! single point: before and after each effect, with the player's data saved at any earlier point.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

use physical_economy_core::journal;
use physical_economy_core::nbt::Stack;
use physical_economy_core::txn::{
    Bank, BankError, Cancel, Engine, Give, Ids, Items, Journal, Marker, Op, Outcome, Planned, State,
};

const PLAYER: &str = "player";
const NOTE: i64 = 100;
const INGOT: i64 = 10;

#[derive(Clone, Default, Debug, PartialEq)]
struct Inventory {
    slots: Vec<Option<Stack>>,
    marker: Marker,
}

#[derive(Default)]
struct World {
    step: Cell<u32>,
    crash_at: Cell<u32>,
    save_at: Cell<u32>,
    /// The player starts leaving here; their data is saved at the same moment.
    leave_at: Cell<u32>,
    gone: Cell<bool>,
    bank_calls: Cell<u32>,
    /// (call number, whether the request is carried out anyway)
    bank_fault: Cell<Option<(u32, bool)>>,
    bank_down: Cell<bool>,
    writes: Cell<u32>,
    write_fault: Cell<Option<(u32, bool)>>,
    accounts: RefCell<BTreeMap<String, i64>>,
    live: RefCell<Inventory>,
    saved: RefCell<Inventory>,
    file: RefCell<String>,
    ids: Ids,
}

impl World {
    fn new(balance: i64, slots: Vec<Option<Stack>>) -> Self {
        let world = Self::default();
        world.accounts.borrow_mut().insert(PLAYER.into(), balance);
        let inventory = Inventory {
            slots,
            marker: Marker::default(),
        };
        *world.live.borrow_mut() = inventory.clone();
        *world.saved.borrow_mut() = inventory;
        world
    }

    async fn tick(&self) {
        let step = self.step.get() + 1;
        self.step.set(step);
        if step == self.save_at.get() {
            self.save();
        }
        if step == self.leave_at.get() {
            self.gone.set(true);
            self.save();
        }
        if step == self.crash_at.get() {
            std::future::pending::<()>().await;
        }
    }

    fn save(&self) {
        *self.saved.borrow_mut() = self.live.borrow().clone();
    }

    fn id(&self) -> u64 {
        self.ids.next(0, 0)
    }

    async fn bank<T>(
        &self,
        act: impl FnOnce(&mut BTreeMap<String, i64>) -> Result<T, BankError>,
    ) -> Result<T, BankError> {
        self.tick().await;
        self.bank_calls.set(self.bank_calls.get() + 1);
        let fault = self
            .bank_fault
            .get()
            .filter(|(n, _)| *n == self.bank_calls.get());
        let lost = Err(BankError::Unavailable("simulated".into()));
        if self.bank_down.get() || fault.is_some_and(|(_, carried_out)| !carried_out) {
            return lost;
        }
        let result = act(&mut self.accounts.borrow_mut());
        self.tick().await;
        if fault.is_some() { lost } else { result }
    }

    fn transfer(
        accounts: &mut BTreeMap<String, i64>,
        from: &str,
        to: &str,
        amount: i64,
    ) -> Result<(), BankError> {
        assert!(amount >= 0, "negative transfer");
        let have = *accounts
            .get(from)
            .ok_or(BankError::Unavailable("no account".into()))?;
        let into = *accounts
            .get(to)
            .ok_or(BankError::Unavailable("no account".into()))?;
        if have < amount {
            return Err(BankError::Insufficient(have));
        }
        let into = into.checked_add(amount).ok_or(BankError::Overflow)?;
        accounts.insert(from.into(), have - amount);
        accounts.insert(to.into(), into);
        Ok(())
    }

    async fn write(&self, line: String) -> Result<(), String> {
        self.tick().await;
        self.writes.set(self.writes.get() + 1);
        let fault = self
            .write_fault
            .get()
            .filter(|(n, _)| *n == self.writes.get());
        if fault.is_none_or(|(_, written)| written) {
            self.file.borrow_mut().push_str(&line);
        }
        self.tick().await;
        if fault.is_some() {
            Err("disk full".into())
        } else {
            Ok(())
        }
    }

    fn balance_now(&self) -> i64 {
        self.accounts.borrow()[PLAYER]
    }

    fn escrows(&self) -> Vec<(String, i64)> {
        self.accounts
            .borrow()
            .iter()
            .filter(|(name, _)| *name != PLAYER)
            .map(|(name, held)| (name.clone(), *held))
            .collect()
    }

    fn carried(&self) -> i64 {
        self.live
            .borrow()
            .slots
            .iter()
            .flatten()
            .map(|stack| i64::from(stack.count) * worth(stack))
            .sum()
    }

    fn wealth(&self) -> i64 {
        self.carried() + self.balance_now()
    }

    /// A new process: memory is gone, files are not.
    fn restart(&self) {
        *self.live.borrow_mut() = self.saved.borrow().clone();
        self.reset();
    }

    fn reset(&self) {
        self.step.set(0);
        for point in [&self.crash_at, &self.save_at, &self.leave_at] {
            point.set(0);
        }
        self.gone.set(false);
        self.bank_down.set(false);
        self.bank_fault.set(None);
        self.write_fault.set(None);
    }
}

impl Bank for World {
    async fn balance(&self, player: &str) -> Result<i64, BankError> {
        self.bank(|accounts| Ok(accounts[player])).await
    }
    async fn escrow(&self, id: u64) -> Result<Option<i64>, BankError> {
        self.bank(|accounts| Ok(accounts.get(&id.to_string()).copied()))
            .await
    }
    async fn open_escrow(&self, id: u64, amount: i64) -> Result<(), BankError> {
        self.bank(|accounts| {
            accounts.entry(id.to_string()).or_insert(amount);
            Ok(())
        })
        .await
    }
    async fn close_escrow(&self, id: u64) -> Result<(), BankError> {
        self.bank(|accounts| {
            accounts.remove(&id.to_string());
            Ok(())
        })
        .await
    }
    async fn pay_player(&self, id: u64, player: &str, amount: i64) -> Result<(), BankError> {
        self.bank(|a| Self::transfer(a, &id.to_string(), player, amount))
            .await
    }
    async fn charge_player(&self, player: &str, id: u64, amount: i64) -> Result<(), BankError> {
        self.bank(|a| Self::transfer(a, player, &id.to_string(), amount))
            .await
    }
}

impl Journal for World {
    async fn put(&self, op: &Op) -> Result<(), String> {
        self.write(journal::encode_op(op)).await
    }
    async fn remove(&self, id: u64) -> Result<(), String> {
        self.write(journal::encode_done(id)).await
    }
}

impl Items for World {
    async fn available(&self) -> bool {
        !self.gone.get()
    }
    async fn marker(&self) -> Marker {
        self.live.borrow().marker
    }
    async fn set_marker(&self, marker: Marker) {
        self.tick().await;
        self.live.borrow_mut().marker = marker;
        self.tick().await;
    }
    async fn slots(&self) -> Vec<Option<Stack>> {
        self.live.borrow().slots.clone()
    }
    async fn take(&self, slot: u32) -> Option<Stack> {
        self.tick().await;
        let taken = self.live.borrow_mut().slots[slot as usize].take();
        self.tick().await;
        taken
    }
    async fn put_back(&self, slot: u32, stack: Stack) {
        self.tick().await;
        let free = self.live.borrow().slots[slot as usize].is_none();
        if free {
            self.live.borrow_mut().slots[slot as usize] = Some(stack);
        } else {
            assert_eq!(self.give(stack).await, 0, "test inventories have room");
        }
        self.tick().await;
    }
    async fn give(&self, stack: Stack) -> u32 {
        self.tick().await;
        let mut rest = stack.count;
        for merge in [true, false] {
            for slot in &mut self.live.borrow_mut().slots {
                let have = match slot {
                    Some(existing) if merge && existing.similar(&stack) => existing.count,
                    None if !merge => 0,
                    _ => continue,
                };
                let add = rest.min(64 - have);
                if add > 0 {
                    *slot = Some(stack.with_count(have + add));
                    rest -= add;
                }
            }
        }
        self.tick().await;
        rest
    }
}

fn worth(stack: &Stack) -> i64 {
    match stack.id.as_str() {
        "minecraft:paper" => NOTE,
        "minecraft:gold_ingot" => INGOT,
        _ => 0,
    }
}

fn stack(id: &str, count: u32) -> Option<Stack> {
    Some(Stack::plain(id, count))
}

/// Polls once: the simulation only ever waits where it was told to crash.
fn poll<T>(future: impl Future<Output = T>) -> Option<T> {
    match pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(value) => Some(value),
        Poll::Pending => None,
    }
}

fn plan(world: &World) -> Op {
    let planned = (0u32..)
        .zip(&world.live.borrow().slots)
        .filter_map(|(slot, stack)| {
            let stack = stack.clone()?;
            let unit = worth(&stack);
            (unit > 0).then(|| Planned {
                slot,
                unit,
                currency: stack.id.clone(),
                stack,
            })
        })
        .collect();
    Op::deposit(world.id(), PLAYER.into(), planned).expect("something to deposit")
}

fn order(world: &World, wants: &[(&str, u32)]) -> Op {
    let gives = wants
        .iter()
        .map(|(id, count)| {
            let template = Stack::plain(id, 1);
            Give {
                currency: (*id).into(),
                unit: worth(&template),
                template,
                count: *count,
                stack_size: 64,
                before: 0,
            }
        })
        .collect();
    Op::withdraw(world.id(), PLAYER.into(), gives).expect("something to withdraw")
}

const fn engine(world: &World) -> Engine<'_, World, World> {
    Engine {
        bank: world,
        journal: world,
    }
}

/// What the plugin does at start-up and when the player joins.
async fn recover(world: &World) -> Vec<Op> {
    let mut ops: Vec<Op> = journal::load(&world.file.borrow())
        .ops
        .into_values()
        .collect();
    for op in &mut ops {
        if !op.is_settled() && !op.needs_player() {
            engine(world).run(op, None::<&World>, false).await;
        }
    }
    for op in &mut ops {
        if !op.is_settled() {
            engine(world).run(op, Some(world), false).await;
        }
    }
    let mut ops: Vec<Op> = journal::load(&world.file.borrow())
        .ops
        .into_values()
        .collect();
    engine(world)
        .reconcile(&mut ops, world, |min| world.ids.next(0, min))
        .await;
    journal::load(&world.file.borrow())
        .ops
        .into_values()
        .collect()
}

fn assert_whole(world: &World, expected: i64, left: &[Op], context: &str) {
    assert_eq!(
        world.wealth(),
        expected,
        "money changed: {context}, left {left:?}"
    );
    assert_eq!(world.escrows(), [], "open escrow: {context}, left {left:?}");
    assert!(
        left.iter().all(|op| op.state == State::Settling),
        "unfinished: {context}, left {left:?}"
    );
}

type Scenario = (&'static str, fn() -> World, fn(&World) -> Vec<Op>);

fn scenarios() -> Vec<Scenario> {
    vec![
        (
            "deposit",
            || {
                World::new(
                    500,
                    vec![
                        stack("paper", 3),
                        stack("dirt", 5),
                        stack("gold_ingot", 64),
                        None,
                    ],
                )
            },
            |world| vec![plan(world)],
        ),
        (
            "withdraw",
            || World::new(5000, vec![stack("paper", 60), None, None, stack("dirt", 1)]),
            |world| vec![order(world, &[("paper", 10), ("gold_ingot", 7)])],
        ),
        (
            "withdraw into a full inventory",
            || World::new(5000, vec![stack("paper", 60), stack("dirt", 1)]),
            |world| vec![order(world, &[("paper", 10), ("gold_ingot", 7)])],
        ),
    ]
}

async fn run_all(world: &World, ops: &mut [Op]) {
    for op in ops {
        engine(world).run(op, Some(world), true).await;
    }
}

#[test]
fn undisturbed_operations_finish() {
    for (name, setup, make) in scenarios() {
        let world = setup();
        let before = world.wealth();
        let mut ops = make(&world);
        poll(run_all(&world, &mut ops)).expect("no crash");
        assert_whole(&world, before, &ops, name);
    }
}

#[test]
fn a_crash_at_any_point_neither_creates_nor_destroys_money() {
    let mut cases = 0u32;
    for (name, setup, make) in scenarios() {
        for crash in 1.. {
            let mut finished = false;
            for save in 0..=crash {
                let world = setup();
                let before = world.wealth();
                let mut ops = make(&world);
                world.crash_at.set(crash);
                world.save_at.set(save);
                finished = poll(run_all(&world, &mut ops)).is_some();
                world.restart();
                let left = poll(recover(&world)).expect("no crash");
                assert_whole(
                    &world,
                    before,
                    &left,
                    &format!("{name}, crash {crash}, save {save}"),
                );
                cases += 1;
            }
            if finished {
                break;
            }
        }
    }
    assert!(cases > 1000, "{cases}");
}

#[test]
fn a_second_crash_during_recovery_is_harmless_too() {
    for (name, setup, make) in scenarios() {
        for crash in 1.. {
            let mut finished = false;
            for save in (0..=crash).step_by(3) {
                for again in 1.. {
                    let mut recovered = false;
                    for save_again in [0, again / 2, again] {
                        let world = setup();
                        let before = world.wealth();
                        let mut ops = make(&world);
                        world.crash_at.set(crash);
                        world.save_at.set(save);
                        finished = poll(run_all(&world, &mut ops)).is_some();
                        world.restart();
                        world.crash_at.set(again);
                        world.save_at.set(save_again);
                        recovered = poll(recover(&world)).is_some();
                        world.restart();
                        let left = poll(recover(&world)).expect("no crash");
                        let context =
                            format!("{name}, crash {crash}/{save}, again {again}/{save_again}");
                        assert_whole(&world, before, &left, &context);
                    }
                    if recovered {
                        break;
                    }
                }
            }
            if finished {
                break;
            }
        }
    }
}

#[test]
fn a_plugin_crash_with_a_running_server_is_recovered() {
    for (name, setup, make) in scenarios() {
        for crash in 1.. {
            let world = setup();
            let before = world.wealth();
            let mut ops = make(&world);
            world.crash_at.set(crash);
            let finished = poll(run_all(&world, &mut ops)).is_some();
            // The inventory lives in the server, so it is still current.
            world.reset();
            let left = poll(recover(&world)).expect("no crash");
            assert_whole(&world, before, &left, &format!("{name}, crash {crash}"));
            if finished {
                break;
            }
        }
    }
}

#[test]
fn leaving_at_any_point_is_settled_on_the_next_join() {
    for (name, setup, make) in scenarios() {
        for leave in 1..80 {
            let world = setup();
            let before = world.wealth();
            let mut ops = make(&world);
            world.leave_at.set(leave);
            poll(run_all(&world, &mut ops)).expect("no crash");
            world.restart();
            let left = poll(recover(&world)).expect("no crash");
            assert_whole(&world, before, &left, &format!("{name}, left at {leave}"));
        }
    }
}

#[test]
fn a_lost_bank_answer_at_any_call_is_resolved() {
    for (name, setup, make) in scenarios() {
        for call in 1..12 {
            for carried_out in [false, true] {
                let world = setup();
                let before = world.wealth();
                let mut ops = make(&world);
                world.bank_fault.set(Some((call, carried_out)));
                poll(run_all(&world, &mut ops)).expect("no crash");
                world.reset();
                // The periodic retry, in the same process.
                for op in &mut ops {
                    poll(engine(&world).run(op, Some(&world), false)).expect("no crash");
                }
                let left = poll(recover(&world)).expect("no crash");
                let context = format!("{name}, call {call}, carried out {carried_out}");
                assert_whole(&world, before, &left, &context);
            }
        }
    }
}

#[test]
fn a_failed_journal_write_at_any_point_is_resolved() {
    for (name, setup, make) in scenarios() {
        for number in 1..10 {
            for written in [false, true] {
                for restart in [false, true] {
                    let world = setup();
                    let before = world.wealth();
                    let mut ops = make(&world);
                    world.write_fault.set(Some((number, written)));
                    poll(run_all(&world, &mut ops)).expect("no crash");
                    if restart {
                        // Saved with the inventory as it is, then a new process.
                        world.save();
                        world.restart();
                    } else {
                        world.reset();
                    }
                    let left = poll(recover(&world)).expect("no crash");
                    let context =
                        format!("{name}, write {number}, written {written}, restart {restart}");
                    assert_whole(&world, before, &left, &context);
                }
            }
        }
    }
}

#[test]
fn a_bank_that_stays_down_keeps_the_operation() {
    let world = World::new(0, vec![stack("paper", 3), None]);
    let mut op = plan(&world);
    world.bank_down.set(true);
    for _ in 0..3 {
        let outcome = poll(engine(&world).run(&mut op, Some(&world), true)).expect("no crash");
        assert!(matches!(outcome, Outcome::Pending(_)));
        assert_eq!(op.state, State::Crediting);
    }
    world.reset();
    let outcome = poll(engine(&world).run(&mut op, None::<&World>, false)).expect("no crash");
    assert_eq!(outcome, Outcome::Done { refunded: 0 });
    assert_eq!((world.balance_now(), world.carried()), (300, 0));
}

#[test]
fn withdrawing_then_depositing_the_same_notes_before_a_rollback_cancels_out() {
    for save_between in [false, true] {
        let world = World::new(1000, vec![None, None]);
        let mut first = order(&world, &[("paper", 10)]);
        poll(engine(&world).run(&mut first, Some(&world), true)).expect("no crash");
        if save_between {
            world.save();
        }
        let mut second = plan(&world);
        poll(engine(&world).run(&mut second, Some(&world), true)).expect("no crash");
        assert_eq!((world.balance_now(), world.carried()), (1000, 0));
        world.restart();
        let left = poll(recover(&world)).expect("no crash");
        assert_whole(&world, 1000, &left, "set off");
    }
}

#[test]
fn missing_items_after_a_rollback_are_left_to_an_admin() {
    // The notes were picked up after the last save, so the restored inventory never had them.
    let world = World::new(0, vec![None, None]);
    world.live.borrow_mut().slots[0] = stack("paper", 2);
    let mut op = plan(&world);
    poll(engine(&world).run(&mut op, Some(&world), true)).expect("no crash");
    world.restart();
    let left = poll(recover(&world)).expect("no crash");
    assert_eq!((left[0].state, left[0].missing), (State::Review, 200));
}

#[test]
fn an_older_save_after_a_normal_leave_is_not_repaired_automatically() {
    let world = World::new(1000, vec![None]);
    let mut op = order(&world, &[("paper", 5)]);
    poll(engine(&world).run(&mut op, Some(&world), true)).expect("no crash");
    op.left = true;
    poll(Journal::put(&world, &op))
        .expect("no crash")
        .expect("written");
    world.restart();
    let left = poll(recover(&world)).expect("no crash");
    assert_eq!(left[0].state, State::Review);
    assert_eq!(world.balance_now(), 500);
}

#[test]
fn a_changed_stack_cancels_the_whole_deposit() {
    let world = World::new(0, vec![stack("paper", 3), stack("gold_ingot", 5)]);
    let mut op = plan(&world);
    world.live.borrow_mut().slots[1] = stack("gold_ingot", 4);
    let before = world.live.borrow().clone();
    let outcome = poll(engine(&world).run(&mut op, Some(&world), true)).expect("no crash");
    assert_eq!(outcome, Outcome::Cancelled(Cancel::InventoryChanged));
    assert_eq!(*world.live.borrow(), before);
    assert!(journal::load(&world.file.borrow()).ops.is_empty());
}

#[test]
fn too_little_money_changes_nothing() {
    let world = World::new(99, vec![None]);
    let mut op = order(&world, &[("paper", 1)]);
    let outcome = poll(engine(&world).run(&mut op, Some(&world), true)).expect("no crash");
    assert_eq!(outcome, Outcome::Cancelled(Cancel::Insufficient(99)));
    assert_eq!((world.balance_now(), world.carried()), (99, 0));
    assert_eq!(world.escrows(), []);
}

#[test]
fn an_overflowing_balance_keeps_the_money_in_escrow() {
    let world = World::new(i64::MAX - 100, vec![stack("paper", 2)]);
    let mut op = plan(&world);
    let outcome = poll(engine(&world).run(&mut op, Some(&world), true)).expect("no crash");
    assert!(matches!(outcome, Outcome::Pending(_)));
    assert_eq!(
        world.escrows().iter().map(|(_, held)| held).sum::<i64>(),
        200
    );
    world.accounts.borrow_mut().insert(PLAYER.into(), 0);
    poll(engine(&world).run(&mut op, None::<&World>, false)).expect("no crash");
    assert_eq!(world.balance_now(), 200);
}

#[test]
fn sums_that_overflow_are_refused() {
    let gives = |unit| {
        vec![Give {
            currency: "a".into(),
            template: Stack::plain("paper", 1),
            count: 3,
            unit,
            stack_size: 64,
            before: 0,
        }]
    };
    assert!(Op::withdraw(1, PLAYER.into(), gives(i64::MAX / 2)).is_none());
    assert!(Op::withdraw(1, PLAYER.into(), gives(0)).is_none());
    assert!(Op::withdraw(1, PLAYER.into(), gives(5)).is_some());
}

#[test]
fn ids_always_increase() {
    let ids = Ids::new(50);
    let first = ids.next(0, 0);
    let second = ids.next(1, 0);
    let third = ids.next(0, 9_000_000);
    assert!(50 < first && first < second && second < third);
    assert_eq!(ids.last(), third);
}
