use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use clap::{Parser, Subcommand};
use hetor_app::{AccountMeta, AccountRuntime, Registry, builtin};
use hetor_core::util::{random_token, truncate};
use hetor_core::{AppPaths, Config, Store};
use hetor_tl::{AccountClient, PeerRef, SubmitCodeOutcome};
use tokio::sync::mpsc;
use tracing::{error, info, warn};

#[derive(Parser, Debug)]
#[command(
    name = "hetor",
    version,
    about = "hetor — модульный Telegram-юзербот на Rust"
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
        /// Файл, из которого читается одноразовый код (неинтерактивный режим)
        #[arg(long)]
        code_file: Option<PathBuf>,
        /// Файл с паролем 2FA (неинтерактивный режим)
        #[arg(long)]
        password_file: Option<PathBuf>,
    },
    /// Импортировать сессию Telethon (StringSession) в аккаунт hetor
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

fn main() -> anyhow::Result<()> {
    // Dispatcher futures in debug builds are large; give worker threads a roomy stack
    // so deep module call chains never hit the default 2 MiB limit.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_stack_size(32 * 1024 * 1024)
        .build()?;
    runtime.block_on(async move {
        match tokio::spawn(async_main()).await {
            Ok(result) => result,
            Err(err) => Err(anyhow::anyhow!("main task failed: {err}")),
        }
    })
}

async fn async_main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let command = cli.command.unwrap_or(Command::Run);

    let paths = AppPaths::resolve();
    paths.ensure().context("не удалось создать каталоги данных")?;
    let config = Config::load_or_create(&paths.config())?;

    match command {
        Command::Run => cmd_run(paths, config).await,
        Command::Login { phone, code_file, password_file } => {
            cmd_login(&paths, &config, phone, code_file, password_file).await
        }
        Command::ImportSession { source, phone } => {
            cmd_import_session(&paths, &config, &source, phone).await
        }
        Command::Selftest { account, keep } => cmd_selftest(paths, config, account, keep).await,
        Command::Accounts => cmd_accounts(&paths),
    }
}

struct BufferLayer;

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for BufferLayer {
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        let meta = event.metadata();
        let mut visitor = LogVisitor::default();
        event.record(&mut visitor);
        hetor_app::log_buffer::push(meta.level().to_owned(), meta.target(), meta.file().unwrap_or(""), meta.line().unwrap_or(0), visitor.finish());
    }
}

#[derive(Default)]
struct LogVisitor {
    message: String,
    fields: Vec<String>,
}

impl LogVisitor {
    fn finish(self) -> String {
        if self.fields.is_empty() {
            self.message
        } else if self.message.is_empty() {
            self.fields.join(" ")
        } else {
            format!("{} {}", self.message, self.fields.join(" "))
        }
    }
}

impl tracing::field::Visit for LogVisitor {
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        if field.name() == "message" {
            self.message = value.to_string();
        } else {
            self.fields.push(format!("{}={value}", field.name()));
        }
    }

    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.message = format!("{value:?}");
        } else {
            self.fields.push(format!("{}={value:?}", field.name()));
        }
    }
}

fn init_tracing(level: &str) {
    use tracing_subscriber::Layer;
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::util::SubscriberInitExt;

    let filter = std::env::var("RUST_LOG").unwrap_or_else(|_| level.to_string());
    let fmt_layer = tracing_subscriber::fmt::layer()
        .with_target(false)
        .with_filter(tracing_subscriber::EnvFilter::new(filter));
    let _ = tracing_subscriber::registry()
        .with(fmt_layer)
        .with(BufferLayer)
        .try_init();
}

