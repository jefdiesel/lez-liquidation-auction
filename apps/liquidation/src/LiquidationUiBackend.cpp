#include "LiquidationUiBackend.h"

#include <QDateTime>
#include <QDir>
#include <QEventLoop>
#include <QFileInfo>
#include <QPointer>
#include <QScopedValueRollback>
#include <QSettings>

#include <algorithm>

#include "LiqNotes.h"
#include "LogosWalletProvider.h"
#include "NonceOrder.h"
#include "OperationFlow.h"
#include "OperationRecords.h"
#include "WalletController.h"
#include "logos_sdk.h"

namespace {

const QString APPLICATION = QStringLiteral("LiquidationUI");
// The module reads blocks for about this long, and answers nothing else meanwhile.
constexpr int SCAN_SECONDS = 2;
// While blocks are left to read, how often the list is brought up to date.
constexpr int LIST_MILLISECONDS = 8000;
constexpr int RECORDS_MILLISECONDS = 2000;
// How many reads may miss a settled transaction before the app stops waiting for one that has it.
constexpr int AWAITED_TRIES = 10;
constexpr int AWAITED_MILLISECONDS = 2000;
// Another node may be a few blocks behind. Not worth a word until the numbers get old.
constexpr qint64 BEHIND_MILLISECONDS = 30000;
constexpr int READ_TIMEOUT_MILLISECONDS = 120000;
// Longer than the module can take for one submission: the reads, one run of the programs, and
// the wallet's own run before it sends.
constexpr int SUBMIT_TIMEOUT_MILLISECONDS = 320000;

const QString BID = QStringLiteral("bid");
const QString LIQUIDATE = QStringLiteral("liquidate");
const QString CLAIM = QStringLiteral("claim");
const QString PREPARE = QStringLiteral("prepare");
const QString MOVE = QStringLiteral("move");
// The ledger's: burn surplus against bad debt, start one of its two auctions, close one.
const QString SETTLE = QStringLiteral("settle");
const QString START = QStringLiteral("start");
const QString CLOSE = QStringLiteral("close");
// What an action is about when that isn't an account of its own.
const QString LEDGER = QStringLiteral("ledger");
// How often in a row the module may not answer about a proof before nobody knows what became of it.
constexpr int PROOF_TRIES = 30;

QString text(const QVariantMap& map, const char* key)
{
    return map.value(QLatin1String(key)).toString();
}

bool isOk(const QVariantMap& result)
{
    return text(result, "status") == QStringLiteral("ok");
}

// Whether nothing went out, or the network's node had it and says that it didn't take it.
QString notDone(const QVariantMap& answer)
{
    return answer.value(QStringLiteral("handedOver")).toBool() ? QStringLiteral("not_taken:") : QStringLiteral("not_sent:");
}

QVariantMap errorResult(const QString& error, const QString& reason = {})
{
    return { { QStringLiteral("status"), QStringLiteral("error") },
             { QStringLiteral("error"), error }, { QStringLiteral("reason"), reason } };
}

// The module's code, or this one's when the call itself failed or came back empty.
QString errorOf(const QVariantMap& result)
{
    const QString error = text(result, "error");
    return isOk(result) ? QString() : error.isEmpty() ? QStringLiteral("backend_error") : error;
}

// "+5", "-5" or "0": how a token balance changed. Amounts are below 2^128, and balances that
// weren't both read give nothing.
QString difference(const QString& before, const QString& after)
{
    const auto parse = [](const QString& digits, unsigned __int128& value) {
        value = 0;
        if (digits.isEmpty() || digits.size() > 39)
            return false;
        for (const QChar digit : digits) {
            if (digit < QLatin1Char('0') || digit > QLatin1Char('9'))
                return false;
            value = value * 10 + unsigned(digit.unicode() - '0');
        }
        return true;
    };
    unsigned __int128 a = 0, b = 0;
    if (!parse(before, a) || !parse(after, b))
        return {};
    unsigned __int128 change = a > b ? a - b : b - a;
    if (change == 0)
        return QStringLiteral("0");
    QString shown;
    for (; change != 0; change /= 10)
        shown.prepend(QChar(ushort('0' + int(change % 10))));
    return shown.prepend(QLatin1Char(a > b ? '-' : '+'));
}

// Whether the first amount is the smaller one.
bool isLess(const QString& a, const QString& b) { return isLarger(b, a); }

QString balanceIn(const QVariantList& holdings, const QString& id)
{
    for (const QVariant& holding : holdings)
        if (text(holding.toMap(), "id") == id)
            return text(holding.toMap(), "balance");
    return {};
}

// The loan, auction or account an action is about. An auction that is to be started is called by
// its kind, "surplus" or "debt": there is one of each at a time.
QString subjectOf(const QString& action, const QVariantMap& question)
{
    return action == SETTLE ? LEDGER
        : text(question, action == LIQUIDATE ? "positionId" : action == PREPARE ? "accountId"
            : action == MOVE ? "toId" : action == START ? "kind" : "auctionId");
}

// The list of holdings a bid at this kind of auction pays with, or is paid to.
QString tokenOf(const QString& kind, bool pays)
{
    if (kind == QStringLiteral("surplus"))
        return pays ? QStringLiteral("protocolTokens") : QStringLiteral("stablecoins");
    if (pays)
        return QStringLiteral("stablecoins");
    return kind == QStringLiteral("debt") ? QStringLiteral("protocolTokens") : QStringLiteral("collateral");
}

// What the module takes for each action. It refuses a request with anything else in it.
QVariantMap moduleRequest(const QVariantMap& request)
{
    static const QHash<QString, QStringList> fields {
        { LIQUIDATE, { QStringLiteral("positionId"), QStringLiteral("rewardToId") } },
        { BID, { QStringLiteral("auctionId"), QStringLiteral("bidderId"), QStringLiteral("pay"),
                 QStringLiteral("minimumCollateral"), QStringLiteral("collateralToId"),
                 QStringLiteral("changeToId"), QStringLiteral("rivalPay") } },
        { CLAIM, { QStringLiteral("auctionId"), QStringLiteral("toId") } },
        { PREPARE, { QStringLiteral("accountId"), QStringLiteral("asset") } },
        { MOVE, { QStringLiteral("fromId"), QStringLiteral("toId"), QStringLiteral("asset"),
                  QStringLiteral("amount") } },
        { SETTLE, {} },
        { START, { QStringLiteral("kind") } },
        { CLOSE, { QStringLiteral("auctionId") } },
    };
    QVariantMap taken;
    for (const QString& field : fields.value(text(request, "action")))
        if (const QString value = request.value(field).toString(); !value.isEmpty())
            taken[field] = value;
    return taken;
}

} // namespace

