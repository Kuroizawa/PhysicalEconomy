//! PVault as the transaction engine sees it.

use physical_economy_core::money::Unit;
use physical_economy_core::txn::{Bank, BankError};
use pumpkin_plugin_api::uuid::Uuid;
use pvault_ipc::{Economy, Error, account};
use pvault_proto::{AccountId, ErrorCode};

use crate::NAME;

pub struct PVault;

fn player_account(player: &str) -> Result<AccountId, BankError> {
    let raw = u128::from_str_radix(&player.replace('-', ""), 16)
        .map_err(|_| BankError::Unavailable(format!("'{player}' is not a player id")))?;
    #[allow(clippy::cast_possible_truncation)]
    let id = Uuid {
        high: (raw >> 64) as u64,
        low: raw as u64,
    };
    Ok(account::player(&id))
}

/// Belongs to this plugin, so nobody else may set or delete it.
fn escrow_account(id: u64) -> AccountId {
    account::named(NAME, &format!("tx-{id}"))
}

fn failure(error: Error) -> BankError {
    match error {
        Error::Failed {
            code: ErrorCode::InsufficientFunds,
            balance,
            ..
        } => BankError::Insufficient(balance),
        Error::Failed {
            code: ErrorCode::Overflow,
            ..
        } => BankError::Overflow,
        // Storage errors were not applied and other refusals should not happen, but treating all
        // of them as "ask again later" is always safe.
        other => BankError::Unavailable(other.to_string()),
    }
}

const fn has_code(error: &Error, expected: ErrorCode) -> bool {
    matches!(error, Error::Failed { code, .. } if *code as i32 == expected as i32)
}

pub async fn unit() -> Result<Unit, String> {
    let info = Economy::currency().await.map_err(|e| e.to_string())?;
    Ok(Unit {
        symbol: info.symbol,
        digits: info.fraction_digits,
    })
}

impl Bank for PVault {
    async fn balance(&self, player: &str) -> Result<i64, BankError> {
        Economy::balance(&player_account(player)?)
            .await
            .map_err(failure)
    }

    async fn escrow(&self, id: u64) -> Result<Option<i64>, BankError> {
        match Economy::balance(&escrow_account(id)).await {
            Ok(held) => Ok(Some(held)),
            Err(error) if has_code(&error, ErrorCode::AccountNotFound) => Ok(None),
            Err(error) => Err(failure(error)),
        }
    }

    async fn open_escrow(&self, id: u64, amount: i64) -> Result<(), BankError> {
        match Economy::create_account(&escrow_account(id), Some(amount)).await {
            Ok(_) => Ok(()),
            Err(error) if has_code(&error, ErrorCode::AccountExists) => Ok(()),
            Err(error) => Err(failure(error)),
        }
    }

    async fn close_escrow(&self, id: u64) -> Result<(), BankError> {
        match Economy::delete_account(&escrow_account(id)).await {
            Ok(()) => Ok(()),
            Err(error) if has_code(&error, ErrorCode::AccountNotFound) => Ok(()),
            Err(error) => Err(failure(error)),
        }
    }

    async fn pay_player(&self, id: u64, player: &str, amount: i64) -> Result<(), BankError> {
        let (from, to) = (escrow_account(id), player_account(player)?);
        Economy::transfer(
            &from,
            &to,
            amount,
            &format!("PhysicalEconomy tx-{id}: to player"),
        )
        .await
        .map(|_| ())
        .map_err(failure)
    }

    async fn charge_player(&self, player: &str, id: u64, amount: i64) -> Result<(), BankError> {
        let (from, to) = (player_account(player)?, escrow_account(id));
        Economy::transfer(
            &from,
            &to,
            amount,
            &format!("PhysicalEconomy tx-{id}: from player"),
        )
        .await
        .map(|_| ())
        .map_err(failure)
    }
}