fn require_credentials(paths: &AppPaths, config: &Config) -> anyhow::Result<(i32, String)> {
    match config.credentials() {
        Ok(creds) => Ok(creds),
        Err(err) => {
            eprintln!("{err}");
            eprintln!(
                "Укажи api_id и api_hash в {} или задай переменные HETOR_API_ID и HETOR_API_HASH.",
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
        println!("Аккаунты не найдены. Сначала выполни: hetor login");
        return Ok(());
    }

    println!(
        "hetor {} — запускаю аккаунты: {}",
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
            (id, hetor_app::run_account(paths, config, registry, id).await)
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
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
        hetor_core::util::tighten_dir(parent);
    }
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
    user: &hetor_tl::TlUser,
    phone: Option<String>,
) -> anyhow::Result<()> {
    let dir = paths.account(user.id);
    std::fs::create_dir_all(&dir)?;
    hetor_core::util::tighten_dir(&dir);
    let meta = AccountMeta {
        phone: phone.or_else(|| user.phone.clone()),
        username: user.username.clone(),
        first_name: Some(user.first_name.clone()),
    };
    meta.save(&paths.account_meta(user.id))?;
    Ok(())
}

/// Polls `path` until it contains non-empty text (used for non-interactive login).
async fn wait_for_file_text(path: &Path, timeout: Duration) -> anyhow::Result<String> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Ok(text) = std::fs::read_to_string(path) {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                return Ok(trimmed.to_string());
            }
        }
        if Instant::now() >= deadline {
            bail!("не дождался данных в {}", path.display());
        }
        tokio::time::sleep(Duration::from_millis(400)).await;
    }
}

async fn cmd_login(
    paths: &AppPaths,
    config: &Config,
    phone: Option<String>,
    code_file: Option<PathBuf>,
    password_file: Option<PathBuf>,
) -> anyhow::Result<()> {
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

    let code = match &code_file {
        Some(path) => {
            println!("Код запрошен. Ожидаю код в {}", path.display());
            let _ = std::io::stdout().flush();
            wait_for_file_text(path, Duration::from_secs(300)).await?
        }
        None => prompt("Код подтверждения: ")?,
    };
    let user = match tg.submit_code(&token, code.trim()).await {
        Ok(SubmitCodeOutcome::SignedIn(user)) => user,
        Ok(SubmitCodeOutcome::PasswordRequired(password_token)) => {
            let password = match &password_file {
                Some(path) => std::fs::read_to_string(path)?.trim().to_string(),
                None => match std::env::var("HETOR_2FA_PASSWORD") {
                    Ok(value) if !value.is_empty() => value,
                    _ => rpassword::prompt_password("Пароль двухфакторной аутентификации: ")?,
                },
            };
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
    let imported: anyhow::Result<hetor_tl::TlUser> = async {
        let dc_id = hetor_tl::import_string_session(&session_text, &temp).await?;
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
        "Готово! Аккаунт {} сохранён. Запуск: hetor run",
        user.id
    );
    Ok(())
}

fn cmd_accounts(paths: &AppPaths) -> anyhow::Result<()> {
    let ids = paths.list_accounts();
    if ids.is_empty() {
        println!("Сохранённых аккаунтов нет. Выполни: hetor login");
        return Ok(());
    }
    println!("Аккаунты hetor ({}):", ids.len());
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
    buttons: Vec<(String, Vec<u8>)>,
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
        hetor_tl::message_text(msg)
    } else {
        msg.text().to_string()
    };
    Some(ObservedMessage {
        id: msg.id(),
        text,
        rich: msg.rich_message().is_some(),
        buttons: hetor_tl::rich_callback_buttons(msg),
        edited,
        outgoing: msg.outgoing(),
    })
}

/// Waits until an observed message matches the predicate or the timeout expires.
async fn wait_match(
    rx: &mut mpsc::UnboundedReceiver<ObservedMessage>,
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
                if predicate(&message) {
                    return Some(message);
                }
            }
            _ => return None,
        }
    }
}

fn drain_observed(rx: &mut mpsc::UnboundedReceiver<ObservedMessage>) {
    while rx.try_recv().is_ok() {}
}

fn stored_bool(account: &AccountRuntime, key: &str) -> Option<bool> {
    account
        .store
        .lock()
        .ok()
        .and_then(|store| store.get::<bool>(key))
}

