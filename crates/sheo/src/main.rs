use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use clap::{Parser, Subcommand};
use sheo_app::{AccountMeta, AccountRuntime, Registry, builtin};
use sheo_core::util::{random_token, truncate};
use sheo_core::{AppPaths, Config, Store};
use sheo_tl::{AccountClient, PeerRef, SubmitCodeOutcome};
use tokio::sync::mpsc;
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
    /// Импортировать сессию Telethon (StringSession) в аккаунт SheoUB
    ImportSession {
        /// Путь к файлу со StringSession или сама строка сессии
        source: String,
        /// Телефон аккаунта для метаданных (необязательно)
        #[arg(long)]
        phone: Option<String>,
    },
    /// Живая самопроверка юзербота: отправляет команды в «Избранное» и проверяет ответы
    Selftest {
        /// ID аккаунта; по умолчанию первый сохранённый
        #[arg(long)]
        account: Option<i64>,
        /// Не удалять тестовые сообщения из «Избранного»
        #[arg(long)]
        keep: bool,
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
        Command::ImportSession { source, phone } => {
            cmd_import_session(&paths, &config, &source, phone).await
        }
        Command::Selftest { account, keep } => cmd_selftest(paths, config, account, keep).await,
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

fn require_credentials(paths: &AppPaths, config: &Config) -> anyhow::Result<(i32, String)> {
    match config.credentials() {
        Ok(creds) => Ok(creds),
        Err(err) => {
            eprintln!("{err}");
            eprintln!(
                "Укажи api_id и api_hash в {} или задай переменные SHEO_API_ID и SHEO_API_HASH.",
                paths.config().display()
            );
            bail!("нет API-данных");
        }
    }
}

async fn cmd_run(paths: AppPaths, config: Config) -> anyhow::Result<()> {
    init_tracing(&config.log_level);
    require_credentials(&paths, &config)?;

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

/// Moves a session file (and its SQLite sidecars) to the final account location.
fn place_session_files(source: &Path, target: &Path) -> anyhow::Result<()> {
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let src = PathBuf::from(format!("{}{}", source.display(), suffix));
        let dst = PathBuf::from(format!("{}{}", target.display(), suffix));
        if src.exists() {
            if dst.exists() {
                let _ = std::fs::remove_file(&dst);
            }
            std::fs::rename(&src, &dst).with_context(|| {
                format!("не удалось перенести {} -> {}", src.display(), dst.display())
            })?;
        }
    }
    Ok(())
}

fn cleanup_files(base: &Path) {
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let path = PathBuf::from(format!("{}{}", base.display(), suffix));
        // The SQLite connection may still be closing after `quit()`, retry briefly.
        for _ in 0..5 {
            if !path.exists() {
                break;
            }
            let _ = std::fs::remove_file(&path);
            if !path.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
    }
}

fn save_account_meta(
    paths: &AppPaths,
    user: &sheo_tl::TlUser,
    phone: Option<String>,
) -> anyhow::Result<()> {
    let dir = paths.account(user.id);
    std::fs::create_dir_all(&dir)?;
    sheo_core::util::tighten_dir(&dir);
    let meta = AccountMeta {
        phone: phone.or_else(|| user.phone.clone()),
        username: user.username.clone(),
        first_name: Some(user.first_name.clone()),
    };
    meta.save(&paths.account_meta(user.id))?;
    Ok(())
}

async fn cmd_login(paths: &AppPaths, config: &Config, phone: Option<String>) -> anyhow::Result<()> {
    let (api_id, api_hash) = require_credentials(paths, config)?;

    let phone = match phone {
        Some(value) => value.trim().to_string(),
        None => prompt("Номер телефона (например +79001234567): ")?,
    };
    if phone.is_empty() {
        bail!("номер телефона не указан");
    }

    let pending = paths
        .root
        .join(format!("pending-{}.session", random_token(6)));
    let (tg, _updates) = AccountClient::open(&pending, api_id, config.proxy_url.as_deref()).await?;

    println!("Отправляю код подтверждения на {phone}...");
    let token = match tg.request_code(&phone, &api_hash).await {
        Ok(token) => token,
        Err(err) => {
            tg.quit();
            cleanup_files(&pending);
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
                    cleanup_files(&pending);
                    bail!("не удалось войти: {err}");
                }
            }
        }
        Err(err) => {
            tg.quit();
            cleanup_files(&pending);
            bail!("не удалось войти: {err}");
        }
    };

    let id = user.id;
    tg.quit();
    drop(tg);
    // Give the sender pool and SQLite a moment to flush before moving the session file.
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;

    place_session_files(&pending, &paths.session(id))?;
    cleanup_files(&pending);
    save_account_meta(paths, &user, Some(phone))?;

    println!(
        "Готово! Аккаунт {} (@{}) с ID {id} добавлен.",
        user.full_name(),
        user.username.clone().unwrap_or_else(|| "—".to_string())
    );
    Ok(())
}

