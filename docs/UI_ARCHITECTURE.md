# Standalone UI Architecture

**Статус:** normative product/UI target

## 1. Форма Приложения

Основной интерфейс является responsive web application. Он полностью покрывает
standalone administration и работу пользователя. Установка нужна только на
Windows-компьютере, где будет запускаться Camoufox: небольшой Profile Bridge
регистрирует custom protocol и открывает browser как отдельное окно.

React SPA и browser-facing Rust API публикуются одним Cloudflare Workers Static
Assets deployment на одном origin и защищаются Cloudflare Access. Device-bound
Bridge routes используют отдельную Worker policy. UI не хранит пароль, Access
token, R2 credentials или mailbox message bodies в Web Storage.

Мобильный web UI поддерживает каталог, clients, users/access, history, mailbox и audit.
Кнопка запуска Camoufox доступна только при совместимом enrolled desktop device.

## 2. Information Architecture

| Route | Назначение | Доступ |
|---|---|---|
| `/` | dashboard, failures, dirty sessions, recent activity | member projection |
| `/profiles` | поиск/фильтры/статусы профилей | granted profiles |
| `/profiles/:profileId` | overview, session, generations, client, access, certification, mailbox, audit | profile grant/owner |
| `/clients` | клиентский каталог | client grants/owner |
| `/clients/:clientId` | card, contact points, mail search/body, profiles, activity, access | client grant/owner + mailbox policy |
| `/users` | поиск сотрудников, invitations, memberships and grants | owner only |
| `/mailboxes` | bindings, jobs, provider state and technical administration | permitted bindings/owner |
| `/sessions` | active/stuck/dirty sessions | own sessions/owner all |
| `/certification` | runtime lanes, drift and evidence summaries | viewer/owner |
| `/devices` | infrastructure: enrolled devices, versions and revocation | own devices/owner all |
| `/audit` | security/business audit explorer | owner only |
| `/settings` | tenant policy, retention and release channel | owner only |

Маршрут не является authorization boundary. Worker всегда повторно проверяет
membership/grant; недоступный и чужой resource возвращаются одинаково.

Primary business navigation prioritizes Clients / Profiles / Users. Devices remains an
infrastructure/admin area rather than a primary business object.

## 3. Основные Экраны

### Profile Catalog

- компактный серверный каталог: `профиль · доступное имя клиента · состояние · Open`; имя профиля открывает детали;
  поиск, статус (включая удалённые) и cursor pagination выполняет Worker до выдачи страницы, строго внутри Profile ACL;
- имя назначенного клиента возвращается отдельно от Profile grant только после независимой активной Client membership/grant
  проверки. При отсутствии прав UI отображает нейтральное «Restricted client» и не раскрывает имя;
- на карточке клиента связанные профили идут прежде контактов и истории; создание и привязка доступны
  в раскрываемых формах, поиск существующего профиля использует тот же серверный каталог, а технические идентификаторы не входят в повседневный путь;
- карточка профиля читает связанного клиента по его идентификатору через существующую авторизованную Client projection, не через первую страницу списка;
- все три экрана используют один синхронный native Open action; состояние интерфейса не подтверждает BrowserReady или Save;
- при возврате из карточки остаются поиск и фильтр списка текущей организации;
  после ошибки первого чтения карточку можно загрузить повторно;
- «Save status on this computer» открывает штатный диалог ProfileBridge.
  Подтверждение повтора Sync доступно в диалоге только для свободной копии
  с несохранёнными данными;
- поиск имени использует штатный SQLite `lower`/`instr`: ASCII без учёта регистра, для остальных символов регистр значим до внедрения отдельного проверенного Unicode-решения;
- client, assignee, lifecycle, cloud, certification, mailbox and runtime filters;
- явные состояния `READY`, `IN_USE`, `DIRTY_LOCAL`, `SYNCING`, `QUARANTINED`;
- primary action зависит от capability/state, но reason недоступности объясняется;
- `Open requested` подтверждает только передачу `profilebridge://` обработчику ОС, не BrowserReady и
  не факт принятия команды установленным Bridge; браузерная сессия и облачный Commit подтверждаются
  только своими существующими владельцами;