LiquidationUiBackend::LiquidationUiBackend(QObject* parent)
    : LiquidationUiBackendSimpleSource(parent)
{
}

LiquidationUiBackend::~LiquidationUiBackend() = default;

void LiquidationUiBackend::onContextReady()
{
    m_logos = &modules();
    const QString settings = QSettings(QStringLiteral("Logos"), APPLICATION).fileName();
    // Not in the settings: QSettings quietly drops what it can't read.
    m_notes = std::make_unique<LiqNotes>(
        QFileInfo(settings).absoluteDir().filePath(APPLICATION + QStringLiteral(".transactions")));
    setRecordsFile(QDir::toNativeSeparators(m_notes->file()));

    m_wallet = std::make_unique<LogosWalletProvider>(m_logos);
    m_walletController = std::make_unique<WalletController>(*m_wallet, APPLICATION);
    connect(m_walletController.get(), &WalletController::stateChanged,
            this, &LiquidationUiBackend::syncWalletState);
    m_flow = std::make_unique<OperationFlow>(OperationFlow::Calls {
        [this](const QVariantMap& context) { return signerNonces(context); },
        [this](const QVariantMap& context, const QVariantMap& record) { return m_notes->save(context, record); },
        [this](const QString& kind, QVariantMap& context) { return submit(kind, context); },
        [this](const QString& id) {
            return m_logos->liquidation_module.transactionStatus({ { QStringLiteral("transactionId"), id } });
        },
        {},
        [this](const QVariantMap& context) { return resumeProof(text(context, "proofId")); } });
    m_flow->setParent(this);
    connect(m_flow.get(), &OperationFlow::changed, this, &LiquidationUiBackend::showFlow);
    connect(m_flow.get(), &OperationFlow::settled, this,
            [this](const QString& ownerId, const QVariantMap& nonces) {
        // Included or replaced, the transaction moved its signers' nonces past these.
        if (!nonces.isEmpty()) {
            m_awaited = nonces;
            m_awaitedTries = 0;
            m_settledContext = m_context;
            setBehindId(ownerId);
            setBehindExpired(false);
        }
        m_walletController->refresh();
        refresh();
    });

    m_readTimer.setParent(this);
    m_readTimer.setObjectName(QStringLiteral("read"));
    m_readTimer.setSingleShot(true);
    connect(&m_readTimer, &QTimer::timeout, this, &LiquidationUiBackend::read);
    m_recordsTimer.setParent(this);
    m_recordsTimer.setObjectName(QStringLiteral("records"));
    m_recordsTimer.setInterval(RECORDS_MILLISECONDS);
    m_recordsTimer.setSingleShot(true);
    connect(&m_recordsTimer, &QTimer::timeout, this, &LiquidationUiBackend::readRecords);

    syncWalletState();
    m_walletController->start();
    m_readTimer.start(0);
}

WalletAccountModel* LiquidationUiBackend::accountModel() const
{
    return m_walletController->accountModel();
}

QString LiquidationUiBackend::createAccountPublic() { return m_walletController->createAccount(true); }
// Spelled as in the list of private accounts, where the app looks for it.
QString LiquidationUiBackend::createAccountPrivate()
{
    const QString id = m_walletController->createAccount(false);
    return id.size() == 64 ? m_logos->lez_core.account_id_to_base58(id) : id;
}
void LiquidationUiBackend::refreshAccounts() { m_walletController->refresh(); }
void LiquidationUiBackend::refreshBalances() { m_walletController->refresh(); }
bool LiquidationUiBackend::setFeePayer(QString accountId) { return m_walletController->setFeePayer(accountId); }

QString LiquidationUiBackend::getBalance(QString accountIdHex, bool isPublic)
{
    return m_walletController->balance(accountIdHex, isPublic);
}

QString LiquidationUiBackend::createNewDefault(QString password)
{
    const QPointer<LiquidationUiBackend> guard(this);
    const QString mnemonic = m_walletController->createDefaultWallet(password);
    if (!guard)
        return {};
    syncWalletState();
    return mnemonic;
}

QString LiquidationUiBackend::createNew(QString configPath, QString storagePath, QString password)
{
    const QPointer<LiquidationUiBackend> guard(this);
    const QString mnemonic = m_walletController->createWallet(configPath, storagePath, password);
    if (!guard)
        return {};
    syncWalletState();
    return mnemonic;
}

bool LiquidationUiBackend::openExisting()
{
    const bool opened = m_walletController->open();
    syncWalletState();
    return opened;
}

bool LiquidationUiBackend::openExistingWithPassword(QString password)
{
    const bool opened = m_walletController->open(password, true);
    syncWalletState();
    return opened;
}

void LiquidationUiBackend::cancelSync()
{
    m_walletController->cancelSync();
    syncWalletState();
}

void LiquidationUiBackend::disconnectWallet()
{
    m_walletController->disconnect();
    syncWalletState();
}

bool LiquidationUiBackend::isOpen() const
{
    return m_flow->isRunning() || m_flow->isUnknown();
}