async fn cmd_import_session(
    paths: &AppPaths,
    config: &Config,
    source: &str,
    phone: Option<String>,
) -> anyhow::Result<()> {
    let (api_id, _api_hash) = require_credentials(paths, config)?;

    let text = {
        let candidate = Path::new(source);
        if candidate.is_file() {
            std::fs::read_to_string(candidate)
                .with_context(|| format!("не удалось прочитать {}", candidate.display()))?
        } else {
            source.to_string()
        }
    };
    let session_text = text.trim().to_string();
    if session_text.is_empty() {
        bail!("сессия пуста");
    }

    let temp = paths
        .root
        .join(format!("import-{}.session", random_token(6)));

    let proxy_url = config.proxy_url.clone();
    let imported: anyhow::Result<sheo_tl::TlUser> = async {
        let dc_id = sheo_tl::import_string_session(&session_text, &temp).await?;
        println!("Сессия разобрана (DC {dc_id}), подключаюсь к Telegram...");

        let (tg, _updates) = AccountClient::open(&temp, api_id, proxy_url.as_deref()).await?;
        match tg.is_authorized().await {
            Ok(true) => {}
            Ok(false) => {
                tg.quit();
                bail!("сессия не авторизована или истекла");
            }
            Err(err) => {
                tg.quit();
                bail!("ошибка проверки авторизации: {err}");
            }
        }
        let user = tg.me().await?;
        println!(
            "Подключено: {} (@{}) ID {}",
            user.full_name(),
            user.username.clone().unwrap_or_else(|| "—".to_string()),
            user.id
        );
        tg.quit();
        drop(tg);
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        Ok(user)
    }
    .await;

    let user = match imported {
        Ok(user) => user,
        Err(err) => {
            tokio::time::sleep(std::time::Duration::from_millis(400)).await;
            cleanup_files(&temp);
            return Err(err);
        }
    };

    place_session_files(&temp, &paths.session(user.id))?;
    cleanup_files(&temp);
    save_account_meta(paths, &user, phone)?;

    println!(
        "Готово! Аккаунт {} сохранён. Запуск: sheo run",
        user.id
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

#[derive(Debug, Clone)]
struct ObservedMessage {
    id: i32,
    text: String,
    rich: bool,
    edited: bool,
    outgoing: bool,
}

fn observe_update(update: &grammers_client::update::Update) -> Option<ObservedMessage> {
    use grammers_client::update::Update;
    let (msg, edited) = match update {
        Update::NewMessage(msg) => (msg, false),
        Update::MessageEdited(msg) => (msg, true),
        _ => return None,
    };
    let text = if msg.text().is_empty() {
        sheo_tl::message_text(msg)
    } else {
        msg.text().to_string()
    };
    Some(ObservedMessage {
        id: msg.id(),
        text,
        rich: msg.rich_message().is_some(),
        edited,
        outgoing: msg.outgoing(),
    })
}

/// Waits until an observed message matches the predicate or the timeout expires.
async fn wait_match(
    rx: &mut mpsc::UnboundedReceiver<ObservedMessage>,
    to_delete: &mut Vec<i32>,
    timeout: Duration,
    predicate: impl Fn(&ObservedMessage) -> bool,
) -> Option<ObservedMessage> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return None;
        }
        match tokio::time::timeout(remaining, rx.recv()).await {
            Ok(Some(message)) => {
                if message.outgoing && !message.edited {
                    to_delete.push(message.id);
                }
                if predicate(&message) {
                    return Some(message);
                }
            }
            _ => return None,
        }
    }
}

fn drain_observed(rx: &mut mpsc::UnboundedReceiver<ObservedMessage>, to_delete: &mut Vec<i32>) {
    while let Ok(message) = rx.try_recv() {
        if message.outgoing && !message.edited {
            to_delete.push(message.id);
        }
    }
}