- каталог, строка профиля клиента и детали используют одинаковые сообщения о состоянии: последняя
  доступная облачная копия, последнее успешное чтение и подтверждённое новое сохранение — разные факты;
  изменение `READY`, metadataVersion или active generation само по себе не доказывает Save этого запуска;
- только выбранные для наблюдения профили могут выполнять ограниченное чтение статуса; открытие
  каталога не создаёт таймер на каждый профиль и не вызывает повторно локальный Open;
- никакой email или secret не используется в route/key.

### Profile Detail

- `Overview`: client assignment, runtime, last sync and owner-safe actions;
- `Session`: active actor/device, heartbeat, idle deadline, `Save & Close`;
- `Generations`: immutable history, verification and owner rollback workflow;
- `Access`: grants and high-impact warning для operator permission;
- `Certification`: exact runtime/policy, expiry, drift and sanitized evidence;
- `Mailbox`: binding/check status без показа secret;
- `Audit`: resource-scoped event projection.

### Client Detail

- structured card and governed contact points;
- клиент и назначенные профили доступны сразу, а технические идентификаторы, выдача доступа, merge
  и архивирование не загромождают ежедневные действия;
- Create client раскрывает форму и переводит фокус к имени одним действием, включая прямой URL;
- Add contact принимает тип и значение, генерирует технический contact ID внутри команды; обновление
  и архивирование выбирают существующую запись, не требуют ручного ввода ID;
- Create-and-attach недоступен для `ARCHIVED`/`MERGED` клиента; после частичного создания Profile
  повторно используют исходный Profile ID и идемпотентную команду, не создавая второй DRAFT;
- first-class `Mail` tab for searching messages associated with the client;
- search by subject, sender, recipient, body text and date/time filters;
- bounded results with mailbox, subject, sender/recipient, time and snippet;
- selecting a result opens the full authorized message body;
- HTML mail is rendered through a sanitized/sandboxed viewer with remote images/external active content disabled by default;
- message bodies are never persisted in browser storage or copied into telemetry/error reporting;
- assigned profiles without leaking ungranted profile details;
- client grants separately from profile grants;
- assignment history and future CRM `party_ref` sync state;
- archive/merge flow вместо unsafe hard delete.

Mailbox search is client-scoped in the initial product. `/mailboxes` remains the technical
surface for binding/provider/job administration rather than the primary place where users
read correspondence.

### Users & Access

- user/member search and filters are first-class for tenant administration;
- invitation lifecycle and expiry;
- владелец вводит email и получает ссылку для передачи получателю. Worker
  сохраняет привязанное к организации и приглашению подтверждение, а при
  принятии сверяет подтверждённый Cloudflare Access email. Получателю не нужны
  Actor ID, Identity ID или версия организации. Старые приглашения без
  серверного подтверждения выпускаются заново. Политика допуска Cloudflare
  Access управляется отдельно;
- единственный active owner и explicit owner-transfer ceremony;
- grants grouped by user и resource;
- revoke preview показывает affected active sessions;
- confirmation требует reason, а результат отображает audit reference.

### Devices

- technical list/filter by device ID/name/status/version;
- revoke/disable and infrastructure diagnostics;
- device search is available inside this admin surface but is secondary to Users & Access in product navigation.

## 4. Критические UX-Потоки

### First Run

1. Пользователь входит через Cloudflare Access approved IdP или email OTP и выбирает организацию.
2. На новом Windows открывает в приложении `Devices` → `Install or update for Windows`.
   Единственный active-membership-protected read возвращает ссылку на установщик **развёрнутого**
   Release Set из уже проверенного target authorization observation; отсутствующее наблюдение — отказ,
   без fallback на `latest` или новый `main`. Первые установщики предназначены только для staging.
