use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use anyhow::{Context, bail};
use clap::{Parser, Subcommand};
use sheo_app::{AccountMeta, Registry, builtin};
use sheo_core::{AppPaths, Config};
use sheo_tl::{AccountClient, SubmitCodeOutcome};
use tracing::{error, info, warn};

#[derive(Parser, Debug)]
#[command(
    name = "sheo",
    version,
    about = "SheoUB — модульный Telegram-юзербот на Rust"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Запустить юзербота для всех сохранённых аккаунтов
    Run,
    /// Авторизовать аккаунт Telegram (телефон + код + 2FA)
    Login {
        /// Номер телефона в международном формате, например +79001234567
        #[arg(long)]
        phone: Option<String>,
    },
    /// Показать сохранённые аккаунты
    Accounts,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let command = cli.command.unwrap_or(Command::Run);

    let paths = AppPaths::resolve();
    paths.ensure().context("не удалось создать каталоги данных")?;
    let config = Config::load_or_create(&paths.config())?;

    match command {
        Command::Run => cmd_run(paths, config).await,
        Command::Login { phone } => cmd_login(&paths, &config, phone).await,
        Command::Accounts => cmd_accounts(&paths),
    }
}

fn init_tracing(level: &str) {
    let filter = std::env::var("RUST_LOG").unwrap_or_else(|_| level.to_string());
    let subscriber = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::new(filter))
        .with_target(false);
    let _ = subscriber.try_init();
}

async fn cmd_run(paths: AppPaths, config: Config) -> anyhow::Result<()> {
    init_tracing(&config.log_level);

    if let Err(err) = config.credentials() {
        eprintln!("{err}");
        eprintln!(
            "Укажи api_id и api_hash в {} или задай переменные SHEO_API_ID и SHEO_API_HASH.",
            paths.config().display()
        );
        bail!("нет API-данных");
    }

    let config = Arc::new(RwLock::new(config));
    let mut registry = Registry::new();
    builtin::register_all(&mut registry)?;
    let registry = Arc::new(registry);

    let ids = paths.list_accounts();
    if ids.is_empty() {
        println!("Аккаунты не найдены. Сначала выполни: sheo login");
        return Ok(());
    }

    println!(
        "SheoUB {} — запускаю аккаунты: {}",
        env!("CARGO_PKG_VERSION"),
        ids.iter().map(|id| id.to_string()).collect::<Vec<_>>().join(", ")
    );
    println!("Каталог данных: {}", paths.root.display());

    let mut tasks = tokio::task::JoinSet::new();
    for id in ids {
        let paths = paths.clone();
        let config = Arc::clone(&config);
        let registry = Arc::clone(&registry);
        tasks.spawn(async move {
            (id, sheo_app::run_account(paths, config, registry, id).await)
        });
    }

    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                info!("получен сигнал остановки, завершаю работу");
                break;
            }
            result = tasks.join_next() => {
                match result {
                    Some(Ok((id, Ok(())))) => warn!("аккаунт {id} остановился без ошибки"),
                    Some(Ok((id, Err(err)))) => error!("аккаунт {id}: {err:#}"),
                    Some(Err(err)) => error!("задача аккаунта упала: {err}"),
                    None => break,
                }
            }
        }
    }

    tasks.abort_all();
    Ok(())
}

fn prompt(text: &str) -> anyhow::Result<String> {
    print!("{text}");
    std::io::stdout().flush()?;
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(line.trim().to_string())
}

async fn cmd_login(paths: &AppPaths, config: &Config, phone: Option<String>) -> anyhow::Result<()> {
    let (api_id, api_hash) = match config.credentials() {
        Ok(creds) => creds,
        Err(err) => {
            eprintln!("{err}");
            eprintln!(
                "Заполни api_id и api_hash в {} или задай SHEO_API_ID и SHEO_API_HASH.",
                paths.config().display()
            );
            bail!("нет API-данных");
        }
    };

    let phone = match phone {
        Some(value) => value.trim().to_string(),
        None => prompt("Номер телефона (например +79001234567): ")?,
    };
    if phone.is_empty() {
        bail!("номер телефона не указан");
    }

    let pending = paths
        .root
        .join(format!("pending-{}.session", sheo_core::util::random_token(6)));
    let (tg, _updates) = AccountClient::open(&pending, api_id).await?;

    println!("Отправляю код подтверждения на {phone}...");
    let token = match tg.request_code(&phone, &api_hash).await {
        Ok(token) => token,
        Err(err) => {
            tg.quit();
            let _ = std::fs::remove_file(&pending);
            bail!("не удалось отправить код: {err}");
        }
    };

    let code = prompt("Код подтверждения: ")?;
    let user = match tg.submit_code(&token, code.trim()).await {
        Ok(SubmitCodeOutcome::SignedIn(user)) => user,
        Ok(SubmitCodeOutcome::PasswordRequired(password_token)) => {
            let password = rpassword::prompt_password("Пароль двухфакторной аутентификации: ")?;
            match tg.submit_password(password_token, &password).await {
                Ok(user) => user,
                Err(err) => {
                    tg.quit();
                    let _ = std::fs::remove_file(&pending);
                    bail!("не удалось войти: {err}");
                }
            }
        }
        Err(err) => {
            tg.quit();
            let _ = std::fs::remove_file(&pending);
            bail!("не удалось войти: {err}");
        }
    };

    let id = user.id;
    tg.quit();
    drop(tg);
    // Give the sender pool and SQLite a moment to flush before moving the session file.
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;

    let account_dir = paths.account(id);
    std::fs::create_dir_all(&account_dir)?;
    sheo_core::util::tighten_dir(&account_dir);

    let target = paths.session(id);
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let source = PathBuf::from(format!("{}{}", pending.display(), suffix));
        let destination = PathBuf::from(format!("{}{}", target.display(), suffix));
        if source.exists() {
            if destination.exists() {
                let _ = std::fs::remove_file(&destination);
            }
            std::fs::rename(&source, &destination).with_context(|| {
                format!(
                    "не удалось перенести {} -> {}",
                    source.display(),
                    destination.display()
                )
            })?;
        }
    }

    let meta = AccountMeta {
        phone: Some(phone),
        username: user.username.clone(),
        first_name: Some(user.first_name.clone()),
    };
    meta.save(&paths.account_meta(id))?;

    println!(
        "Готово! Аккаунт {} (@{}) с ID {id} добавлен.",
        user.full_name(),
        user.username.clone().unwrap_or_else(|| "—".to_string())
    );
    Ok(())
}

fn cmd_accounts(paths: &AppPaths) -> anyhow::Result<()> {
    let ids = paths.list_accounts();
    if ids.is_empty() {
        println!("Сохранённых аккаунтов нет. Выполни: sheo login");
        return Ok(());
    }
    println!("Аккаунты SheoUB ({}):", ids.len());
    for id in ids {
        let meta = AccountMeta::load(&paths.account_meta(id));
        let name = meta.first_name.unwrap_or_else(|| "—".to_string());
        let username = meta
            .username
            .map(|name| format!("@{name}"))
            .unwrap_or_else(|| "—".to_string());
        println!("  {id}  {name}  {username}");
    }
    Ok(())
}
