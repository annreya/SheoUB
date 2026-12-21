# hetor

Модульный Telegram-юзербот, написанный на Rust. Весь интерфейс построен на **Rich Messages**:
заголовки, таблицы, чек-листы, сворачиваемые блоки, цитаты и кнопки прямо в теле сообщения.
Отправка идёт через MTProto (слой 237, `InputRichMessageHTML`), для старых клиентов
предусмотрен текстовый fallback.

> Репозиторий: <https://github.com/annreya/hetor>

## Возможности

- **Rich-интерфейс везде**: `hetor-ui` собирает страницы из блоков и рендерит их в Rich HTML
  (с экранированием пользовательских данных и текстовым фолбэком).
- **Модульная система**: 17 встроенных модулей (`help`, `ping`, `info`, `settings`, `lang`,
  `loader`, `security`, `backup`, `config`, `accounts`, `translate`, `ratelimit`, `calc`,
  `plugins`, `quickstart`, `updater`, `inline`).
- **Кастомизация**: префикс, язык, знак бренда, подпункты списков и иконки меняются под каждый
  аккаунт через `set <ключ> <значение>`; глобальные настройки — в `config.toml`.
- **Два языка**: русский и английский (`lang ru` / `lang en`).
- **Мультиаккаунт**: каждый аккаунт — отдельная сессия SQLite, отдельное хранилище и отдельные
  настройки; все аккаунты работают параллельно в одном процессе.
- **Инлайн-бот**: если токена нет и включено `inline_bot.auto_create`, hetor сам создаёт бота
  через @BotFather и сохраняет токен. Свой токен можно задать вручную.
- **WASM-плагины (опционально)**: встроенный рантайм `hetor-plugins` (wasmi) запускает `.wasm`-плагины
  в песочнице без доступа к диску и сети; `plugins.enabled = true` включает, а `read_store`/`send_message`
  выдаются вручную через `.plugin grant`. ABI — см. `crates/hetor-plugins/src/lib.rs`.
- **Безопасность по умолчанию**: нет `eval`/`terminal`/загрузки Python-модулей из чата,
  права команд — owner/sudo, секреты не пишутся в логи, файлы создаются с правами `0600/0700`,
  запись — атомарная.
- **Docker**: готовый `Dockerfile` и `docker-compose.yml` для сервера.

## Быстрый старт (локально)

Требуется Rust 1.85+ (edition 2024).

```bash
cargo build --release
./target/release/hetor login --phone +79001234567   # код и 2FA — интерактивно
./target/release/hetor run
```

`hetor login` попросит код подтверждения и, если включена 2FA, пароль (ввод скрыт).
Сессия сохраняется в `accounts/<user_id>/session.session`.

Если уже есть готовая сессия Telegram (StringSession из Telethon-ботов), её можно импортировать:

```bash
hetor import-session "/path/to/phone.session"     # файл со строкой StringSession
hetor selftest                                     # живая самопроверка команд в «Избранном»
```

`hetor selftest` по очереди отправляет `.ping`, `.calc`, `.id`, `.info`, `.settings`, `.modules`,
`.help`, переключение языка, префикс в русской раскладке и экранирование `..команда`,
проверяет ответы и удаляет тестовые сообщения (`--keep` — не удалять).

## Запуск в Docker на сервере

```bash
cp .env.example .env   # заполни HETOR_API_ID и HETOR_API_HASH
docker compose build
docker compose run --rm hetor login --phone +79001234567
docker compose up -d
docker compose logs -f
```

Данные лежат в `./data` (монтируется в `/data`): `config.toml`, `accounts/`, `backups/`,
`plugins/`. Каталог `./plugins` пробрасывается в `/data/plugins`.

### Переменные окружения

| Переменная | Назначение |
|---|---|
| `HETOR_DATA_DIR` | Каталог данных (в Docker — `/data`) |
| `HETOR_API_ID`, `HETOR_API_HASH` | API-данные Telegram с <https://my.telegram.org/apps> |
| `HETOR_PREFIX` | Префикс команд (по умолчанию `.`) |
| `HETOR_LANG` | Язык интерфейса: `ru` или `en` |
| `HETOR_LOG_LEVEL` | `error`, `warn`, `info`, `debug`, `trace` |
| `HETOR_INLINE_BOT_TOKEN` | Токен инлайн-бота, если не хочешь автосоздание |
| `HETOR_PROXY_URL` | SOCKS5-прокси для подключения к Telegram, например `socks5://127.0.0.1:1080` (также ключ `proxy_url` в `config.toml`) |

## Команды

По умолчанию префикс — `.`. Команды отправляются из-под аккаунта юзербота (или sudo-пользователем,
если команда разрешена для sudo).

