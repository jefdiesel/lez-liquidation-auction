// The shared wallet's provider with a wallet that is always there: three accounts, open.
#include "LogosWalletProvider.h"

struct LogosWalletProvider::Impl {
};

// The tests set these.
QString walletSequencerAddress = QStringLiteral("http://127.0.0.1:1");
int walletAccountsCreated = 0;
// The network didn't answer for any balance. The wallet passes it on as an empty one.
bool walletBalancesUnread = false;
// The same for one account only.
QString walletUnreadAccount;
// And one that holds less than any fee.
QString walletPoorAccount;
// Whether the wallet also has a private account.
bool walletHasPrivate = false;

namespace {

WalletSnapshot opened()
{
    WalletSnapshot snapshot;
    snapshot.accounts = { { QStringLiteral("payer"), QStringLiteral("99999999999"), true },
                          { QStringLiteral("other"), QStringLiteral("88888888888"), true },
                          { QStringLiteral("me"), QStringLiteral("0"), true } };
    if (walletHasPrivate)
        snapshot.accounts.append({ QStringLiteral("secret"), QStringLiteral("5000"), false });
    for (WalletAccount& account : snapshot.accounts)
        if (account.address == walletUnreadAccount)
            account.balance.clear();
        else if (account.address == walletPoorAccount)
            account.balance = QStringLiteral("10");
    if (walletBalancesUnread)
        for (WalletAccount& account : snapshot.accounts)
            account.balance.clear();
    snapshot.sequencerAddress = walletSequencerAddress;
    // No block is newer, so the wallet's own poll reads nothing again.
    snapshot.lastSyncedBlock = 1;
    return snapshot;
}

} // namespace

LogosWalletProvider::LogosWalletProvider(LogosAPI*) {}
LogosWalletProvider::LogosWalletProvider(LogosModules*) {}
LogosWalletProvider::~LogosWalletProvider() = default;
WalletSession LogosWalletProvider::connect(const WalletPaths&) { return { WalletFailure::None, opened(), false }; }
void LogosWalletProvider::connectAsync(const WalletPaths& paths, SessionCallback callback, ProgressCallback)
{
    callback(connect(paths));
}
WalletCreation LogosWalletProvider::createWallet(const WalletPaths&, const QString&) { return {}; }
void LogosWalletProvider::restoreWalletAsync(const WalletPaths&, const QString&, const QString&,
                                             RestoreCallback callback, ProgressCallback)
{
    callback(WalletFailure::CapabilityUnavailable);
}
WalletSnapshot LogosWalletProvider::snapshot(bool) { return opened(); }
void LogosWalletProvider::snapshotAsync(bool, SnapshotCallback callback, ProgressCallback) { callback(opened()); }
void LogosWalletProvider::currentBlockHeightAsync(HeightCallback callback) { callback(1); }
void LogosWalletProvider::clearSnapshot() {}
WalletAccountCreation LogosWalletProvider::createAccount(bool isPublic)
{
    WalletAccountCreation created;
    created.accountId = QStringLiteral("fresh%1").arg(++walletAccountsCreated);
    // The real wallet gives the bytes of the id.
    if (!isPublic)
        created.accountId = QString(64, QLatin1Char('a'));
    created.publicAccount = { created.accountId, QStringLiteral("ok"), QString() };
    created.snapshot = opened();
    return created;
}
WalletAccountRead LogosWalletProvider::readPublicAccount(const QString& id) const { return { id, QStringLiteral("ok"), QString() }; }
void LogosWalletProvider::disconnect() {}