/// Recognizes replies produced by hetor selftest runs in Saved Messages.
fn looks_like_hetor_test_artifact(text: &str) -> bool {
    if text.contains("hetor") {
        return true;
    }
    const MARKERS: [&str; 10] = [
        "Pong!",
        "Калькулятор",
        "Идентификаторы",
        "Настройки",
        "Модули",
        "Справка",
        "Language changed",
        "Язык интерфейса",
        "вычислить",
        "Uptime:",
    ];
    (text.starts_with("# ") || text.starts_with("## ")) && MARKERS.iter().any(|marker| text.contains(marker))
}

/// Removes replies left in Saved Messages by previous selftest runs.
async fn cleanup_leftover_artifacts(account: &Arc<AccountRuntime>, peer: PeerRef) -> usize {
    let mut ids = Vec::new();
    let mut iter = account.tg.client.iter_messages(peer).limit(80);
    loop {
        match iter.next().await {
            Ok(Some(message)) => {
                let text = if message.text().is_empty() {
                    hetor_tl::message_text(&message)
                } else {
                    message.text().to_string()
                };
                if looks_like_hetor_test_artifact(&text) {
                    ids.push(message.id());
                }
            }
            _ => break,
        }
    }
    let mut deleted = 0;
    for id in ids {
        if account.tg.client.delete_messages(peer, &[id]).await.is_ok() {
            deleted += 1;
        }
    }
    deleted
}

struct TestReport {
    results: Vec<(String, bool, u128, String)>,
}

impl TestReport {
    fn new() -> Self {
        Self { results: Vec::new() }
    }