3. Существующий per-user мастер устанавливает Bridge и проверенный browser runtime, регистрирует
   `profilebridge://` и возвращает в приложение. Начальный установщик не имеет подтверждённого
   Windows-издателя: возможны предупреждение или блокировка ОС. Пользователь не импортирует
   сертификаты, не меняет настройки безопасности и не запускает отдельные команды.
4. `Connect this computer` запускает существующий CNG pairing. Cloudflare подтверждает человека,
   backend проверяет proof владения локальным ключом и подтверждает ACTIVE регистрацию.
   Установка и browser callback сами по себе не означают регистрацию или runtime readiness.
5. Следующие открытия используют существующую CNG device session без повторного обычного входа.
   Отзыв доступа/устройства и истечение полномочий продолжают проверяться backend.

Обычный путь: установить один раз → подключить один раз → `Profiles` → `Open browser`.
Повторный `Connect this computer` при сохранённой привязке к той же организации возвращает
существующий device ID в тот же экран серверной проверки регистрации, не создавая новый ключ
или pairing. Привязка к другой организации или повреждённый файл не перезаписываются.
Наличие локальной привязки и browser callback не доказывают ACTIVE-доступ: его проверяет сервер
для текущего пользователя. Первый запуск автоматически готовит и сохраняет поколение; пользователь
не регистрирует поколения вручную. Windows CI проверяет эту цепочку с манифестом, созданным
штатным упаковщиком runtime, а не с отдельно сконструированной заменой его формата.

Тот же установщик обновляет существующую установку до более новой подписанной версии, сохраняя
подключение компьютера, ключ и профили. Ссылка установки/обновления остаётся доступной и на экране
подтверждения подключённого компьютера; скачивание не запускает повторное подключение.
Он использует существующие проверку доставки, блокировку активных профилей и журнал активации.
Более новая проверенная доставка может заменить неподтверждённый
runtime, включая прерванную проверку, только при подтверждённом отсутствии writer через существующий
exclusive guard. Предыдущая неподтверждённая версия не становится резервной исправной. Повтор той же
неуспешной версии не сбрасывает health; незавершённая передача процесса требует штатного восстановления.
Допуск установщика учитывает точную проверенную целевую версию как при подготовке, так и при
активации: прерванная проверка старой версии не блокирует установку более новой. Допуск не
объявляет старую или новую версию исправной; runtime health подтверждается своим обычным путём.

### Create Profile

1. Выбрать или создать client.
2. Выбрать approved runtime/network policy.
3. Создать profile metadata и initial assignment.
4. Запустить one-time launch intent.
5. Пользователь проходит browser authorization.
6. После close UI показывает `DRAINING -> SYNCING -> READY` или recoverable error.

### Open Existing Profile

1. CRM проверяет доступность Open по подтверждённой серверной проекции, сохраняя user gesture.
2. Custom URI передаёт локальный Open; UI отмечает только запрос, а не несуществующий BrowserReady ACK.
3. После возвращения в видимую вкладку и во время короткого активного наблюдения UI перечитывает
   существующую серверную проекцию выбранного профиля. Ручная проверка остаётся доступной.
4. `Cloud copy available` подтверждает наличие прежней копии; `New cloud copy confirmed` возможно
   только при серверном доказательстве именно нового сохранения, а не при смене имени, времени чтения
   или активации прежнего поколения.
5. Неизвестный результат, offline или истёкшее ожидание оставляют прежнее достоверное состояние,
   показывают причину и предлагают Check status / Copy diagnostics; HTTP polling не повторяет Open.

### Search Client Mail

1. Пользователь открывает client card и вкладку `Mail`.
2. UI отправляет client-scoped query; server сначала проверяет tenant/membership/grants.
3. Результаты показывают только сообщения из mailbox bindings, разрешённых для этого клиента/пользователя.
4. Пользователь выбирает письмо.
5. UI отдельно загружает full message detail/body по opaque message reference.
6. Body отображается только в viewer и не сохраняется в Web Storage/telemetry.
7. `AUTH_REQUIRED`, offline/browser-lane pending и provider failure отображаются явно, а не как ложный пустой результат.