void LiquidationUiBackend::syncWalletState()
{
    const WalletUiState& state = m_walletController->state();
    setIsWalletOpen(state.isWalletOpen);
    setWalletExists(state.walletExists);
    setConfigPath(state.configPath);
    setStoragePath(state.storagePath);
    setWalletHome(state.walletHome);
    setLastSyncedBlock(state.lastSyncedBlock);
    setCurrentBlockHeight(state.currentBlockHeight);
    setSequencerAddr(state.sequencerAddress);
    setSequencerReachable(state.sequencerReachable);
    setFeePayerId(state.feePayerId);
    // A wallet that makes a proof doesn't answer. Nothing is wrong with it.
    const bool busy = m_proving && state.syncStatus == QStringLiteral("error");
    setSyncError(busy ? QString() : state.syncError);
    setSyncStatus(busy ? QStringLiteral("ready") : state.syncStatus);
    setInitialSync(state.initialSync);
    setSyncProgressKnown(state.syncProgressKnown);
    setSyncCurrentBlock(state.syncCurrentBlock);
    setSyncTargetBlock(state.syncTargetBlock);
    setSyncRemainingBlocks(state.syncRemainingBlocks);

    const bool ready = state.canSubmit();
    // A transaction on its way belongs to the wallet that sent it.
    const QString wallet = ready ? state.storagePath : QString();
    if (wallet != m_flowWallet) {
        m_flowWallet = wallet;
        m_context.clear();
        m_flow->suspend();
        forgetAwaited();
        setOutcome({});
        m_settledContext.clear();
        m_recordKey.clear();
        m_recordsTimer.stop();
        setRecordsError({});
        setEarlierTransactions({});
        if (ready)
            QTimer::singleShot(0, this, &LiquidationUiBackend::readRecords);
    }
    if (ready)
        QTimer::singleShot(0, this, &LiquidationUiBackend::readOwnAccounts);
    if (ready == m_wasReady && state.sessionRevision == m_shownSession)
        return;
    m_wasReady = ready;
    m_shownSession = state.sessionRevision;
    // The loans and auctions are the network's, not the wallet's: only these go.
    setCollateralHoldings({});
    setStablecoinHoldings({});
    setProtocolTokenHoldings({});
    setHoldingsRead(false);
    setHoldingsUnread(0);
    setHoldingsError({});
    setPrivateAccounts({});
    setPrivateRead(false);
    setPrivateError({});
    if (!ready)
        setOwnAccounts({});
    refresh();
}

void LiquidationUiBackend::readOwnAccounts()
{
    if (!m_walletController->state().canSubmit())
        return;
    QStringList own;
    const WalletAccountModel* accounts = accountModel();
    for (int row = 0; row < accounts->rowCount(); ++row) {
        const QModelIndex account = accounts->index(row);
        if (!accounts->data(account, WalletAccountModel::IsPublicRole).toBool())
            continue;
        const QString id = accounts->data(account, WalletAccountModel::AddressRole).toString();
        QString& name = m_names[id];
        if (name.isEmpty())
            name = id.size() == 64 ? m_logos->lez_core.account_id_to_base58(id) : id;
        if (!name.isEmpty())
            own << name;
    }
    setOwnAccounts(own);
}

void LiquidationUiBackend::refresh()
{
    // An answer to a question from before this one is dropped when it comes.
    ++m_refreshes;
    m_overviewAt = 0;
    if (m_reading)
        m_readAgain = true;
    else
        m_readTimer.start(0);
}

void LiquidationUiBackend::read()
{
    if (m_reading) {
        m_readAgain = true;
        return;
    }
    // Reads through the wallet's connection wait until it is there.
    if (!m_walletController->state().readyForReads()) {
        m_readTimer.start(500);
        return;
    }
    m_reading = true;
    m_readAgain = false;
    const Timeout timeout(READ_TIMEOUT_MILLISECONDS);
    const QVariantMap scanned
        = m_logos->liquidation_module.sync({ { QStringLiteral("seconds"), SCAN_SECONDS } }, nullptr, timeout);
    const QString failure = errorOf(scanned);
    // Nothing is left to read, or to look at of what the blocks name.
    const bool upToDate = scanned.value(QStringLiteral("upToDate")).toBool()
        && scanned.value(QStringLiteral("unchecked")).toInt() == 0;
    if (failure.isEmpty()) {
        setScan(scanned);
    } else if (QVariantMap stopped = scan(); !stopped.isEmpty()) {
        stopped[QStringLiteral("upToDate")] = false;
        stopped[QStringLiteral("scanError")] = failure;
        setScan(stopped);
    }
    const qint64 passed = QDateTime::currentMSecsSinceEpoch() - m_overviewAt;
    // The loans and auctions found before can be read also when a block can't.
    if (upToDate || !failure.isEmpty() || m_overviewAt == 0 || passed < 0 || passed > LIST_MILLISECONDS) {
        const bool shown = readOverview();
        if (!failure.isEmpty() && !overviewError().isEmpty())
            setOverviewError(failure);
        // Not before the wallet's own snapshot is there, or its first answer is empty.
        if (shown && m_walletController->state().canSubmit()
            && (upToDate || !failure.isEmpty() || !holdingsRead() || !m_awaited.isEmpty())) {
            const bool read = readHoldings();
            readPrivateAccounts();
            if (read && !m_readAgain) {
                showOutcome();
                checkEarlier();
            }
        }
    }
    if (isBalanceUnread())
        m_walletController->refresh();
    // Whether the user may stop waiting depends on the time alone.
    if (m_flow->isUnknown())
        showFlow();
    m_reading = false;
    m_readTimer.start(m_readAgain ? 0
        : !failure.isEmpty()      ? readMilliseconds
        : !upToDate && text(scanned, "scanError").isEmpty() && !scanned.value(QStringLiteral("behind")).toBool() ? 50
        : !m_awaited.isEmpty() && !behindExpired()          ? qMin(AWAITED_MILLISECONDS, readMilliseconds)
                                  : readMilliseconds);
}

