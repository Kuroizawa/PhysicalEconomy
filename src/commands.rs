//! `/bank` and its subcommands.

use physical_economy_core::request;
use pumpkin_plugin_api::command::{
    Arg, ArgumentType, CommandSuggestion, CommandSuggestions, StringType, SuggestionRequest,
};
use pumpkin_plugin_api::command::{
    Command, CommandError, CommandNode, CommandSender, ConsumedArgs,
};
use pumpkin_plugin_api::command_wit::Number;
use pumpkin_plugin_api::commands::{CommandHandler, CommandSuggestionHandler};
use pumpkin_plugin_api::player::Player;
use pumpkin_plugin_api::{Context, Server};

use crate::service::{Request, State, component, read_withdraw, state};
use crate::{forms, menu, pack, permission};

const WHAT: &str = "what";
const PLAYER: &str = "player";
const CURRENCY: &str = "currency";
const COUNT: &str = "count";
const NUMBER: &str = "number";
const MOST: i32 = 2304;

#[derive(Clone, Copy)]
enum Verb {
    Menu,
    Help,
    Balance,
    Deposit,
    Withdraw,
    Pack,
    Compact,
    AdminHelp,
    Give,
    Reload,
    Journal,
    Resolve,
}

struct Run(Verb);

#[derive(Clone, Copy)]
enum Suggest {
    Deposit,
    Withdraw,
    Give,
}

pub async fn register(context: &Context) {
    let word = ArgumentType::String(StringType::SingleWord);
    let deposit = CommandNode::literal("deposit")
        .execute(Run(Verb::Deposit))
        .then(
            CommandNode::argument(WHAT, &word)
                .suggest(Suggest::Deposit)
                .execute(Run(Verb::Deposit)),
        );
    let withdraw = CommandNode::literal("withdraw")
        .execute(Run(Verb::Withdraw))
        .then(
            CommandNode::argument(WHAT, &ArgumentType::String(StringType::Greedy))
                .suggest(Suggest::Withdraw)
                .execute(Run(Verb::Withdraw)),
        );
    let give = CommandNode::literal("give").then(
        CommandNode::argument(PLAYER, &ArgumentType::Players).then(
            CommandNode::argument(CURRENCY, &word)
                .suggest(Suggest::Give)
                .execute(Run(Verb::Give))
                .then(
                    CommandNode::argument(COUNT, &ArgumentType::Integer((Some(1), Some(MOST))))
                        .execute(Run(Verb::Give)),
                ),
        ),
    );
    let admin = CommandNode::literal("admin")
        .execute(Run(Verb::AdminHelp))
        .then(give)
        .then(CommandNode::literal("reload").execute(Run(Verb::Reload)))
        .then(CommandNode::literal("journal").execute(Run(Verb::Journal)))
        .then(
            CommandNode::literal("resolve")
                .then(CommandNode::argument(NUMBER, &word).execute(Run(Verb::Resolve))),
        );
    let compact = |name: &str| CommandNode::literal(name).execute(Run(Verb::Compact));
    let bank = Command::new(
        &["bank".to_owned(), "banka".to_owned()],
        "Deposit and withdraw physical money",
    )
    .then(deposit)
    .then(withdraw)
    .then(CommandNode::literal("balance").execute(Run(Verb::Balance)))
    .then(CommandNode::literal("help").execute(Run(Verb::Help)))
    .then(CommandNode::literal("pack").execute(Run(Verb::Pack)))
    .then(compact("compact"))
    .then(compact("butunle"))
    .then(compact("bütünle"))
    .then(admin)
    .execute(Run(Verb::Menu));
    context
        .register_command(bank, permission::BANK.to_owned())
        .await;
    let short = Command::new(
        &["butunle".to_owned(), "bütünle".to_owned()],
        "Exchange carried money for as few slots as possible",
    )
    .execute(Run(Verb::Compact));
    context
        .register_command(short, permission::COMPACT.to_owned())
        .await;
}