    fn add(&mut self, name: &str, ok: bool, elapsed_ms: u128, note: String) {
        let mark = if ok { "OK" } else { "FAIL" };
        println!("  {mark} {name}: {note} ({elapsed_ms} мс)");
        let _ = std::io::stdout().flush();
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
    drain_observed(rx);
    let timeout_secs: u64 = std::env::var("HETOR_SELFTEST_TIMEOUT")
        .ok()
        .and_then(|value| value.parse().ok())
        .filter(|value| *value > 0)
        .unwrap_or(15);
    let started = Instant::now();
    match account
        .tg
        .send_text(peer, command.to_string(), None, false)
        .await
    {
        Ok(sent) => {
            to_delete.push(sent.id());
            // Messages in Saved Messages may come back with `out=false`, so match by
            // text and make sure it is not the command message itself.
            match wait_match(rx, Duration::from_secs(timeout_secs), |msg| {
                (msg.id != sent.id() || msg.edited) && msg.text.contains(expect)
            })
            .await
            {
                Some(hit) => {
                    to_delete.push(hit.id);
                    report.add(
                        command,
                        true,
                        started.elapsed().as_millis(),
                        format!(
                            "«{}…»{}",
                            truncate(&hit.text.replace('\n', " "), 60),
                            if hit.rich {
                                format!(" [rich, {} btn]", hit.buttons.len())
                            } else {
                                String::new()
                            }
                        ),
                    );
                }
                None => report.add(
                    command,
                    false,
                    started.elapsed().as_millis(),
                    format!("нет ответа с «{expect}» за {timeout_secs} с"),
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

    hetor_app::inline_ui::start(Arc::clone(&account)).await;

    let peer = account.tg.self_peer().await?;
    let mut stream = account.tg.stream_updates(updates).await?;
    let (tx, mut rx) = mpsc::unbounded_channel::<ObservedMessage>();

    let loop_account = Arc::clone(&account);
    let loop_task = tokio::spawn(async move {
        loop {
            match stream.next().await {
                Ok(update) => {
                    if let Some(observed) = observe_update(&update) {
                        tracing::debug!(
                            "selftest observed: id={} edited={} out={} text={:?}",
                            observed.id,
                            observed.edited,
                            observed.outgoing,
                            truncate(&observed.text, 80)
                        );
                        let _ = tx.send(observed);
                    } else {
                        tracing::debug!("selftest: non-message update received");
                    }
                    if let Err(err) = hetor_app::worker::handle_update(&loop_account, update).await {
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

    run_command_step(&account, peer, &mut rx, &mut to_delete, &mut report, ".ping", "𝙿𝚒𝚗𝚐").await;
    run_command_step(
        &account,
        peer,
        &mut rx,
        &mut to_delete,
        &mut report,
        ".ubinfo",
        "Что такое Userbot",
    )
    .await;
    // `.info` must edit the originating message in place (photo caption or HTML), not send a new one.
    {
        drain_observed(&mut rx);
        let started = Instant::now();
        match account.tg.send_text(peer, ".info".to_string(), None, false).await {
            Ok(sent) => {
                to_delete.push(sent.id());
                match wait_match(&mut rx, Duration::from_secs(20), |msg| {
                    msg.text.contains("𝙾𝚠𝚗𝚎𝚛")
                        && ((msg.id == sent.id() && msg.edited) || (msg.id != sent.id() && msg.rich))
                })
                .await
                {
                    Some(hit) => report.add(
                        ".info",
                        true,
                        started.elapsed().as_millis(),
                        if hit.id == sent.id() {
                            "сообщение отредактировано на месте".to_string()
                        } else {
                            "rich-панель с баннером отправлена, команда удалена".to_string()
                        },
                    ),
                    None => report.add(
                        ".info",
                        false,
                        started.elapsed().as_millis(),
                        "сообщение .info не отредактировано на месте".to_string(),
                    ),
                }
            }
            Err(err) => report.add(
                ".info",
                false,
                started.elapsed().as_millis(),
                format!("ошибка отправки: {err}"),
            ),
        }
    }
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
    // `.settings` toggles must change the stored flags and survive two clicks (on -> off/off -> on).
    {
        drain_observed(&mut rx);
        match account
            .tg
            .send_text(peer, ".settings".to_string(), None, false)
            .await
        {
            Ok(sent) => {
                to_delete.push(sent.id());
                match wait_match(&mut rx, Duration::from_secs(15), |msg| {
                    msg.rich && msg.id != sent.id() && msg.text.contains("Настройки")
                })
                .await
                {
                    Some(hit) => {
                        to_delete.push(hit.id);
                        let toggles = [
                            ("NoNick", "settings.no_nickname", false),
                            ("Grep", "settings.grep", false),
                            ("InlineLogs", "settings.inlinelogs", true),
                        ];
                        for (label, key, default) in toggles {
                            let button = hit
                                .buttons
                                .iter()
                                .find(|(text, _)| text.contains(label))
                                .cloned();
                            let Some((_, data)) = button else {
                                report.add(
                                    &format!(".settings → {label}"),
                                    false,
                                    0,
                                    "кнопка не найдена".to_string(),
                                );
                                continue;
                            };
                            let initial = stored_bool(&account, key).unwrap_or(default);
                            let mut ok = true;
                            let mut note = "переключатель меняет настройку".to_string();
                            for expected in [!initial, initial] {
                                if account
                                    .tg
                                    .click_rich_button(peer, hit.id, data.clone())
                                    .await
                                    .is_err()
                                {
                                    ok = false;
                                    note = "клик не отправлен".to_string();
                                    break;
                                }
                                if wait_match(&mut rx, Duration::from_secs(10), |msg| {
                                    msg.id == hit.id && msg.edited
                                })
                                .await
                                .is_none()
                                {
                                    ok = false;
                                    note = "панель не обновилась".to_string();
                                    break;
                                }
                                if stored_bool(&account, key) != Some(expected) {
                                    ok = false;
                                    note = format!(
                                        "в store {key}={:?}, ожидалось {expected}",
                                        stored_bool(&account, key)
                                    );
                                    break;
                                }
                            }
                            report.add(&format!(".settings → {label}"), ok, 0, note);
                        }
                    }
                    None => report.add(
                        ".settings → кнопки",
                        false,
                        0,
                        "нет rich-панели .settings".to_string(),
                    ),
                }
            }
            Err(err) => report.add(
                ".settings → кнопки",
                false,
                0,
                format!("ошибка отправки: {err}"),
            ),
        }
    }
    run_command_step(
        &account,
        peer,
        &mut rx,
        &mut to_delete,
        &mut report,
        ".cfg",
        "Выберите раздел",
    )
    .await;
    run_command_step(
        &account,
        peer,
        &mut rx,
        &mut to_delete,
        &mut report,
        ".cfg settings",
        "Выберите параметр для модуля",
    )
    .await;
    // Every `.cfg` module/option supports setting a value and resetting it to the default.
    let cfg_checks: [(&str, &str, &str); 7] = [
        (
            "ai",
            ".cfg ai enabled false && check_malicious false && fix_errors false && model test-model && base_url http://127.0.0.1:9/v1 && api_key sk-test",
            ".cfg ai enabled reset && check_malicious reset && fix_errors reset && model reset && base_url reset && api_key reset",
        ),
        (
            "help",
            ".cfg help show_preview_in_help false",
            ".cfg help show_preview_in_help reset",
        ),
        (
            "info",
            ".cfg info custom_message test {ping} && banner_url https://example.com/b.png && ping_emoji X",
            ".cfg info custom_message reset && banner_url reset && ping_emoji reset",
        ),
        (
            "loader",
            ".cfg loader modules_repo https://example.com/repo && additional_repos https://a.example https://b.example && basic_auth user:pass",
            ".cfg loader modules_repo reset && additional_repos reset && basic_auth reset",
        ),
        (
            "settings",
            ".cfg settings allow_nonstandart_prefixes true && alias_emoji *",
            ".cfg settings allow_nonstandart_prefixes reset && alias_emoji reset",
        ),
        (
            "test",
            ".cfg test custom_message test {ping} && hint hint && ping_emoji X && banner_url https://example.com/p.jpg",
            ".cfg test custom_message reset && hint reset && ping_emoji reset && banner_url reset",
        ),
        (
            "translate",
            ".cfg translate only_text true && provider google",
            ".cfg translate only_text reset && provider reset",
        ),
    ];
    for (module, set_cmd, reset_cmd) in cfg_checks {
        run_command_step(
            &account,
            peer,
            &mut rx,
            &mut to_delete,
            &mut report,
            set_cmd,
            "сохранен",
        )
        .await;
        run_command_step(
            &account,
            peer,
            &mut rx,
            &mut to_delete,
            &mut report,
            reset_cmd,
            "сброшен",
        )
        .await;
        let _ = module;
    }
    // Grep setting: `| grep <text>` must keep only matching lines.
    {
        let previous = stored_bool(&account, "settings.grep");
        if let Ok(mut store) = account.store.lock() {
            let _ = store.set("settings.grep", &true);
            let _ = store.save();
        }
        drain_observed(&mut rx);
        match account
            .tg
            .send_text(peer, ".ping | grep 𝙿𝚒𝚗𝚐".to_string(), None, false)
            .await
        {
            Ok(sent) => {
                to_delete.push(sent.id());
                match wait_match(&mut rx, Duration::from_secs(15), |msg| {
                    (msg.id != sent.id() || msg.edited)
                        && msg.text.contains("𝙿𝚒𝚗𝚐")
                        && !msg.text.contains("Аптайм")
                })
                .await
                {
                    Some(hit) => {
                        to_delete.push(hit.id);
                        report.add(
                            ".ping | grep 𝙿𝚒𝚗𝚐",
                            true,
                            0,
                            format!("«{}…»", truncate(&hit.text.replace('\n', " "), 60)),
                        );
                    }
                    None => report.add(
                        ".ping | grep 𝙿𝚒𝚗𝚐",
                        false,
                        0,
                        "фильтр не применился".to_string(),
                    ),
                }
            }
            Err(err) => report.add(
                ".ping | grep 𝙿𝚒𝚗𝚐",
                false,
                0,
                format!("ошибка отправки: {err}"),
            ),
        }
        if let Ok(mut store) = account.store.lock() {
            match previous {
                Some(value) => {
                    let _ = store.set("settings.grep", &value);
                }
                None => {
                    store.remove("settings.grep");
                }
            }
            let _ = store.save();
        }
    }
    run_command_step(
        &account,
        peer,
        &mut rx,
        &mut to_delete,
        &mut report,
        ".help",
        "Модулей",
    )
    .await;
    run_command_step(
        &account,
        peer,
        &mut rx,
        &mut to_delete,
        &mut report,
        ".help -f",
        "Модулей",
    )
    .await;
    run_command_step(
        &account,
        peer,
        &mut rx,
        &mut to_delete,
        &mut report,
        ".help -c",
        "Встроенные модули",
    )
    .await;
    run_command_step(
        &account,
        peer,
        &mut rx,
        &mut to_delete,
        &mut report,
        ".help -l",
        "Модули",
    )
    .await;
    run_command_step(
        &account,
        peer,
        &mut rx,
        &mut to_delete,
        &mut report,
        ".logs",
        "Укажите уровень логов",
    )
    .await;
    run_command_step(
        &account,
        peer,
        &mut rx,
        &mut to_delete,
        &mut report,
        ".logs info",
        "будьте осторожны",
    )
    .await;
    run_command_step(
        &account,
        peer,
        &mut rx,
        &mut to_delete,
        &mut report,
        ".logs error",
        "Нет логов",
    )
    .await;
    run_command_step(
        &account,
        peer,
        &mut rx,
        &mut to_delete,
        &mut report,
        ".clearlogs",
        "Логи очищены",
    )
    .await;
    run_command_step(
        &account,
        peer,
        &mut rx,
        &mut to_delete,
        &mut report,
        ".cfg settings allow_nonstandart_prefixes true",
        "сохранен",
    )
    .await;
    run_command_step(
        &account,
        peer,
        &mut rx,
        &mut to_delete,
        &mut report,
        ".ping",
        "𝙿𝚒𝚗𝚐",
    )
    .await;
    tracing::error!("selftest error: sample failure");
    run_command_step(
        &account,
        peer,
        &mut rx,
        &mut to_delete,
        &mut report,
        ".logs debug -f",
        "Логи hetor",
    )
    .await;
    run_command_step(
        &account,
        peer,
        &mut rx,
        &mut to_delete,
        &mut report,
        ".cfg settings allow_nonstandart_prefixes false",
        "сохранен",
    )
    .await;
    {
        let previous_check = account
            .store
            .lock()
            .ok()
            .and_then(|store| store.get::<bool>("ai.check_malicious"));
        if let Ok(mut store) = account.store.lock() {
            let _ = store.set("ai.check_malicious", &false);
            let _ = store.save();
        }
        let module_path = std::env::temp_dir().join("hetor-selftest-module.py");
        let source = "# meta developer: @hetormod\n# meta banner: https://example.com/banner.png\nfrom .. import loader, utils\nfrom herokutl.tl.types import DocumentAttributeFilename\n\n__version__ = (1, 2, 3)\n\n@loader.tds\nclass SelftestMod(loader.Module):\n    \"\"\"Selftest module description\"\"\"\n    strings = {\"name\": \"SelftestMod\"}\n\n    @loader.command(ru_doc=\"selftest command\")\n    async def stcmd(self, message):\n        \"\"\"Selftest command doc\"\"\"\n        attr = DocumentAttributeFilename(file_name=\"selftest.py\")\n        await utils.answer(message, f\"selftest ok: {attr.file_name}\")\n";
        let _ = std::fs::write(&module_path, source);
        drain_observed(&mut rx);
        match account.tg.send_document(peer, &module_path, None, None).await {
            Ok(file_msg) => {
                to_delete.push(file_msg.id());
                match account
                    .tg
                    .send_text(peer, ".lm".to_string(), Some(file_msg.id()), false)
                    .await
                {
                    Ok(cmd_msg) => {
                        to_delete.push(cmd_msg.id());
                        match wait_match(&mut rx, Duration::from_secs(20), |msg| {
                            (msg.id != cmd_msg.id() || msg.edited)
                                && (msg.text.contains("Selftest module description")
                                    || msg.text.contains("SelftestMod"))
                        })
                        .await
                        {
                            Some(hit) => {
                                to_delete.push(hit.id);
                                let meta_ok = hit.text.contains("v1.2.3")
                                    && hit.text.contains("hetormod")
                                    && (hit.text.contains("banner.png") || hit.text.contains("Баннер"));
                                report.add(
                                    ".lm",
                                    true,
                                    0,
                                    format!(
                                        "«{}…»{}",
                                        truncate(&hit.text.replace('\n', " "), 80),
                                        if hit.rich {
                                            format!(" [rich, {} btn]", hit.buttons.len())
                                        } else {
                                            String::new()
                                        }
                                    ),
                                );
                                report.add(
                                    ".lm метаданные",
                                    meta_ok,
                                    0,
                                    if meta_ok {
                                        "версия, разработчик и баннер распознаны".to_string()
                                    } else {
                                        format!("не все поля: «{}»", truncate(&hit.text.replace('\n', " "), 240))
                                    },
                                );
                                drain_observed(&mut rx);
                                if let Ok(help_cmd) =
                                    account.tg.send_text(peer, ".help st".to_string(), None, false).await
                                {
                                    to_delete.push(help_cmd.id());
                                    match wait_match(&mut rx, Duration::from_secs(15), |msg| {
                                        (msg.id != help_cmd.id() || msg.edited)
                                            && (msg.text.contains("selftest command")
                                                || msg.text.contains("SelftestMod"))
                                    })
                                    .await
                                    {
                                        Some(found) => {
                                            to_delete.push(found.id);
                                            report.add(
                                                ".help st (загруженный модуль)",
                                                true,
                                                0,
                                                format!("«{}…»", truncate(&found.text.replace('\n', " "), 80)),
                                            );
                                        }
                                        None => report.add(
                                            ".help st (загруженный модуль)",
                                            false,
                                            0,
                                            "команда загруженного модуля не найдена".to_string(),
                                        ),
                                    }
                                }
                            }
                            None => report.add(".lm", false, 0, "нет ответа после .lm".to_string()),
                        }
                    }
                    Err(err) => report.add(".lm", false, 0, err.to_string()),
                }
            }
            Err(err) => report.add(".lm", false, 0, err.to_string()),
        }
        let modules_dir = paths.root.join("heroku_modules");
        let _ = std::fs::remove_file(modules_dir.join("hetor-selftest-module.py"));
        let _ = std::fs::remove_file(modules_dir.join("unloaded").join("hetor-selftest-module.py"));
        let _ = std::fs::remove_file(&module_path);
        if let Ok(mut store) = account.store.lock() {
            match previous_check {
                Some(value) => {
                    let _ = store.set("ai.check_malicious", &value);
                }
                None => {
                    store.remove("ai.check_malicious");
                }
            }
            let _ = store.save();
        }
    }
    run_command_step(
        &account,
        peer,
        &mut rx,
        &mut to_delete,
        &mut report,
        ".help test",
        "Проверяет скорость отклика",
    )
    .await;

    // Rich button callback: open the Test module card from the `.help` home panel.
    {
        drain_observed(&mut rx);
        let started = Instant::now();
        match account
            .tg
            .send_text(peer, ".help".to_string(), None, false)
            .await
        {
            Ok(sent) => {
                to_delete.push(sent.id());
                match wait_match(&mut rx, Duration::from_secs(15), |msg| {
                    msg.rich && msg.text.contains("Модулей") && msg.id != sent.id()
                })
                .await
                {
                    Some(hit) => {
                        to_delete.push(hit.id);
                        let button = hit
                            .buttons
                            .iter()
                            .find(|(label, _)| {
                                let lower = label.to_lowercase();
                                lower.contains("test") || lower.contains("пинг")
                            })
                            .cloned();
                        match button {
                            Some((label, data)) => {
                                match account.tg.click_rich_button(peer, hit.id, data).await {
                                    Ok(()) => {
                                        match wait_match(&mut rx, Duration::from_secs(10), |msg| {
                                            msg.id == hit.id
                                                && msg.edited
                                                && msg.text.contains("Операции, связанные с самотестированием")
                                        })
                                        .await
                                        {
                                            Some(edited) => report.add(
                                                ".help → кнопка test",
                                                true,
                                                started.elapsed().as_millis(),
                                                format!(
                                                    "«{}» [rich, {} btn]",
                                                    truncate(&edited.text.replace('\n', " "), 50),
                                                    edited.buttons.len()
                                                ),
                                            ),
                                            None => report.add(
                                                ".help → кнопка test",
                                                false,
                                                started.elapsed().as_millis(),
                                                format!("панель не обновилась после клика по «{label}»"),
                                            ),
                                        }
                                    }
                                    Err(err) => report.add(
                                        ".help → кнопка test",
                                        false,
                                        started.elapsed().as_millis(),
                                        format!("клик не отправлен: {err}"),
                                    ),
                                }
                            }
                            None => report.add(
                                ".help → кнопка test",
                                false,
                                started.elapsed().as_millis(),
                                "в rich-сообщении нет кнопки test".to_string(),
                            ),
                        }
                    }
                    None => report.add(
                        ".help → кнопка test",
                        false,
                        started.elapsed().as_millis(),
                        "нет rich-панели .help".to_string(),
                    ),
                }
            }
            Err(err) => report.add(
                ".help → кнопка test",
                false,
                started.elapsed().as_millis(),
                format!("ошибка отправки: {err}"),
            ),
        }
    }
    // Built-in modules can be disabled and enabled again.
    run_command_step(
        &account,
        peer,
        &mut rx,
        &mut to_delete,
        &mut report,
        ".togglemod test",
        "отключён",
    )
    .await;
    {
        drain_observed(&mut rx);
        let started = Instant::now();
        match account.tg.send_text(peer, ".ping".to_string(), None, false).await {
            Ok(sent) => {
                to_delete.push(sent.id());
                let replied = tokio::time::timeout(Duration::from_millis(2500), async {
                    loop {
                        match rx.recv().await {
                            Some(message) if message.text.contains("𝙿𝚒𝚗𝚐") => return true,
                            Some(_) => continue,
                            None => return false,
                        }
                    }
                })
                .await
                .unwrap_or(false);
                report.add(
                    ".togglemod test — .ping молчит",
                    !replied,
                    started.elapsed().as_millis(),
                    if replied {
                        "отключённый модуль всё равно ответил".to_string()
                    } else {
                        "отключённый модуль не реагирует".to_string()
                    },
                );
            }
            Err(err) => report.add(
                ".togglemod test — .ping молчит",
                false,
                started.elapsed().as_millis(),
                format!("ошибка отправки: {err}"),
            ),
        }
    }
    run_command_step(
        &account,
        peer,
        &mut rx,
        &mut to_delete,
        &mut report,
        ".togglemod test",
        "включён",
    )
    .await;

    run_command_step(
        &account,
        peer,
        &mut rx,
        &mut to_delete,
        &mut report,
        ".setlang en",
        "Language saved",
    )
    .await;
    run_command_step(&account, peer, &mut rx, &mut to_delete, &mut report, ".ping", "𝙿𝚒𝚗𝚐").await;
    run_command_step(
        &account,
        peer,
        &mut rx,
        &mut to_delete,
        &mut report,
        ".setlang ru",
        "Язык сохранён",
    )
    .await;

    // Layout-agnostic prefix: ".ping" typed on the Russian layout ("юзштп") is understood.
    run_command_step(&account, peer, &mut rx, &mut to_delete, &mut report, "юзштп", "𝙿𝚒𝚗𝚐").await;

    // Double-prefix escape: "..ping" is edited to ".ping" and must not run.
    {
        drain_observed(&mut rx);
        let started = Instant::now();
        match account.tg.send_text(peer, "..ping".to_string(), None, false).await {
            Ok(sent) => {
                to_delete.push(sent.id());
                let edited = wait_match(&mut rx, Duration::from_secs(10), |msg| {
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
                                Some(message) if message.text.contains("𝙿𝚒𝚗𝚐") => return true,
                                Some(_) => continue,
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
        let leftovers = cleanup_leftover_artifacts(&account, peer).await;
        println!(
            "Удалено тестовых сообщений: {} (+ старые артефакты: {leftovers})",
            to_delete.len()
        );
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