bool LiquidationUiBackend::readOverview()
{
    const quint64 asked = m_refreshes;
    const int past = heightPastAwaited();
    const QVariantMap view
        = m_logos->liquidation_module.overview(nullptr, Timeout(READ_TIMEOUT_MILLISECONDS));
    if (asked != m_refreshes)
        return false;
    const int block = view.value(QStringLiteral("block")).toInt();
    // From a node that is behind: the numbers shown are newer. On a network that started over
    // the scan has started over too, and nothing is behind it.
    if (isOk(view) && block < m_overviewBlock && view.value(QStringLiteral("behind")).toBool()) {
        const qint64 age = QDateTime::currentMSecsSinceEpoch() - readAt().toLongLong();
        setOverviewError(age > BEHIND_MILLISECONDS ? QStringLiteral("node_behind") : QString());
        return false;
    }
    setOverviewError(errorOf(view));
    if (!isOk(view))
        return false;
    m_overviewAt = QDateTime::currentMSecsSinceEpoch();
    m_overviewBlock = block;
    if (past > 0 && block >= past) {
        forgetAwaited();
    } else if (past != 0 && ++m_awaitedTries > AWAITED_TRIES) {
        setBehindExpired(true);
    }
    setReadAt(QString::number(m_overviewAt));
    setOverview(view);
    return true;
}

int LiquidationUiBackend::heightPastAwaited()
{
    if (m_awaited.isEmpty())
        return 0;
    const QVariantMap now = m_logos->liquidation_module.accountNonces(
        { { QStringLiteral("accountIds"), QVariantList(m_awaited.keyBegin(), m_awaited.keyEnd()) } },
        nullptr, Timeout(READ_TIMEOUT_MILLISECONDS));
    if (!isOk(now))
        return -1;
    const QVariantMap nonces = now.value(QStringLiteral("nonces")).toMap();
    for (auto signer = m_awaited.cbegin(); signer != m_awaited.cend(); ++signer)
        if (isBehind(signer.value().toString(), nonces.value(signer.key()).toString()))
            return -1;
    return now.value(QStringLiteral("block")).toInt();
}

void LiquidationUiBackend::forgetAwaited()
{
    m_awaited.clear();
    m_awaitedTries = 0;
    setBehindId({});
    setBehindExpired(false);
}

void LiquidationUiBackend::showOutcome()
{
    if (m_settledContext.isEmpty() || !m_awaited.isEmpty() || !holdingsError().isEmpty())
        return;
    const QVariantMap before = m_settledContext.value(QStringLiteral("balances")).toMap();
    QVariantMap changes { { QStringLiteral("ownerId"), text(m_settledContext, "ownerId") },
                          { QStringLiteral("auctionKind"), text(m_settledContext, "auctionKind") } };
    for (auto account = before.cbegin(); account != before.cend(); ++account) {
        const QVariantMap held = account.value().toMap();
        const QString token = text(held, "token");
        const QString change = difference(text(held, "balance"), balanceIn(holdingsOf(token), account.key()));
        if (!change.isEmpty())
            changes[token] = change;
    }
    m_settledContext.clear();
    setOutcome(changes);
}

QVariantList LiquidationUiBackend::holdingsOf(const QString& token) const
{
    return token == QStringLiteral("stablecoins")  ? stablecoinHoldings()
        : token == QStringLiteral("protocolTokens") ? protocolTokenHoldings()
                                                    : collateralHoldings();
}

bool LiquidationUiBackend::readHoldings()
{
    QVariantList ids;
    const WalletAccountModel* accounts = accountModel();
    for (int row = 0; row < accounts->rowCount(); ++row) {
        const QModelIndex account = accounts->index(row);
        if (accounts->data(account, WalletAccountModel::IsPublicRole).toBool())
            ids << accounts->data(account, WalletAccountModel::AddressRole).toString();
    }
    // An account that is in none of the lists, `unreadAccounts` included, holds none of the tokens.
    const quint64 asked = m_refreshes;
    const QVariantMap held = m_logos->liquidation_module.tokenHoldings(
        { { QStringLiteral("accountIds"), ids } }, nullptr, Timeout(READ_TIMEOUT_MILLISECONDS));
    // The wallet may have been closed, or a transaction settled meanwhile.
    if (asked != m_refreshes || !m_walletController->state().canSubmit())
        return false;
    if (!isOk(held)) {
        setHoldingsError(errorOf(held));
        return false;
    }
    // From before what the page shows: the next read has it.
    if (held.value(QStringLiteral("block")).toInt() < m_overviewBlock)
        return false;
    setCollateralHoldings(held.value(QStringLiteral("collateral")).toList());
    setStablecoinHoldings(held.value(QStringLiteral("stablecoins")).toList());
    // Nothing in it where the deployment has no such token.
    setProtocolTokenHoldings(held.value(QStringLiteral("protocolTokens")).toList());
    setHoldingsUnread(int(held.value(QStringLiteral("unreadAccounts")).toList().size()));
    setHoldingsRead(true);
    setHoldingsError({});
    return true;
}

void LiquidationUiBackend::readPrivateAccounts()
{
    if (m_proving || !m_walletController->state().canSubmit())
        return;
    const WalletAccountModel* accounts = accountModel();
    bool any = false;
    for (int row = 0; row < accounts->rowCount(); ++row)
        any = any || !accounts->data(accounts->index(row), WalletAccountModel::IsPublicRole).toBool();
    const quint64 asked = m_refreshes;
    const QVariantMap held = any
        ? m_logos->liquidation_module.privateHoldings(nullptr, Timeout(SUBMIT_TIMEOUT_MILLISECONDS))
        : QVariantMap { { QStringLiteral("status"), QStringLiteral("ok") } };
    if (asked != m_refreshes || m_proving || !m_walletController->state().canSubmit())
        return;
    setPrivateError(errorOf(held));
    if (!isOk(held))
        return;
    setPrivateAccounts(held.value(QStringLiteral("accounts")).toList());
    setPrivateRead(true);
}