fn word(args: &ConsumedArgs, key: &str) -> Option<String> {
    match args.get_value(key) {
        Arg::Simple(text) | Arg::Msg(text) => Some(text),
        _ => None,
    }
}

impl CommandHandler for Run {
    async fn handle(
        &self,
        sender: CommandSender,
        _server: Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        let Some(state) = state() else {
            return Ok(0);
        };
        let player = sender.as_player();
        let node = match self.0 {
            Verb::Give => Some(permission::ADMIN_GIVE),
            Verb::Reload => Some(permission::ADMIN_RELOAD),
            Verb::Journal | Verb::Resolve => Some(permission::ADMIN_JOURNAL),
            _ => None,
        };
        let fail = |key: &str, values: &[(&str, &str)]| {
            let text = state.text(sender.as_player().as_ref(), key, values);
            Err(CommandError::CommandFailed(component(&text)))
        };
        if let Some(node) = node
            && !sender.has_permission(node.to_owned()).await
        {
            return fail("error.permission", &[]);
        }
        let say = |key: &str, values: &[(&str, &str)]| {
            sender.send_message(component(&state.text(
                sender.as_player().as_ref(),
                key,
                values,
            )));
        };
        match self.0 {
            Verb::Help => say("help", &[]),
            Verb::AdminHelp => say("admin.help", &[]),
            Verb::Reload => match state.reload().await {
                Ok((count, warnings)) => say(
                    "admin.reloaded",
                    &[
                        ("count", &count.to_string()),
                        ("warnings", &warnings.to_string()),
                    ],
                ),
                Err(error) => {
                    tracing::error!("reload failed: {error}");
                    return fail("admin.reload_failed", &[("error", &error)]);
                }
            },
            Verb::Journal => journal(state, &say),
            Verb::Resolve => {
                let id = word(&args, NUMBER)
                    .and_then(|text| text.parse().ok())
                    .unwrap_or(0);
                if !state.resolve(id).await {
                    return fail("admin.not_review", &[]);
                }
                tracing::warn!("{} resolved operation {id}", sender.get_name());
                say("admin.resolved", &[("id", &id.to_string())]);
            }
            Verb::Give => {
                let Arg::Players(targets) = args.get_value(PLAYER) else {
                    return Ok(0);
                };
                let currency = word(&args, CURRENCY).unwrap_or_default();
                let count = match args.get_value(COUNT) {
                    Arg::Num(Ok(Number::Int32(count))) => count,
                    Arg::Num(Err(_)) => {
                        return fail("admin.count", &[("max", &MOST.to_string())]);
                    }
                    _ => 1,
                };
                let count = u32::try_from(count).unwrap_or(1);
                for target in &targets {
                    let name = target.get_name();
                    let given = match state.admin_give(target, &currency, count).await {
                        Ok(given) => given,
                        Err(key) => return fail(&key, &[("currency", &currency)]),
                    };
                    tracing::info!("{} gave {given}x {currency} to {name}", sender.get_name());
                    let rest = (count - given).to_string();
                    let values = [
                        ("player", name.as_str()),
                        ("count", &given.to_string()),
                        ("currency", &currency),
                        ("rest", &rest),
                    ];
                    say(
                        if given == count {
                            "admin.gave"
                        } else {
                            "admin.gave_partly"
                        },
                        &values,
                    );
                }
            }
            Verb::Menu
            | Verb::Balance
            | Verb::Deposit
            | Verb::Withdraw
            | Verb::Pack
            | Verb::Compact => {
                let Some(player) = player else {
                    return fail("error.players_only", &[]);
                };
                own(state, player, self.0, &args).await;
            }
        }
        Ok(1)
    }
}