struct TestReport {
    results: Vec<(String, bool, u128, String)>,
}

impl TestReport {
    fn new() -> Self {
        Self { results: Vec::new() }
    }

    fn add(&mut self, name: &str, ok: bool, elapsed_ms: u128, note: String) {
        let mark = if ok { "✓" } else { "✗" };
        println!("  {mark} {name}: {note} ({elapsed_ms} мс)");
        self.results.push((name.to_string(), ok, elapsed_ms, note));
    }

    fn passed(&self) -> usize {
        self.results.iter().filter(|r| r.1).count()
    }
}

async fn run_command_step(
    account: &Arc<AccountRuntime>,
    peer: PeerRef,
    rx: &mut mpsc::UnboundedReceiver<ObservedMessage>,
    to_delete: &mut Vec<i32>,
    report: &mut TestReport,
    command: &str,
    expect: &str,
) {
    drain_observed(rx, to_delete);
    let started = Instant::now();
    match account
        .tg
        .send_text(peer, command.to_string(), None, false)
        .await
    {
        Ok(sent) => {
            to_delete.push(sent.id());
            match wait_match(rx, to_delete, Duration::from_secs(15), |msg| {
                msg.text.contains(expect) && msg.outgoing
            })
            .await
            {
                Some(hit) => report.add(
                    command,
                    true,
                    started.elapsed().as_millis(),
                    format!(
                        "«{}…»{}",
                        truncate(&hit.text.replace('\n', " "), 60),
                        if hit.rich { " [rich]" } else { "" }
                    ),
                ),
                None => report.add(
                    command,
                    false,
                    started.elapsed().as_millis(),
                    format!("нет ответа с «{expect}» за 15 с"),
                ),
            }
        }
        Err(err) => report.add(
            command,
            false,
            started.elapsed().as_millis(),
            format!("ошибка отправки: {err}"),
        ),
    }
}