bool LiquidationUiBackend::isPrivate(const QString& id) const
{
    const QVariantList accounts = privateAccounts();
    return std::any_of(accounts.cbegin(), accounts.cend(),
        [&](const QVariant& account) { return !id.isEmpty() && text(account.toMap(), "id") == id; });
}

QString LiquidationUiBackend::privatePayer(const QVariantMap& question) const
{
    for (const char* sender : { "bidderId", "fromId" })
        if (const QString id = text(question, sender); isPrivate(id))
            return id;
    return {};
}

QString LiquidationUiBackend::recordKey() const
{
    if (m_flowWallet.isEmpty())
        return {};
    return LiqNotes::key(m_flowWallet, text(m_logos->liquidation_module.programInfo(), "programIdHex"),
                                 m_walletController->state().sequencerAddress);
}

bool LiquidationUiBackend::readRecords()
{
    const QString wallet = m_flowWallet;
    if (wallet.isEmpty())
        return false;
    const QString key = recordKey();
    // The module's answer lets other calls in.
    if (wallet != m_flowWallet)
        return false;
    QVariantMap records;
    const QString problem = m_notes->read(key, records);
    m_recordKey = problem.isEmpty() ? key : QString();
    setRecordsError(problem);
    if (!problem.isEmpty()) {
        m_recordsTimer.start();
        return false;
    }
    const QVariantMap open = records.value(OperationRecords::OPEN).toMap();
    if (!open.isEmpty() && !isOpen()) {
        m_context = open.value(QStringLiteral("context")).toMap();
        m_flow->restore(open);
    }
    showEarlier(records);
    return true;
}

void LiquidationUiBackend::setRecordsAside()
{
    if (recordsError() != QStringLiteral("records_damaged"))
        return;
    setAsideError(m_notes->setAside());
    readRecords();
}

QVariantMap LiquidationUiBackend::signerNonces(const QVariantMap& context)
{
    // The module reads the height after the nonces, so it is never below their state.
    return m_logos->liquidation_module.accountNonces(
        { { QStringLiteral("accountIds"), context.value(QStringLiteral("signerIds")) } },
        nullptr, Timeout(READ_TIMEOUT_MILLISECONDS));
}

void LiquidationUiBackend::showFlow()
{
    QVariantMap flow = m_flow->value();
    if (!flow.isEmpty()) {
        if (text(flow, "error") == QStringLiteral("not_recorded"))
            flow[QStringLiteral("reason")] = recordsFile();
        flow[QStringLiteral("auctionId")] = text(m_context, "auctionId");
        flow[QStringLiteral("auctionKind")] = text(m_context, "auctionKind");
        flow[QStringLiteral("request")] = m_context.value(QStringLiteral("request"));
        if (m_proving)
            flow[QStringLiteral("provingSeconds")] = QString::number(m_provingSeconds);
    }
    setFlow(flow);
}

void LiquidationUiBackend::showEarlier(const QVariantMap& records)
{
    QVariantList shown;
    for (const QVariant& entry : records.value(OperationRecords::GIVEN_UP).toList()) {
        const QVariantMap record = entry.toMap();
        shown << QVariantMap { { QStringLiteral("kind"), text(record, "kind") },
                               { QStringLiteral("ownerId"), text(record, "ownerId") },
                               { QStringLiteral("transactionId"), text(record, "transactionId") },
                               { QStringLiteral("recordId"), OperationRecords::id(record) },
                               { QStringLiteral("settled"), text(record, "settled") },
                               { QStringLiteral("followed"), record.value(QStringLiteral("followed")).toBool() },
                               { QStringLiteral("mayBeIncluded"), OperationFlow::mayBeIncluded(record) } };
    }
    setEarlierTransactions(shown);
}

bool LiquidationUiBackend::checkEarlier()
{
    const QString key = m_recordKey;
    const QString givenUp = OperationRecords::GIVEN_UP;
    QVariantMap records;
    if (key.isEmpty() || !m_notes->read(key, records).isEmpty())
        return false;
    const QVariantList entries = records.value(givenUp).toList();
    // By record, completed. One that can't be waiting any more stays, with what is known of it,
    // until the user has seen that: forgotten, the next click would do the same thing twice.
    QVariantMap checked;
    for (const QVariant& entry : entries) {
        QVariantMap record = entry.toMap();
        if (!text(record, "settled").isEmpty())
            continue;
        // A receipt says it at once. The nonces were read after it was sent, perhaps after
        // it was included, and then don't move for it any more.
        if (const QString id = text(record, "transactionId"); !id.isEmpty()) {
            const QString outcome = text(m_logos->liquidation_module.transactionStatus(
                { { QStringLiteral("transactionId"), id } }), "transactionStatus");
            if (outcome == QStringLiteral("applied") || outcome == QStringLiteral("reverted")) {
                record[QStringLiteral("settled")] = outcome;
                checked[OperationRecords::id(record)] = record;
                continue;
            }
        }
        const QVariantMap now = signerNonces(record.value(QStringLiteral("context")).toMap());
        if (!isOk(now))
            return false;
        if (OperationFlow::isPast(record, now.value(QStringLiteral("nonces")).toMap()))
            record[QStringLiteral("settled")] = QStringLiteral("moved");
        checked[OperationRecords::id(record)] = record;
    }
    const bool saved = entries.isEmpty() || m_notes->change(key, [&](QVariantMap& current) {
        QVariantList kept;
        for (const QVariant& entry : current.value(givenUp).toList())
            kept << checked.value(OperationRecords::id(entry.toMap()), entry);
        if (kept.isEmpty())
            current.remove(givenUp);
        else
            current[givenUp] = kept;
        records = current;
    }).isEmpty();
    if (saved && key == m_recordKey)
        showEarlier(records);
    return saved;
}

