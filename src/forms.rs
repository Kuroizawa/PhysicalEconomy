//! Native forms for Bedrock players.
//!
//! A chest menu on Bedrock is an emulated container without right or shift clicks on touch
//! screens. Forms are made for touch, controller and mouse alike, and never contain items.

use physical_economy_core::text;
use pumpkin_plugin_api::player::Player;
use pumpkin_plugin_api::text::TextComponent;
use pumpkin_plugin_api::wit::pumpkin::plugin::forms::{
    CustomForm, CustomFormElement, Form, SimpleForm, SimpleFormButton,
};

use crate::service::{Request, State, guard, id_of, name_of, read_withdraw};

/// The one form a player may answer. Any other answer is stale and ignored.
pub struct Open {
    id: u32,
    page: Page,
}

enum Page {
    Main(Vec<Choice>),
    /// Currency ids in the order of the dropdown.
    Items(Vec<String>),
    Amount,
}

#[derive(Clone)]
enum Choice {
    DepositAll,
    Compact,
    Deposit(String),
    Withdraw,
    WithdrawAmount,
}

fn plain(message: &str) -> TextComponent {
    TextComponent::text(&text::strip(message))
}

async fn show(state: &State, player: &Player, form: Form, page: Page) {
    if let Some(bedrock) = player.as_bedrock() {
        let id = bedrock.open_form(form).await;
        guard(&state.forms).insert(id_of(player), Open { id, page });
    }
}

pub async fn open(state: &State, player: &Player) {
    let Some(active) = state.active() else {
        return state.tell(player, "error.unavailable", &[]);
    };
    let t = |key: &str, values: &[(&str, &str)]| state.text(Some(player), key, values);
    let Some(balance) = state.balance(player).await else {
        return state.tell(player, "error.unavailable", &[]);
    };
    let carried = state.carried(player).await;
    let total = carried
        .iter()
        .fold(0i64, |sum, entry| sum.saturating_add(entry.worth));

    let mut content = vec![
        t("balance", &[("balance", &balance)]),
        t("carried", &[("amount", &active.unit.format(total))]),
    ];
    let mut choices = Vec::new();
    if !carried.is_empty() {
        choices.push((t("menu.deposit_all", &[]), Choice::DepositAll));
        choices.push((t("menu.compact", &[]), Choice::Compact));
    }
    for entry in &carried {
        let (count, amount) = (entry.count.to_string(), active.unit.format(entry.worth));
        content.push(t(
            "carried.line",
            &[
                ("count", &count),
                ("name", &entry.name),
                ("amount", &amount),
            ],
        ));
        choices.push((
            t(
                "form.deposit_one",
                &[("count", &count), ("name", &entry.name)],
            ),
            Choice::Deposit(entry.id.clone()),
        ));
    }
    choices.push((t("form.withdraw", &[]), Choice::Withdraw));
    choices.push((t("form.withdraw_amount", &[]), Choice::WithdrawAmount));

    let form = Form::Simple(SimpleForm {
        title: plain(&t("menu.title", &[])),
        content: plain(&content.join("\n")),
        buttons: choices
            .iter()
            .map(|(label, _)| SimpleFormButton {
                text: plain(label),
                image: None,
            })
            .collect(),
    });
    let choices = choices.into_iter().map(|(_, choice)| choice).collect();
    show(state, player, form, Page::Main(choices)).await;
}

async fn open_items(state: &State, player: &Player) {
    let Some(active) = state.active() else {
        return;
    };
    let currencies = active.config.withdrawable();
    let labels = currencies
        .iter()
        .map(|c| format!("{} = {}", name_of(c), active.unit.format(c.value)))
        .collect();
    let t = |key: &str| plain(&state.text(Some(player), key, &[]));
    let form = Form::Custom(CustomForm {
        title: t("form.withdraw"),
        elements: vec![
            CustomFormElement::Dropdown((t("form.currency"), labels, 0)),
            CustomFormElement::Input((t("form.count"), "1".into(), "1".into())),
        ],
    });
    let ids = currencies.iter().map(|c| c.id.clone()).collect();
    show(state, player, form, Page::Items(ids)).await;
}

async fn open_amount(state: &State, player: &Player) {
    let t = |key: &str| plain(&state.text(Some(player), key, &[]));
    let form = Form::Custom(CustomForm {
        title: t("form.withdraw_amount"),
        elements: vec![CustomFormElement::Input((
            t("form.amount"),
            "250".into(),
            String::new(),
        ))],
    });
    show(state, player, form, Page::Amount).await;
}

pub async fn answered(state: &'static State, player: Player, form: u32, answer: Option<String>) {
    let page = {
        let mut forms = guard(&state.forms);
        match forms.remove(&id_of(&player)) {
            Some(open) if open.id == form => open.page,
            Some(other) => {
                forms.insert(id_of(&player), other);
                return;
            }
            None => return,
        }
    };
    // No answer means the form was closed.
    let Some(answer) = answer.and_then(|a| serde_json::from_str::<serde_json::Value>(&a).ok())
    else {
        return;
    };
    match page {
        Page::Main(choices) => {
            let index = answer
                .as_u64()
                .and_then(|index| usize::try_from(index).ok());
            match index.and_then(|index| choices.get(index).cloned()) {
                Some(Choice::DepositAll) => state.start(player, Request::DepositAll).await,
                Some(Choice::Compact) => state.start(player, Request::Compact).await,
                Some(Choice::Deposit(id)) => {
                    state.start(player, Request::DepositCurrency(id)).await
                }
                Some(Choice::Withdraw) => open_items(state, &player).await,
                Some(Choice::WithdrawAmount) => open_amount(state, &player).await,
                None => {}
            }
        }
        Page::Items(ids) => {
            let id = answer[0]
                .as_u64()
                .and_then(|index| usize::try_from(index).ok())
                .and_then(|index| ids.get(index));
            if let Some(id) = id {
                let input = format!("{id} {}", answer[1].as_str().unwrap_or_default().trim());
                if let Some(request) = read_withdraw(state, &player, &input) {
                    state.start(player, request).await;
                }
            }
        }
        Page::Amount => {
            let input = answer[0].as_str().unwrap_or_default();
            // Only an amount is asked for here, so letters are a mistake and not a currency.
            let input = if input.chars().any(char::is_alphabetic) {
                ""
            } else {
                input
            };
            if let Some(request) = read_withdraw(state, &player, input) {
                state.start(player, request).await;
            }
        }
    }
}