| Команда | Что делает |
|---|---|
| `.help [команда]` | справка по всем модулям или по одной команде |
| `.ping` | проверка отклика |
| `.info` / `.id` | информация о системе / ID чата, отправителя, сообщения |
| `.settings` / `.set <ключ> <значение>` | настройки аккаунта и темы |
| `.lang [ru\|en]` | язык интерфейса |
| `.modules` / `.module <имя> <enable\|disable>` | управление модулями |
| `.sudo [add\|del] <id>` | список sudo и управление доступом |
| `.backup` | сохранить копию конфига и хранилища в `backups/` |
| `.config [set <ключ> <значение>]` | глобальный конфиг |
| `.accounts` | список аккаунтов |
| `.translate <язык> <текст>` (`.tr`) | перевод средствами Telegram |
| `.ratelimit [мс]` | задержка перед отправкой сообщений |
| `.calc <выражение>` | безопасный калькулятор (без eval) |
| `.plugins` / `.plugin <grant\|revoke> <плагин> <право>` | WASM-плагины и их права |
| `.plug <плагин> [аргументы]` | запустить WASM-плагин (нужно `plugins.enabled = true`) |
| `.start` | приветствие и быстрый старт |
| `.update` | версия и инструкция по обновлению |
| `.inline` | состояние инлайн-бота |

### Синтаксис командного диспетчера

- Префикс по умолчанию — `.`; если набрать префикс в русской раскладке (`юhelp`), он распознаётся.
- `команда@me` выполняется только для исходящих сообщений; `команда@свой_username` — для любых.
- Исходящее сообщение с двойным префиксом перед известной командой (`..help`) редактируется
  в `.help` и не выполняется — способ отправить команду как текст.
- Отредактированное сообщение с командой запускает команду (кроме правок, сделанных самим hetor).
- `.help <модуль>` показывает команды конкретного модуля.

## Конфигурация

`config.toml` создаётся автоматически при первом запуске:

```toml
api_id = 123456
api_hash = "…"
prefix = "."
language = "ru"
log_level = "info"

[inline_bot]
auto_create = true
token = "…"          # заполнится после автосоздания или задай вручную
username = "…"

[plugins]
enabled = false
default_grants = []
max_memory_mb = 16

[theme]
brand = ""
sub_bullet = ""

[theme.icons]
ok = ""
err = ""
info = ""
warn = ""
bullet = "•"
arrow = ""
command = ""
module = ""
star = ""
clock = ""
user = ""
```

## Структура проекта

```
crates/
  hetor-core/   конфиг, хранилище, i18n (ru/en), темы, права, утилиты
  hetor-tl/     grammers (MTProto, слой 237): сессии, вход, rich-отправка/редактирование
  hetor-ui/     конструктор rich-страниц (блоки  Rich HTML + текстовый fallback)
  hetor-plugins/ WASM-рантайм плагинов (wasmi, права через гранты)
  hetor-app/    реестр модулей, рантайм аккаунта, диспетчер, BotFather-автосоздание, модули
  hetor/        бинарник CLI (run / login / accounts)
```

## WASM-плагины

Плагины по умолчанию выключены. Включение и выдача прав:

```text
.config set plugins.enabled true
.plugin grant hello send_message
.plugin grant hello read_store
.plug hello привет
```

Плагин — это файл `plugins/<имя>.wasm` (в Docker — `./plugins/<имя>.wasm`). Он исполняется
интерпретатором `wasmi` в песочнице: доступа к диску, сети и Telegram-клиенту у него нет.
Экспорты плагина: `memory`, `hetor_alloc(len) -> ptr`, `handle(ptr, len) -> i32`.
Хост-импорты (`env`): `log(ptr, len)`, `send_message(ptr, len) -> i32` (грант `send_message`),
`store_get(key_ptr, key_len, out_ptr, out_cap) -> i32` (грант `read_store`).
Подробный ABI и пример WAT — в `crates/hetor-plugins/src/lib.rs` и `examples/plugins/hello.wat`.

## Безопасность

- Права команд: `owner` (сам аккаунт), `sudo` (доверенные ID из `security.sudo`), `everyone`.
  Команды по умолчанию доступны только владельцу.
- Нет исполнения произвольного кода из чата (`eval`, `terminal`, загрузка модулей из сети
  отсутствуют намеренно).
- В rich-рендере всё пользовательское содержимое экранируется.
- Файлы конфигурации, сессии и хранилища создаются с правами только для владельца (Unix).
- Резервные копии содержат секреты — храни их в защищённом месте.

## Лицензия

AGPL-3.0-or-later. Полный текст — в файле [LICENSE](LICENSE).