void LiquidationUiBackend::stopWaiting()
{
    const QVariantMap record = m_flow->stopWaiting();
    if (record.isEmpty())
        return;
    const QString key = text(record.value(QStringLiteral("context")).toMap(), "recordKey");
    m_notes->change(key, [&](QVariantMap& records) { OperationRecords::giveUp(records, record); });
    // Takes it up again if it couldn't be written down.
    readRecords();
    refresh();
}

void LiquidationUiBackend::dismissEarlier(QString recordId)
{
    m_notes->change(m_recordKey, [&](QVariantMap& records) {
        QVariantList kept;
        for (const QVariant& entry : records.value(OperationRecords::GIVEN_UP).toList())
            if (OperationRecords::id(entry.toMap()) != recordId || text(entry.toMap(), "settled").isEmpty())
                kept << entry;
        if (kept.isEmpty())
            records.remove(OperationRecords::GIVEN_UP);
        else
            records[OperationRecords::GIVEN_UP] = kept;
    });
    readRecords();
}

QString LiquidationUiBackend::submitBlocker() const
{
    const WalletUiState& state = m_walletController->state();
    if (!state.canSubmit())
        return QStringLiteral("wallet_unavailable");
    if (!state.feePayerId.isEmpty())
        return chosenPayerProblem();
    return isBalanceUnread() ? QStringLiteral("fee_payer_unread") : QStringLiteral("fee_payer_required");
}

QString LiquidationUiBackend::payerProblem(const QString& payer) const
{
    if (isPrivate(payer))
        return m_walletController->state().canSubmit() ? QString() : QStringLiteral("wallet_unavailable");
    const QString blocker = submitBlocker();
    return !blocker.isEmpty() || m_walletController->state().feePayerId == payer
        ? blocker : QStringLiteral("fee_payer_changed");
}

QString LiquidationUiBackend::chosenPayerProblem() const
{
    // While the chosen account's balance is unread or too small, the wallet names the best-funded
    // one instead. Paying from an account the user didn't choose is not this app's decision.
    const QString chosen
        = QSettings(QStringLiteral("Logos"), APPLICATION).value(QStringLiteral("feePayer")).toString();
    const WalletAccountModel* accounts = accountModel();
    for (int row = 0; !chosen.isEmpty() && row < accounts->rowCount(); ++row) {
        const QModelIndex account = accounts->index(row);
        if (accounts->data(account, WalletAccountModel::AddressRole).toString().toLower() != chosen)
            continue;
        if (accounts->data(account, WalletAccountModel::BalanceRole).toString().isEmpty())
            return QStringLiteral("fee_payer_unread");
        return m_walletController->state().feePayerId.toLower() == chosen ? QString() : QStringLiteral("fee_payer_short");
    }
    return {};
}

QString LiquidationUiBackend::publicBalance(const QString& id) const
{
    const WalletAccountModel* accounts = accountModel();
    for (int row = 0; row < accounts->rowCount(); ++row) {
        const QModelIndex account = accounts->index(row);
        if (accounts->data(account, WalletAccountModel::AddressRole).toString().compare(id, Qt::CaseInsensitive) == 0)
            return accounts->data(account, WalletAccountModel::BalanceRole).toString();
    }
    return {};
}

bool LiquidationUiBackend::isBalanceUnread() const
{
    // The wallet keeps a failed read as an empty balance; an account without any has "0".
    if (!m_walletController->state().canSubmit())
        return false;
    const WalletAccountModel* accounts = accountModel();
    for (int row = 0; row < accounts->rowCount(); ++row) {
        const QModelIndex account = accounts->index(row);
        if (accounts->data(account, WalletAccountModel::IsPublicRole).toBool()
            && accounts->data(account, WalletAccountModel::BalanceRole).toString().isEmpty())
            return true;
    }
    return false;
}

QVariantMap LiquidationUiBackend::previewAction(QVariantMap request)
{
    const QString action = text(request, "action");
    QVariantMap question = moduleRequest(request);
    if (subjectOf(action, question).isEmpty())
        return errorResult(QStringLiteral("bad_request"));
    const bool test = request.value(QStringLiteral("test")).toBool();
    // Whose fee the user agrees to. The wallet can name another one while the module answers.
    const QString hidden = privatePayer(question);
    const QString payer = !hidden.isEmpty() ? hidden : m_walletController->state().feePayerId;
    QString blocker;
    if (test) {
        blocker = isOpen() ? QStringLiteral("operation_running")
            : hidden.isEmpty() ? submitBlocker()
            : m_walletController->state().canSubmit() ? QString() : QStringLiteral("wallet_unavailable");
        if (blocker.isEmpty())
            question[QStringLiteral("feePayerId")] = payer;
    }
    auto& module = m_logos->liquidation_module;
    const Timeout timeout(test ? SUBMIT_TIMEOUT_MILLISECONDS : READ_TIMEOUT_MILLISECONDS);
    QVariantMap result = action == LIQUIDATE ? module.previewLiquidate(question, nullptr, timeout)
        : action == BID                      ? module.previewBid(question, nullptr, timeout)
        : action == PREPARE                  ? module.previewPrepareHolding(question, nullptr, timeout)
        : action == MOVE                     ? module.previewMoveTokens(question, nullptr, timeout)
        : action == SETTLE                   ? module.previewSettle(question, nullptr, timeout)
        : action == START                    ? module.previewStartAuction(question, nullptr, timeout)
        : action == CLOSE                    ? module.previewCloseAuction(question, nullptr, timeout)
        : action == CLAIM                    ? module.previewClaim(question, nullptr, timeout)
                                             : errorResult(QStringLiteral("bad_request"));
    if (!isOk(result))
        return errorResult(errorOf(result));
    if (!blocker.isEmpty())
        result[QStringLiteral("feeError")] = blocker;
    result[QStringLiteral("feePayerId")] = payer;
    if (action == MOVE && hidden.isEmpty())
        result[QStringLiteral("payerBalance")] = publicBalance(payer);
    return result;
}