/// Commands that act on the player who typed them.
async fn own(state: &'static State, player: Player, verb: Verb, args: &ConsumedArgs) {
    match verb {
        Verb::Menu if player.as_bedrock().is_some() => forms::open(state, &player).await,
        Verb::Menu => {
            if state.active().is_none() {
                state.tell(&player, "error.unavailable", &[]);
            } else {
                menu::open(state, &player).await;
            }
        }
        Verb::Balance => balance(state, &player).await,
        Verb::Pack => pack::send(state, &player, true).await,
        Verb::Compact => state.start(player, Request::Compact).await,
        Verb::Deposit => {
            let request = match word(args, WHAT).map(|text| request::deposit(&text)) {
                None => return state.tell(&player, "help", &[]),
                Some(request::Deposit::All) => Request::DepositAll,
                Some(request::Deposit::Hand) => {
                    Request::DepositSlot(u32::from(player.get_selected_slot()))
                }
                Some(request::Deposit::Currency(id)) => Request::DepositCurrency(id),
            };
            state.start(player, request).await;
        }
        Verb::Withdraw => {
            let Some(input) = word(args, WHAT) else {
                return state.tell(&player, "help", &[]);
            };
            if let Some(request) = read_withdraw(state, &player, &input) {
                state.start(player, request).await;
            }
        }
        _ => {}
    }
}

async fn balance(state: &State, player: &Player) {
    let (Some(active), Some(balance)) = (state.active(), state.balance(player).await) else {
        return state.tell(player, "error.unavailable", &[]);
    };
    state.tell(player, "balance", &[("balance", &balance)]);
    let carried = state.carried(player).await;
    let total = carried
        .iter()
        .fold(0i64, |sum, entry| sum.saturating_add(entry.worth));
    state.tell(player, "carried", &[("amount", &active.unit.format(total))]);
    for entry in &carried {
        let (count, amount) = (entry.count.to_string(), active.unit.format(entry.worth));
        state.tell(
            player,
            "carried.line",
            &[
                ("count", &count),
                ("name", &entry.name),
                ("amount", &amount),
            ],
        );
    }
}

fn journal(state: &State, say: &impl Fn(&str, &[(&str, &str)])) {
    let ops = state.journal();
    if ops.is_empty() {
        return say("admin.journal.empty", &[]);
    }
    let unit = state
        .active()
        .map(|active| active.unit.clone())
        .unwrap_or_default();
    for op in ops {
        let name = state
            .player(&op.player)
            .map_or_else(|| op.player.clone(), |p| p.get_name());
        say(
            "admin.journal.line",
            &[
                ("id", &op.id.to_string()),
                ("player", &name),
                ("kind", &format!("{:?}", op.kind)),
                ("state", &format!("{:?}", op.state)),
                ("amount", &unit.format(op.amount)),
                ("note", &op.note),
            ],
        );
    }
}

impl CommandSuggestionHandler for Suggest {
    async fn suggest(
        &self,
        sender: CommandSender,
        _server: Server,
        request: SuggestionRequest,
    ) -> CommandSuggestions {
        let mut values: Vec<String> = Vec::new();
        if let Some(active) = state().and_then(State::active) {
            let currencies = &active.config.currencies;
            match self {
                Self::Deposit => {
                    values.extend(["all".to_owned(), "hand".to_owned()]);
                    values.extend(
                        currencies
                            .iter()
                            .filter(|c| c.deposit)
                            .map(|c| c.id.clone()),
                    );
                }
                Self::Withdraw | Self::Give => {
                    values.extend(
                        currencies
                            .iter()
                            .filter(|c| c.withdraw)
                            .map(|c| c.id.clone()),
                    );
                }
            }
        }
        // Naming currencies is harmless, but handing them out is not for everyone.
        if matches!(self, Self::Give)
            && !sender
                .has_permission(permission::ADMIN_GIVE.to_owned())
                .await
        {
            values.clear();
        }
        values.retain(|value| value.starts_with(&request.remaining));
        CommandSuggestions {
            start: request.start,
            length: u32::try_from(request.remaining.len()).unwrap_or(0),
            values: values
                .into_iter()
                .map(|value| CommandSuggestion {
                    value,
                    tooltip: None,
                })
                .collect(),
        }
    }
}