async fn cmd_selftest(
    paths: AppPaths,
    config: Config,
    account_id: Option<i64>,
    keep: bool,
) -> anyhow::Result<()> {
    init_tracing(&config.log_level);
    let (api_id, _api_hash) = require_credentials(&paths, &config)?;

    let ids = paths.list_accounts();
    let id = match account_id {
        Some(id) => {
            if !ids.contains(&id) {
                bail!("аккаунт {id} не найден среди сохранённых");
            }
            id
        }
        None => *ids.first().ok_or_else(|| anyhow::anyhow!("сохранённых аккаунтов нет"))?,
    };

    let proxy_url = config.proxy_url.clone();
    let (tg, updates) = AccountClient::open(&paths.session(id), api_id, proxy_url.as_deref()).await?;
    if !tg.is_authorized().await? {
        tg.quit();
        bail!("аккаунт {id} не авторизован");
    }
    let user = tg.me().await?;
    println!(
        "Selftest: аккаунт {} (@{}) ID {id}",
        user.full_name(),
        user.username.clone().unwrap_or_else(|| "—".to_string())
    );

    let store = Store::load(paths.store(id));
    let config = Arc::new(RwLock::new(config));
    let mut registry = Registry::new();
    builtin::register_all(&mut registry)?;
    let registry = Arc::new(registry);
    let account = Arc::new(AccountRuntime::new(
        id,
        user,
        tg,
        paths.clone(),
        Arc::clone(&config),
        registry,
        store,
    ));

    let peer = account.tg.self_peer().await?;
    let mut stream = account.tg.stream_updates(updates).await?;
    let (tx, mut rx) = mpsc::unbounded_channel::<ObservedMessage>();

    let loop_account = Arc::clone(&account);
    let loop_task = tokio::spawn(async move {
        loop {
            match stream.next().await {
                Ok(update) => {
                    if let Some(observed) = observe_update(&update) {
                        let _ = tx.send(observed);
                    }
                    if let Err(err) = sheo_app::worker::handle_update(&loop_account, update).await {
                        warn!("selftest: update handling failed: {err:#}");
                    }
                }
                Err(err) => {
                    warn!("selftest: update stream error: {err}");
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        }
    });

    let mut report = TestReport::new();
    let mut to_delete: Vec<i32> = Vec::new();

    // Small warm-up so the update stream is established.
    tokio::time::sleep(Duration::from_secs(1)).await;

    run_command_step(&account, peer, &mut rx, &mut to_delete, &mut report, ".ping", "Pong").await;
    run_command_step(
        &account,
        peer,
        &mut rx,
        &mut to_delete,
        &mut report,
        ".calc 2+2*2",
        "= 6",
    )
    .await;
    run_command_step(
        &account,
        peer,
        &mut rx,
        &mut to_delete,
        &mut report,
        ".id",
        "ID чата",
    )
    .await;
    run_command_step(
        &account,
        peer,
        &mut rx,
        &mut to_delete,
        &mut report,
        ".info",
        "SheoUB",
    )
    .await;
    run_command_step(
        &account,
        peer,
        &mut rx,
        &mut to_delete,
        &mut report,
        ".settings",
        "Настройки",
    )
    .await;
    run_command_step(
        &account,
        peer,
        &mut rx,
        &mut to_delete,
        &mut report,
        ".modules",
        "Модули",
    )
    .await;
    run_command_step(
        &account,
        peer,
        &mut rx,
        &mut to_delete,
        &mut report,
        ".help",
        "Справка",
    )
    .await;
    run_command_step(
        &account,
        peer,
        &mut rx,
        &mut to_delete,
        &mut report,
        ".help calc",
        "Калькулятор",
    )
    .await;
    run_command_step(
        &account,
        peer,
        &mut rx,
        &mut to_delete,
        &mut report,
        ".lang en",
        "Language changed",
    )
    .await;
    run_command_step(&account, peer, &mut rx, &mut to_delete, &mut report, ".ping", "Uptime").await;
    run_command_step(
        &account,
        peer,
        &mut rx,
        &mut to_delete,
        &mut report,
        ".lang ru",
        "Язык интерфейса переключён",
    )
    .await;

    // Layout-agnostic prefix: "юping" typed on the Russian layout equals ".ping".
    run_command_step(&account, peer, &mut rx, &mut to_delete, &mut report, "юping", "Pong").await;

    // Double-prefix escape: "..ping" is edited to ".ping" and must not run.
    {
        drain_observed(&mut rx, &mut to_delete);
        let started = Instant::now();
        match account.tg.send_text(peer, "..ping".to_string(), None, false).await {
            Ok(sent) => {
                to_delete.push(sent.id());
                let edited = wait_match(&mut rx, &mut to_delete, Duration::from_secs(10), |msg| {
                    msg.id == sent.id() && msg.edited && msg.text.trim() == ".ping"
                })
                .await;
                let mut ok = edited.is_some();
                let mut note = if ok {
                    "сообщение отредактировано в «.ping»".to_string()
                } else {
                    "сообщение не отредактировано в «.ping»".to_string()
                };
                if ok {
                    // Make sure the edited command was not executed.
                    let stray = tokio::time::timeout(Duration::from_millis(2500), async {
                        loop {
                            match rx.recv().await {
                                Some(message) if message.text.contains("Pong") => return true,
                                Some(message) => {
                                    if message.outgoing && !message.edited {
                                        to_delete.push(message.id);
                                    }
                                }
                                None => return false,
                            }
                        }
                    })
                    .await
                    .unwrap_or(false);
                    if stray {
                        ok = false;
                        note = "после правки команда всё же выполнилась".to_string();
                    } else {
                        note.push_str(", команда не выполнена");
                    }
                }
                report.add("..ping (escape)", ok, started.elapsed().as_millis(), note);
            }
            Err(err) => report.add(
                "..ping (escape)",
                false,
                started.elapsed().as_millis(),
                format!("ошибка отправки: {err}"),
            ),
        }
    }

    if !keep {
        to_delete.sort_unstable();
        to_delete.dedup();
        for message_id in &to_delete {
            let _ = account.tg.client.delete_messages(peer, &[*message_id]).await;
        }
        println!("Удалено тестовых сообщений: {}", to_delete.len());
    }

    let passed = report.passed();
    let total = report.results.len();
    println!("\nИтог самопроверки: {passed}/{total} пройдено");
    for (name, ok, elapsed, note) in &report.results {
        println!(
            "  {} {name} — {elapsed} мс — {note}",
            if *ok { "OK  " } else { "FAIL" }
        );
    }

    loop_task.abort();
    account.tg.quit();
    if passed != total {
        std::process::exit(1);
    }
    Ok(())
}
