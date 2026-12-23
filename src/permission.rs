//! Permission nodes, for GourdPerms or any other permission plugin.

use pumpkin_plugin_api::Context;
use pumpkin_plugin_api::permission::{Permission, PermissionDefault, PermissionLevel};

pub const BANK: &str = "PhysicalEconomy:command.bank";
pub const DEPOSIT: &str = "PhysicalEconomy:bank.deposit";
pub const WITHDRAW: &str = "PhysicalEconomy:bank.withdraw";
pub const COMPACT: &str = "PhysicalEconomy:bank.compact";
pub const ADMIN_GIVE: &str = "PhysicalEconomy:admin.give";
pub const ADMIN_RELOAD: &str = "PhysicalEconomy:admin.reload";
pub const ADMIN_JOURNAL: &str = "PhysicalEconomy:admin.journal";

pub fn register(context: &Context) -> Result<(), String> {
    let admin = PermissionDefault::Op(PermissionLevel::Three);
    for (node, description, default) in [
        (
            BANK,
            "Open the bank and see your balance",
            PermissionDefault::Allow,
        ),
        (DEPOSIT, "Deposit physical money", PermissionDefault::Allow),
        (
            WITHDRAW,
            "Withdraw physical money",
            PermissionDefault::Allow,
        ),
        (
            COMPACT,
            "Exchange carried money for as few slots as possible",
            PermissionDefault::Allow,
        ),
        (ADMIN_GIVE, "Hand out currency items", admin),
        (ADMIN_RELOAD, "Reload config and languages", admin),
        (
            ADMIN_JOURNAL,
            "List and resolve recorded transactions",
            admin,
        ),
    ] {
        context.register_permission(&Permission {
            node: node.into(),
            description: description.into(),
            default,
            children: Vec::new(),
        })?;
    }
    Ok(())
}