QVariantMap LiquidationUiBackend::submit(const QString& kind, QVariantMap& context)
{
    const QVariantMap request = context.value(QStringLiteral("request")).toMap();
    // The nonces were read since the click was checked. The module asks for the balance itself.
    if (const QString problem = payerProblem(text(request, "feePayerId")); !problem.isEmpty())
        return errorResult(QStringLiteral("not_sent:") + problem);
    auto& module = m_logos->liquidation_module;
    const Timeout timeout(SUBMIT_TIMEOUT_MILLISECONDS);
    logos::CallError error;
    const QVariantMap result = kind == LIQUIDATE ? module.liquidate(request, &error, timeout)
        : kind == BID                            ? module.placeBid(request, &error, timeout)
        : kind == PREPARE                        ? module.prepareHolding(request, &error, timeout)
        : kind == MOVE                           ? module.moveTokens(request, &error, timeout)
        : kind == SETTLE                         ? module.settle(request, &error, timeout)
        : kind == START                          ? module.startAuction(request, &error, timeout)
        : kind == CLOSE                          ? module.closeAuction(request, &error, timeout)
        : kind == CLAIM                          ? module.claimCollateral(request, &error, timeout)
                                                 : errorResult(QStringLiteral("not_sent:bad_request"));
    // The call can fail after the transaction was accepted, and nothing here can tell.
    if (!error.ok())
        return errorResult(QStringLiteral("submission_unknown"), QString::fromStdString(error.message));
    if (text(result, "error") == QStringLiteral("refused")) {
        // The programs or the sequencer refused it before it was sent: name the rule.
        const QVariantMap refusal = result.value(QStringLiteral("refusals")).toList().value(0).toMap();
        return errorResult(notDone(result) + text(refusal, "code"), text(refusal, "message"));
    }
    if (const QString error = text(result, "error"); error == QStringLiteral("preview_changed") || error == QStringLiteral("fee_rose"))
        return errorResult(notDone(result) + error);
    if (text(result, "error") == QStringLiteral("dry_run_failed"))
        return errorResult(QStringLiteral("dry_run_failed"), text(result, "feeErrorMessage"));
    if (const QString proof = text(result, "proofId"); !proof.isEmpty()) {
        // The module goes on with it when this app is closed, and knows it by this name.
        context[QStringLiteral("proofId")] = proof;
        m_flow->remember(QStringLiteral("proofId"), proof);
        return waitForProof(proof);
    }
    return result;
}

// What a proof that ended says to the flow: the transaction, why nothing was sent, or nothing.
QVariantMap LiquidationUiBackend::proofOutcome(const QVariantMap& status)
{
    const QString failure = text(status, "error");
    if (failure == QStringLiteral("would_revert"))
        return errorResult(QStringLiteral("not_sent:refused_after_proof"));
    if (failure == QStringLiteral("fee_payer_short"))
        return errorResult(notDone(status) + failure);
    // The module was started again meanwhile, or never answered: it may have been sent.
    if (failure == QStringLiteral("proof_not_found") || failure == QStringLiteral("submission_unknown"))
        return {};
    return status;
}

QVariantMap LiquidationUiBackend::resumeProof(const QString& id)
{
    if (id.isEmpty())
        return {};
    logos::CallError error;
    const QVariantMap status = m_logos->liquidation_module.proofStatus(
        { { QStringLiteral("proofId"), id } }, &error, Timeout(READ_TIMEOUT_MILLISECONDS));
    const QString state = text(status, "state");
    if (error.ok() && state == QStringLiteral("proving"))
        return { { QStringLiteral("state"), QStringLiteral("working") } };
    // Only the proof's own end says anything. Any other error is about the question.
    return error.ok() && (state == QStringLiteral("sent") || state == QStringLiteral("failed"))
        ? proofOutcome(status) : QVariantMap();
}

QVariantMap LiquidationUiBackend::waitForProof(const QString& id)
{
    const QPointer<LiquidationUiBackend> guard(this);
    m_proving = true;
    m_provingSeconds = 0;
    showFlow();
    QVariantMap status;
    for (int silent = 0; silent < PROOF_TRIES;) {
        QEventLoop pause;
        QTimer::singleShot(proofMilliseconds, &pause, &QEventLoop::quit);
        connect(this, &QObject::destroyed, &pause, &QEventLoop::quit);
        pause.exec();
        if (!guard)
            return {};
        logos::CallError error;
        status = m_logos->liquidation_module.proofStatus({ { QStringLiteral("proofId"), id } }, &error,
                                                        Timeout(READ_TIMEOUT_MILLISECONDS));
        if (!guard)
            return {};
        if (!error.ok() || text(status, "status").isEmpty()) {
            ++silent;
            status = {};
            continue;
        }
        silent = 0;
        if (text(status, "state") != QStringLiteral("proving"))
            break;
        m_provingSeconds = status.value(QStringLiteral("seconds")).toInt();
        showFlow();
    }
    m_proving = false;
    m_provingSeconds = 0;
    syncWalletState();
    const QVariantMap outcome = proofOutcome(status);
    return outcome.isEmpty() ? errorResult(QStringLiteral("submission_unknown"), text(status, "reason")) : outcome;
}