### Forgotten Window И Offline

- Bridge показывает native idle warning независимо от web page;
- web UI показывает countdown и owner-safe drain action;
- offline close сохраняет `DIRTY_LOCAL`, запрещает eviction и объясняет retry;
- пользователь никогда не получает ложный `Saved`, пока remote generation не
  подтвержден.

## 5. Frontend Layers

```text
frontend/src/
  app/                 # bootstrap, router, providers, app shell
  routes/              # route composition, no business rules
  features/
    profiles/
    clients/
    access/
    devices/
    sessions/
    certification/
    mailboxes/
    audit/
    search/
  entities/            # generated DTO projections and pure display helpers
  shared/
    api/                # generated client, problem-code mapping
    ui/                 # design primitives
    forms/              # validation adapters
    observability/      # correlation and safe diagnostics
```

Feature не импортирует sibling feature internals. Общая бизнес-модель не
дублируется вручную: DTO/enums генерируются из OpenAPI. Domain decisions всегда
выполняет Rust Worker/domain core.

Этот запрет является CI-инвариантом, а не только соглашением: feature boundary
checker/ESLint rule должен падать при прямом импорте internals соседней feature.
Общая композиция проходит только через `entities`, `shared`, app/routes или явно
опубликованный feature API.

## 6. State Management

- TanStack Query владеет remote state, invalidation and bounded retry;
- TanStack Router владеет URL, filters and navigation state;
- component/form state остается локальным;
- mailbox message body существует в query/detail cache только в объёме, необходимом для текущего authorized view, и не переносится в persistent browser storage;
- активная session progress приходит через Worker polling, позже SSE/WebSocket according to accepted realtime plan;
- глобальный mutable business store запрещен;
- optimistic UI допускается только для обратимых display mutations, но не для
  grants, generation activation, session close или deletion.

## 7. Design И Accessibility

- визуальный язык наследует будущий CRM shell, но standalone build остается
  полноценным;
- статус не кодируется только цветом;
- keyboard navigation, focus restoration, labels and live regions обязательны;
- destructive/high-impact actions имеют consequence preview и typed reason;
- responsive tables переходят в cards без потери critical status/action;
- PII скрывается в notifications, screenshots, telemetry and support bundles, но authorized product views (client contact/message body) показывают данные, необходимые пользователю;
- mailbox HTML viewer не исполняет uncontrolled scripts/active content и не загружает remote tracking images по умолчанию;
- loading skeleton не маскирует authorization or sync failure.

## 8. UI Test Gates

- component tests для state/error/permission projections;
- MSW/contract fixtures генерируются из API schema;
- Playwright E2E для owner/member and revoked access;
- client-mail search E2E: subject/sender/body query -> result -> full body;
- negative E2E: ungranted/foreign client/message reference cannot disclose result/body;
- mailbox body is absent from telemetry/error snapshots and persistent Web Storage;
- sanitized/sandboxed HTML-message rendering tests;
- frontend feature-boundary CI test + deliberately forbidden sibling-import fixture;
- accessibility scan плюс keyboard-only critical flows;
- responsive desktop/mobile smoke;
- custom URI flow с fake Bridge adapter в CI и Windows-native acceptance lane;
- forbidden-action test доказывает Worker rejection даже при вручную вызванном
  endpoint;
- no-secret/no-PII snapshot and telemetry scan.

## 9. Standalone UI Definition Of Done

UI готов, когда без CLI можно выполнить login, invitation, user/member search, client CRUD,
client-scoped mailbox message search, full authorized message-body viewing, profile
creation/assignment/grant, Bridge onboarding, open/close/sync, generation history,
certification review, mailbox check, device revoke, audit lookup and recoverable failure
handling. Пустые, loading, offline, auth-required, forbidden, conflict, quarantine и
partial-success states проектируются одновременно с happy path.
