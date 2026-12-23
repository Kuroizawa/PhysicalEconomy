# PhysicalEconomy

[Türkçe](README.tr.md)

Real items as money for [Pumpkin](https://github.com/Pumpkin-MC/Pumpkin) servers. Players carry gold
(or any item you choose), put it into the bank with `/bank` and take it out again.

Balances live in [PVault](https://github.com/vyPal/PVault), so every plugin that uses PVault, such as
PumpkinAH, sees the same money.

> **Early access.** Tested with bots, including crashes in the middle of transactions, but not yet on
> a busy public server. The Bedrock forms have not been tried on a real client. Keep backups.

## Features

- **You decide what money is**: plain gold, banknotes made of paper, any item with any components.
- **`/bank` menu**: a chest menu on Java, native forms on Bedrock. No item ever enters the menu, so
  closing it, dragging or a lost connection cannot lose or duplicate money.
- **`/bank compact`** exchanges carried money so that it takes up the fewest slots.
- **Crash safe**: every step is written to a journal first, and unfinished transactions are completed
  or undone when the player returns.
- **Hard to fake**: warns about money that could be made with an anvil or a crafting table, and blocks
  money made in creative mode.
- English and Turkish messages, more by adding a file. Optional resource pack for banknotes.

## Install

Needs Pumpkin 0.3.0 or newer (plugin API v0.2) and PVault.

1. Put `pvault.wasm` and `physical_economy.wasm` into `plugins/`.
2. Start the server and allow `fs.read.data` and `fs.write.data`. Without an interactive console, add
   this to `pumpkin.toml`:

   ```toml
   [plugins.overrides.PhysicalEconomy]
   allowed_permissions = ["fs.read.data", "fs.write.data"]
   ```

3. Edit `plugins/data/PhysicalEconomy/config.toml`, then run `/bank admin reload`.

If the file has a mistake, the old settings stay active. If the server starts with a broken file, the
bank stays closed and the console says why. Never delete or edit `journal.jsonl`.

## Commands and permissions

| Command | What it does | Permission |
|---|---|---|
| `/bank` (`/banka`) | Opens the menu | `PhysicalEconomy:command.bank` |
| `/bank balance` | Balance and carried money | `PhysicalEconomy:command.bank` |
| `/bank deposit all` \| `hand` \| `<currency>` | Deposits | `PhysicalEconomy:bank.deposit` |
| `/bank withdraw <amount>` | Pays the amount with as few items as possible | `PhysicalEconomy:bank.withdraw` |
| `/bank withdraw <currency> [count]` | Withdraws one kind of money | `PhysicalEconomy:bank.withdraw` |
| `/bank compact` (`/butunle`) | Exchanges carried money into the fewest slots | `PhysicalEconomy:bank.compact` |
| `/bank pack` | Sends the resource pack again | `PhysicalEconomy:command.bank` |
| `/bank admin give <player> <currency> [count]` | Gives money, taken from nobody | `PhysicalEconomy:admin.give` |
| `/bank admin reload` | Reloads settings and languages | `PhysicalEconomy:admin.reload` |
| `/bank admin journal`, `resolve <no>` | Lists open transactions, removes a checked one | `PhysicalEconomy:admin.journal` |

Everybody has the permissions without `admin.`; those with it need operator level 3. All subcommands
also need `command.bank`.

## Money

By default a gold nugget is worth 1, an ingot 9 and a block 81.

```toml
[[currency]]
id = "banknote_100"
value = "100"            # not more precise than PVault's decimals
[currency.match]         # ALL of these must hold
item = "minecraft:paper"
custom_data = { physicaleconomy = { para = "banknote_100" } }
[currency.give]          # added to items that are paid out
custom_name = "&a&lBanknote &7(100)"
lore = ["&7Worth: &f100"]
item_model = "physicaleconomy:banknote_100"
```

| Key | Meaning |
|---|---|
| `name` | Name in messages. Without it the item's name, or else the `id` |
| `deposit`, `withdraw` | `true` by default. `withdraw = false`: can only be deposited |
| `allow_customised` | Whether an item with extra components counts. By default no for plain items, yes for custom ones |

`match` and `give` know `item`, `custom_name`, `lore`, `item_model`, `custom_model_data`,
`custom_data`, `enchantments` and `components` for everything else. `glint` works in `give` only.

- `custom_data` only has to be **contained** in the item's data.
- If several entries match, the one with the **most conditions** wins.
- A plain entry (only `item`) does not match renamed or customised items.
- Boxes and bundles with something inside are never money.

**Use `custom_data` for custom money.** Players can neither see nor make it in survival mode, while a
name can be copied with an anvil. The console warns with `CAN BE FORGED` where that is possible, and
also when a crafting recipe would create money. If you change the `custom_data` of a banknote, the
ones already handed out become worthless.

### Creative mode

A creative client tells the server which item it holds. `creative_guard = "all"` (default) blocks
making any money that way, `"custom"` only custom money, `"off"` nothing. This does not make creative
mode safe: placed boxes full of money can still be copied, for example. Give it only to people you
trust.

## Resource pack

`resource-pack/physicaleconomy-java.zip` has placeholder art for one coin and two banknotes (Java
1.21.4 to 26.4). To use your own, replace the files in
`resource-pack/java/assets/physicaleconomy/textures/item/` and run `python resource-pack/build.py`,
which prints the SHA-1. Host the zip at a **direct** address, enter `url` and `sha1` in `config.toml`
and set `enabled = true`.

The pack is offered to every Java client. Clients older than 1.21.4 cannot show it, so do not set
`required = true` if you let them in. Bedrock gets no pack; money is recognisable by name and lore.

## How money stays safe

Each state is written to `journal.jsonl` **before** the work is done. A deposit marks the player's
data, takes the items, marks it again, and then moves the amount through a PVault account that belongs
to this transaction only, so a lost answer from PVault never leads to a second payment. A withdrawal
does the same in the other direction and refunds what does not fit into the inventory. When a player
returns after a crash, the marks in their saved data show whether the items were really taken or
given. What cannot be explained is kept for `/bank admin journal`.

Remaining risks:

- A player withdraws money and puts it into a chest, the chest is saved, and the server crashes before
  the player is saved: the money is refunded and the chest keeps its copy. The plugin asks for a save
  within 60 seconds (`save_after_seconds`); a lower `save_player_cron_interval` in `pumpkin.toml` helps.
- **Offline-mode servers:** Pumpkin 0.3.0 does not fully separate two sessions of the same name, which
  can duplicate inventories, and money with them.
- Back up and restore `world/`, PVault's data and `journal.jsonl` **together**.
- Any other item duplication on the server also duplicates money.

## Build

```sh
cargo build --release      # target/wasm32-wasip3/release/physical_economy.wasm
cargo test -p physical-economy-core --target x86_64-pc-windows-msvc   # use your own target
cargo clippy --release -- -D warnings
```

`core/` holds the logic that does not need a server: matching, change, journal and transactions.
`core/tests/transactions.rs` simulates crashes, disconnects, lost PVault answers and failed writes at
every step. `src/` connects it to Pumpkin and PVault.

## License

[MIT](LICENSE)