QVariantMap LiquidationUiBackend::startAction(QVariantMap request)
{
    // The checks take time and let other calls in: one click at a time.
    if (m_starting)
        return errorResult(QStringLiteral("operation_running"));
    const QScopedValueRollback<bool> starting(m_starting, true);
    if (const QString blocker = submitBlocker(); !blocker.isEmpty() && privatePayer(moduleRequest(request)).isEmpty())
        return errorResult(blocker);
    if (m_flow->isRunning())
        return errorResult(QStringLiteral("operation_running"));
    if (m_flow->isUnknown())
        return errorResult(QStringLiteral("operation_unresolved"));
    const QString action = text(request, "action");
    const QVariantMap question = moduleRequest(request);
    const QString subject = subjectOf(action, question);
    // The user decides the worst rate of a bid. One without it is never sent.
    if (subject.isEmpty() || (action == BID && text(question, "minimumCollateral").isEmpty()))
        return errorResult(QStringLiteral("bad_request"));
    // Again now: another copy of the app may have sent something since.
    if (!readRecords())
        return errorResult(recordsError().isEmpty() ? QStringLiteral("wallet_unavailable") : recordsError());
    if (isOpen())
        return errorResult(QStringLiteral("operation_unresolved"));
    if (!checkEarlier())
        return errorResult(QStringLiteral("account_read_failed"));
    for (const QVariant& entry : earlierTransactions())
        if (!text(entry.toMap(), "settled").isEmpty())
            return errorResult(QStringLiteral("earlier_settled"));
    const int waiting = int(earlierTransactions().size());
    const int told = request.value(QStringLiteral("earlier")).toInt();
    if (waiting != told)
        return errorResult(waiting > told ? QStringLiteral("earlier_waiting") : QStringLiteral("earlier_transaction"));

    // The user agreed to what the preview showed. Ask again now: somebody else may have been
    // first. A bid's own minimum holds whatever changes; the others have none, so they must
    // still give what was shown.
    const QVariantMap preview = previewAction(request);
    if (!isOk(preview))
        return preview;
    const QVariantMap shown = request.value(QStringLiteral("shown")).toMap();
    const char* gain = action == LIQUIDATE ? "reward" : "collateral";
    const bool gains = action == LIQUIDATE || action == CLAIM;
    // Starting and closing give nobody anything, but it must be the auction that was shown.
    const bool names = gains || action == START || action == CLOSE;
    const bool worse = (names && text(preview, "auctionId") != text(shown, "auctionId"))
        || (gains && isLess(text(preview, gain), text(shown, gain)));
    const QString payer = text(preview, "feePayerId");
    const QString maximumFee = text(shown.value(QStringLiteral("fee")).toMap(), "maximum");
    if (maximumFee.isEmpty() || worse || payer != text(shown, "feePayerId") || !preview.value(QStringLiteral("accepted")).toBool()) {
        QVariantMap result = errorResult(QStringLiteral("preview_changed"));
        result[QStringLiteral("preview")] = preview;
        refresh();
        return result;
    }

    // The reads above took time. The payer may be unread by now.
    if (const QString problem = payerProblem(payer); !problem.isEmpty())
        return errorResult(problem);
    QVariantMap submission = question;
    submission.remove(QStringLiteral("rivalPay"));
    submission[QStringLiteral("feePayerId")] = payer;
    // The module compares once more, right before the wallet sends it, and has it signed for no
    // more than this fee.
    QVariantMap agreed { { QStringLiteral("maximumFee"), maximumFee } };
    if (names)
        agreed[QStringLiteral("auctionId")] = text(shown, "auctionId");
    if (gains)
        agreed[QLatin1String(gain)] = text(shown, gain);
    submission[QStringLiteral("agreed")] = agreed;
    // Whoever signs: each of their nonces moves when it is included.
    QVariantList signers { payer };
    if (const QString signer = action == BID ? text(question, "bidderId")
            : action == PREPARE ? text(question, "accountId")
            : action == MOVE    ? text(question, "fromId") : text(preview, "ownerId");
        !signer.isEmpty() && !signers.contains(signer))
        signers << signer;
    QVariantMap balances;
    const auto note = [&](const QString& id, const QString& token) {
        if (const QString balance = balanceIn(holdingsOf(token), id); !balance.isEmpty())
            balances[id] = QVariantMap { { QStringLiteral("token"), token },
                                         { QStringLiteral("balance"), balance } };
    };
    // Of a bid only: a start has a kind too, and moves nobody's tokens.
    const QString sale = action == BID ? text(preview, "kind") : QString();
    note(text(question, "bidderId"), tokenOf(sale, true));
    note(text(question, action == LIQUIDATE ? "rewardToId" : action == BID ? "collateralToId" : "toId"),
         tokenOf(sale, false));
    // The reads above let other calls in.
    if (isOpen() || m_recordKey.isEmpty())
        return errorResult(QStringLiteral("operation_running"));
    m_context = { { QStringLiteral("request"), submission },
                  { QStringLiteral("ownerId"), subject },
                  { QStringLiteral("auctionId"), text(preview, "auctionId") },
                  { QStringLiteral("auctionKind"), text(preview, "kind") },
                  { QStringLiteral("signerIds"), signers },
                  { QStringLiteral("balances"), balances },
                  { QStringLiteral("recordKey"), m_recordKey } };
    // From here on, nonces that move can be this one's as well as an earlier one's.
    if (waiting > 0) {
        const QString problem = m_notes->change(m_recordKey, [](QVariantMap& records) {
            QVariantList earlier = records.value(OperationRecords::GIVEN_UP).toList();
            for (QVariant& entry : earlier) {
                QVariantMap record = entry.toMap();
                record[QStringLiteral("followed")] = true;
                entry = record;
            }
            if (!earlier.isEmpty())
                records[OperationRecords::GIVEN_UP] = earlier;
        });
        if (!problem.isEmpty())
            return errorResult(problem);
    }
    setOutcome({});
    m_settledContext.clear();
    m_flow->start(action, subject, { action }, m_context);
    return { { QStringLiteral("status"), QStringLiteral("ok") }, { QStringLiteral("error"), QString() } };
}

void LiquidationUiBackend::dismissFlow()
{
    m_flow->clear();
    if (!isOpen())
        setOutcome({});
}
